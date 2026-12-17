// Parakeet TDT ONNX inference, adapted from Meetily (MIT)
// <frontend/src-tauri/src/parakeet_engine/model.rs at commit 2166bc6>.
//
// Copyright (c) 2024 Zackriya Solutions (Meetily, MIT)
//
// Adapted for the companion (hivecommons/hive#21410, spike B):
// - ONNX Runtime is loaded through `ort`'s `load-dynamic` from the library the app bundle already
//   ships for smart-turn, instead of Meetily's global `ensure_onnx_runtime_available`;
// - errors are a plain enum with `Display` (the companion has no `thiserror`);
// - the SentencePiece detokenizer cleanup is done by hand (the companion has no `regex`).
// The tensor layout, the TDT decode loop and the exact model files are Meetily's unchanged.

//! Parakeet TDT 0.6B v3 (int8 ONNX) through `ort`: three sessions (the NeMo log-mel
//! preprocessor `nemo128.onnx`, the Conformer encoder and the TDT decoder-joint) and a
//! SentencePiece vocabulary, run one utterance at a time on the CPU.
//!
//! The decode loop is a greedy TDT search: at each encoder step the model emits a vocabulary
//! logit and a duration logit; a non-blank token is emitted and the step advances by the
//! predicted duration, so long silences are skipped in a few steps instead of one per frame.

use ndarray::{Array, Array1, Array2, Array3, ArrayD, ArrayViewD, IxDyn};
use ort::environment::Environment;
use ort::ep::CPU;
use ort::inputs;
use ort::session::builder::GraphOptimizationLevel;
use ort::session::Session;
use ort::value::TensorRef;

use crate::ort_runtime;

use std::fs;
use std::path::{Path, PathBuf};

pub type DecoderState = (Array3<f32>, Array3<f32>);

const SUBSAMPLING_FACTOR: usize = 8;
const WINDOW_SIZE: f32 = 0.01;
const MAX_TOKENS_PER_STEP: usize = 3;
const TDT_DURATIONS: [usize; 5] = [0, 1, 2, 3, 4];

/// What can go wrong loading or running the model.
#[derive(Debug)]
pub enum ParakeetError {
    Ort(String),
    Io(std::io::Error),
    Shape(ndarray::ShapeError),
    InputNotFound(String),
    OutputNotFound(String),
    TensorShape(String),
    RuntimeUnavailable(String),
}

impl std::fmt::Display for ParakeetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ParakeetError::Ort(e) => write!(f, "onnx runtime: {e}"),
            ParakeetError::Io(e) => write!(f, "io: {e}"),
            ParakeetError::Shape(e) => write!(f, "shape: {e}"),
            ParakeetError::InputNotFound(n) => write!(f, "model input not found: {n}"),
            ParakeetError::OutputNotFound(n) => write!(f, "model output not found: {n}"),
            ParakeetError::TensorShape(n) => write!(f, "no tensor shape for input: {n}"),
            ParakeetError::RuntimeUnavailable(e) => write!(f, "onnx runtime unavailable: {e}"),
        }
    }
}

impl std::error::Error for ParakeetError {}

/// `ort`'s error is generic over what it can recover (`Error<SessionBuilder>` and friends);
/// every flavor shows its message, which is all the companion reports.
impl<R> From<ort::Error<R>> for ParakeetError {
    fn from(e: ort::Error<R>) -> Self {
        ParakeetError::Ort(e.to_string())
    }
}

impl From<std::io::Error> for ParakeetError {
    fn from(e: std::io::Error) -> Self {
        ParakeetError::Io(e)
    }
}

impl From<ndarray::ShapeError> for ParakeetError {
    fn from(e: ndarray::ShapeError) -> Self {
        ParakeetError::Shape(e)
    }
}

#[derive(Debug, Clone)]
pub struct TimestampedResult {
    pub text: String,
    /// Kept from Meetily's decode output for the scorecard harness (token timing); the
    /// capture path reads only the text.
    #[allow(dead_code)]
    pub timestamps: Vec<f32>,
    /// As above.
    #[allow(dead_code)]
    pub tokens: Vec<String>,
}

pub struct ParakeetModel {
    encoder: Session,
    decoder_joint: Session,
    preprocessor: Session,
    vocab: Vec<String>,
    blank_idx: i32,
    vocab_size: usize,
}

impl ParakeetModel {
    /// Loads the three sessions and the vocabulary from `model_dir`. `runtime` is the ONNX
    /// Runtime dynamic library the app bundle ships (shared with smart-turn); the first load
    /// initializes `ort`, later loads reuse it.
    pub fn new<P: AsRef<Path>>(model_dir: P, runtime: P) -> Result<Self, ParakeetError> {
        let environment = ort_runtime::environment(runtime.as_ref())
            .map_err(ParakeetError::RuntimeUnavailable)?;
        let encoder = Self::init_session(&environment, &model_dir, "encoder-model", true)?;
        let decoder_joint =
            Self::init_session(&environment, &model_dir, "decoder_joint-model", true)?;
        let preprocessor = Self::init_session(&environment, &model_dir, "nemo128", false)?;

        let (vocab, blank_idx) = Self::load_vocab(&model_dir)?;
        let vocab_size = vocab.len();

        Ok(Self {
            encoder,
            decoder_joint,
            preprocessor,
            vocab,
            blank_idx,
            vocab_size,
        })
    }

    fn init_session<P: AsRef<Path>>(
        environment: &Environment,
        model_dir: P,
        model_name: &str,
        try_quantized: bool,
    ) -> Result<Session, ParakeetError> {
        let providers = vec![CPU::default().build()];

        // The int8 export first, the regular one as a fallback.
        let model_filename = if try_quantized {
            let quantized_name = format!("{}.int8.onnx", model_name);
            if model_dir.as_ref().join(&quantized_name).exists() {
                quantized_name
            } else {
                format!("{}.onnx", model_name)
            }
        } else {
            format!("{}.onnx", model_name)
        };

        let session = Session::builder(environment)?
            .with_optimization_level(GraphOptimizationLevel::Level3)?
            .with_execution_providers(providers)?
            .with_parallel_execution(true)?
            .commit_from_file(model_dir.as_ref().join(&model_filename))?;
        Ok(session)
    }

    fn load_vocab<P: AsRef<Path>>(model_dir: P) -> Result<(Vec<String>, i32), ParakeetError> {
        let vocab_path: PathBuf = model_dir.as_ref().join("vocab.txt");
        let content = fs::read_to_string(vocab_path)?;

        let mut max_id = 0;
        let mut tokens_with_ids: Vec<(String, usize)> = Vec::new();
        let mut blank_idx: Option<usize> = None;

        for line in content.lines() {
            let parts: Vec<&str> = line.trim_end().split(' ').collect();
            if parts.len() >= 2 {
                let token = parts[0].to_string();
                if let Ok(id) = parts[1].parse::<usize>() {
                    if token == "<blk>" {
                        blank_idx = Some(id);
                    }
                    tokens_with_ids.push((token, id));
                    max_id = max_id.max(id);
                }
            }
        }

        // Create vocab vector with ▁ replaced with space
        let mut vocab = vec![String::new(); max_id + 1];
        for (token, id) in tokens_with_ids {
            vocab[id] = token.replace('\u{2581}', " ");
        }

        let blank_idx = blank_idx.ok_or_else(|| {
            ParakeetError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "Missing <blk> token in vocabulary",
            ))
        })? as i32;

        Ok((vocab, blank_idx))
    }

    pub fn preprocess(
        &mut self,
        waveforms: &ArrayViewD<f32>,
        waveforms_lens: &ArrayViewD<i64>,
    ) -> Result<(ArrayD<f32>, ArrayD<i64>), ParakeetError> {
        let inputs = inputs![
            "waveforms" => TensorRef::from_array_view(waveforms.view())?,
            "waveforms_lens" => TensorRef::from_array_view(waveforms_lens.view())?,
        ];
        let outputs = self.preprocessor.run(inputs)?;

        let features = outputs
            .get("features")
            .ok_or_else(|| ParakeetError::OutputNotFound("features".to_string()))?
            .try_extract_array()?;
        let features_lens = outputs
            .get("features_lens")
            .ok_or_else(|| ParakeetError::OutputNotFound("features_lens".to_string()))?
            .try_extract_array()?;

        Ok((features.to_owned(), features_lens.to_owned()))
    }

    pub fn encode(
        &mut self,
        audio_signal: &ArrayViewD<f32>,
        length: &ArrayViewD<i64>,
    ) -> Result<(ArrayD<f32>, ArrayD<i64>), ParakeetError> {
        let inputs = inputs![
            "audio_signal" => TensorRef::from_array_view(audio_signal.view())?,
            "length" => TensorRef::from_array_view(length.view())?,
        ];
        let outputs = self.encoder.run(inputs)?;

        let encoder_output = outputs
            .get("outputs")
            .ok_or_else(|| ParakeetError::OutputNotFound("outputs".to_string()))?
            .try_extract_array()?;
        let encoded_lengths = outputs
            .get("encoded_lengths")
            .ok_or_else(|| ParakeetError::OutputNotFound("encoded_lengths".to_string()))?
            .try_extract_array()?;

        let encoder_output = encoder_output.permuted_axes(IxDyn(&[0, 2, 1]));

        Ok((encoder_output.to_owned(), encoded_lengths.to_owned()))
    }

    pub fn create_decoder_state(&self) -> Result<DecoderState, ParakeetError> {
        // Get input shapes from decoder model
        let inputs = self.decoder_joint.inputs();

        let state1_shape = inputs
            .iter()
            .find(|input| input.name() == "input_states_1")
            .ok_or_else(|| ParakeetError::InputNotFound("input_states_1".to_string()))?
            .dtype()
            .tensor_shape()
            .ok_or_else(|| ParakeetError::TensorShape("input_states_1".to_string()))?;

        let state2_shape = inputs
            .iter()
            .find(|input| input.name() == "input_states_2")
            .ok_or_else(|| ParakeetError::InputNotFound("input_states_2".to_string()))?
            .dtype()
            .tensor_shape()
            .ok_or_else(|| ParakeetError::TensorShape("input_states_2".to_string()))?;

        // Create zero states with batch_size=1
        // Shape is [2, -1, 640] so we use [2, 1, 640] for batch_size=1
        let state1 = Array::zeros((
            state1_shape[0] as usize,
            1, // batch_size = 1
            state1_shape[2] as usize,
        ));

        let state2 = Array::zeros((
            state2_shape[0] as usize,
            1, // batch_size = 1
            state2_shape[2] as usize,
        ));

        Ok((state1, state2))
    }

    pub fn decode_step(
        &mut self,
        prev_tokens: &[i32],
        prev_state: &DecoderState,
        encoder_out: &ArrayViewD<f32>, // [time_steps, 1024]
    ) -> Result<(ArrayD<f32>, DecoderState), ParakeetError> {
        // Get last token or blank_idx if empty
        let target_token = prev_tokens.last().copied().unwrap_or(self.blank_idx);

        // Prepare inputs matching Python: encoder_out[None, :, None] -> [1, time_steps, 1]
        let encoder_outputs = encoder_out
            .to_owned()
            .insert_axis(ndarray::Axis(0))
            .insert_axis(ndarray::Axis(2));
        let targets = Array2::from_shape_vec((1, 1), vec![target_token])?;
        let target_length = Array1::from_vec(vec![1]);

        let inputs = inputs![
            "encoder_outputs" => TensorRef::from_array_view(encoder_outputs.view())?,
            "targets" => TensorRef::from_array_view(targets.view())?,
            "target_length" => TensorRef::from_array_view(target_length.view())?,
            "input_states_1" => TensorRef::from_array_view(prev_state.0.view())?,
            "input_states_2" => TensorRef::from_array_view(prev_state.1.view())?,
        ];

        let outputs = self.decoder_joint.run(inputs)?;

        let logits = outputs
            .get("outputs")
            .ok_or_else(|| ParakeetError::OutputNotFound("outputs".to_string()))?
            .try_extract_array()?;
        let state1 = outputs
            .get("output_states_1")
            .ok_or_else(|| ParakeetError::OutputNotFound("output_states_1".to_string()))?
            .try_extract_array()?;
        let state2 = outputs
            .get("output_states_2")
            .ok_or_else(|| ParakeetError::OutputNotFound("output_states_2".to_string()))?
            .try_extract_array()?;

        // Squeeze outputs like Python (remove batch dimension)
        let logits = logits.remove_axis(ndarray::Axis(0));

        // Convert ArrayD back to Array3 to match expected return type
        let state1_3d = state1.to_owned().into_dimensionality::<ndarray::Ix3>()?;
        let state2_3d = state2.to_owned().into_dimensionality::<ndarray::Ix3>()?;

        Ok((logits.to_owned(), (state1_3d, state2_3d)))
    }

    pub fn recognize_batch(
        &mut self,
        waveforms: &ArrayViewD<f32>,
        waveforms_len: &ArrayViewD<i64>,
    ) -> Result<Vec<TimestampedResult>, ParakeetError> {
        // Preprocess and encode
        let (features, features_lens) = self.preprocess(waveforms, waveforms_len)?;
        let (encoder_out, encoder_out_lens) =
            self.encode(&features.view(), &features_lens.view())?;

        // Decode for each batch item
        let mut results = Vec::new();
        for (encodings, &encodings_len) in encoder_out.outer_iter().zip(encoder_out_lens.iter()) {
            let (tokens, timestamps) =
                self.decode_sequence(&encodings.view(), encodings_len as usize)?;
            let result = self.decode_tokens(tokens, timestamps);
            results.push(result);
        }

        Ok(results)
    }

    fn decode_sequence(
        &mut self,
        encodings: &ArrayViewD<f32>, // [time_steps, 1024]
        encodings_len: usize,
    ) -> Result<(Vec<i32>, Vec<usize>), ParakeetError> {
        let mut prev_state = self.create_decoder_state()?;
        let mut tokens = Vec::new();
        let mut timestamps = Vec::new();

        let mut t = 0;
        let mut emitted_tokens = 0;

        while t < encodings_len {
            let encoder_step = encodings.slice(ndarray::s![t, ..]);
            // Convert to dynamic dimension to match decode_step parameter type
            let encoder_step_dyn = encoder_step.to_owned().into_dyn();
            let (probs, new_state) =
                self.decode_step(&tokens, &prev_state, &encoder_step_dyn.view())?;

            // For TDT models, split output into vocab logits and duration logits
            // output[:vocab_size] = vocabulary logits
            // output[vocab_size:] = duration logits
            let vocab_logits_slice = probs.as_slice().ok_or_else(|| {
                ParakeetError::Shape(ndarray::ShapeError::from_kind(
                    ndarray::ErrorKind::IncompatibleShape,
                ))
            })?;

            let is_tdt = probs.len() > self.vocab_size;
            let (vocab_logits, duration_logits) = if is_tdt {
                let (v, d) = vocab_logits_slice.split_at(self.vocab_size);
                (v, Some(d))
            } else {
                (vocab_logits_slice, None)
            };

            // Get argmax token from vocabulary logits only
            let token = vocab_logits
                .iter()
                .enumerate()
                .max_by(|(_, a), (_, b)| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal))
                .map(|(idx, _)| idx as i32)
                .unwrap_or(self.blank_idx);

            if token != self.blank_idx {
                prev_state = new_state;
                tokens.push(token);
                timestamps.push(t);
                emitted_tokens += 1;
            }

            if let Some(duration_logits) = duration_logits {
                // TDT: advance by the model's predicted duration (frames to skip).
                let dur_idx = duration_logits
                    .iter()
                    .enumerate()
                    .max_by(|(_, a), (_, b)| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal))
                    .map(|(idx, _)| idx)
                    .unwrap_or(0);
                let mut skip = TDT_DURATIONS.get(dur_idx).copied().unwrap_or(1);

                // Ensure forward progress on blank-with-zero-duration, and cap
                // same-frame emissions to avoid runaway repetition.
                if skip == 0 && (token == self.blank_idx || emitted_tokens >= MAX_TOKENS_PER_STEP) {
                    skip = 1;
                }
                if skip > 0 {
                    t += skip;
                    emitted_tokens = 0;
                }
            } else {
                // RNN-T greedy: advance one frame on blank or after emission cap.
                if token == self.blank_idx || emitted_tokens >= MAX_TOKENS_PER_STEP {
                    t += 1;
                    emitted_tokens = 0;
                }
            }
        }

        Ok((tokens, timestamps))
    }

    fn decode_tokens(&self, ids: Vec<i32>, timestamps: Vec<usize>) -> TimestampedResult {
        let tokens: Vec<String> = ids
            .iter()
            .filter_map(|&id| {
                let idx = id as usize;
                if idx < self.vocab.len() {
                    Some(self.vocab[idx].clone())
                } else {
                    None
                }
            })
            .collect();

        let text = clean_text(&tokens.join(""));

        let float_timestamps: Vec<f32> = timestamps
            .iter()
            .map(|&t| WINDOW_SIZE * SUBSAMPLING_FACTOR as f32 * t as f32)
            .collect();

        TimestampedResult {
            text,
            timestamps: float_timestamps,
            tokens,
        }
    }

    pub fn transcribe_samples(
        &mut self,
        samples: Vec<f32>,
    ) -> Result<TimestampedResult, ParakeetError> {
        let batch_size = 1;
        let samples_len = samples.len();

        // Create waveforms array [batch_size, samples_len]
        let waveforms = Array2::from_shape_vec((batch_size, samples_len), samples)?.into_dyn();

        // Create waveforms_lens array [batch_size] with the actual length
        let waveforms_lens = Array1::from_vec(vec![samples_len as i64]).into_dyn();

        // Run recognition to get detailed results
        let results = self.recognize_batch(&waveforms.view(), &waveforms_lens.view())?;

        // Extract the first (and only) result
        let timestamped_result = results.into_iter().next().ok_or_else(|| {
            ParakeetError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "No transcription result returned",
            ))
        })?;

        Ok(timestamped_result)
    }
}

/// SentencePiece detokenizer cleanup, the hand-written equivalent of Meetily's
/// `\A\s|\s\B|(\s)\b` regex over the joined tokens: drop a space at the very start, and drop a
/// space that is not followed by a word character (another space, punctuation or the end), so
/// `▁hello▁ , ▁world` becomes `hello, world` and never ` hello , world`.
fn clean_text(joined: &str) -> String {
    let chars: Vec<char> = joined.chars().collect();
    let mut out = String::with_capacity(joined.len());
    for (i, &c) in chars.iter().enumerate() {
        if c == ' ' {
            let first = i == 0;
            let next_is_word = chars.get(i + 1).is_some_and(|n| n.is_alphanumeric());
            if first || !next_is_word {
                continue;
            }
        }
        out.push(c);
    }
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_text_matches_the_sentencepiece_cleanup() {
        // " hello ,  world " -> "hello, world"
        assert_eq!(clean_text(" hello ,  world "), "hello, world");
        assert_eq!(clean_text("hello world"), "hello world");
        assert_eq!(clean_text("  "), "");
        assert_eq!(clean_text(" it 's "), "it's");
        assert_eq!(clean_text("don 't stop"), "don't stop");
        // A space before a word character is kept.
        assert_eq!(clean_text("a b"), "a b");
    }

    /// Writes `vocab.txt` into a fresh per-test directory and returns the directory.
    fn vocab_dir(name: &str, content: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("qc-vocab-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("vocab.txt"), content).unwrap();
        dir
    }

    #[test]
    fn load_vocab_maps_ids_swaps_the_sentencepiece_marker_and_finds_blank() {
        let dir = vocab_dir("ok", "<unk> 0\n\u{2581}the 1\n<blk> 3\n");
        let (vocab, blank) = ParakeetModel::load_vocab(&dir).unwrap();
        // Sized to the largest id; an id with no line stays empty; U+2581 becomes a space.
        assert_eq!(vocab, vec!["<unk>", " the", "", "<blk>"]);
        assert_eq!(blank, 3);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_vocab_skips_malformed_lines() {
        // A single field, a non-numeric id and a blank line are ignored, not fatal.
        let dir = vocab_dir("skip", "lonely\nword abc\n\n<blk> 1\na 0\n");
        let (vocab, blank) = ParakeetModel::load_vocab(&dir).unwrap();
        assert_eq!(vocab, vec!["a", "<blk>"]);
        assert_eq!(blank, 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_vocab_without_blank_token_is_invalid_data() {
        let dir = vocab_dir("noblank", "a 0\nb 1\n");
        match ParakeetModel::load_vocab(&dir) {
            Err(ParakeetError::Io(e)) => {
                assert_eq!(e.kind(), std::io::ErrorKind::InvalidData);
                assert!(e.to_string().contains("<blk>"));
            }
            other => panic!("expected InvalidData, got ok={}", other.is_ok()),
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_vocab_missing_file_is_an_io_error() {
        let dir = std::env::temp_dir().join(format!("qc-vocab-absent-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        assert!(matches!(
            ParakeetModel::load_vocab(&dir),
            Err(ParakeetError::Io(_))
        ));
    }
}
