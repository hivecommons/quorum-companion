//! On-device transcription (spike B, hivecommons/hive#21410): Silero segmentation per channel,
//! then Parakeet TDT 0.6B v3 int8 on each utterance, and the text is sent to the hive instead
//! of the audio. Off by default (`transcribe_locally` in Settings); nothing here runs unless
//! the person turned that setting on.
//!
//! The pipeline per channel is the speech filter (spike A: high-pass, RNNoise on the mic,
//! Silero gating), then a Silero segmenter that cuts utterances the way quorum's energy
//! segmenter would, then one Parakeet pass per utterance. The utterance's start and end (on the
//! channel's audio clock, milliseconds) travel with the text, so the hive's segments keep their
//! timing without any audio leaving the laptop.
//!
//! The model is Parakeet TDT 0.6B v3 (NVIDIA NeMo) under CC-BY-4.0, int8 ONNX export by
//! istupakov; it is downloaded on first use (about 671 MB) into the app's data directory and
//! never bundled. ONNX Runtime is the library the bundle already ships for smart-turn. See
//! NOTICE for the attributions, and the About box in Settings.
//!
//! Borrowed from Meetily (MIT, commit 2166bc6), copyright headers kept in the adapted files:
//! the inference core (`model.rs`), the download and lifecycle (`engine.rs`) and the provider
//! role this module plays (Meetily's `audio/transcription/parakeet_provider.rs`).

pub mod engine;
pub mod model;
pub mod segment;

#[cfg(test)]
mod scorecard;

pub use engine::{download, is_downloaded, model_dir, Engine, Progress, TOTAL_BYTES};
pub use segment::{Segmenter, SegmenterConfig, Utterance};

use std::path::{Path, PathBuf};

use crate::audio::Channel;

/// One text segment ready for the hive: the utterance's times and its transcription.
#[derive(Debug, PartialEq)]
pub struct TextSegment {
    pub channel: Channel,
    /// The channel's text-segment sequence number, from 0.
    pub seq: u64,
    pub start_ms: u64,
    pub end_ms: u64,
    pub speech_end_ms: u64,
    pub text: String,
}

/// Where the ONNX Runtime library and the model live for one session.
#[derive(Clone, Debug)]
pub struct Paths {
    /// The ONNX Runtime dynamic library the bundle already ships (smart-turn's).
    pub runtime: PathBuf,
    /// The model directory under the app's data directory.
    pub model_dir: PathBuf,
}

impl Paths {
    /// Both under the app's data directory, with the runtime where the bundle puts it.
    pub fn new(data_dir: &Path, resource_dir: &Path) -> Paths {
        Paths {
            runtime: crate::smart_turn::bundled_runtime(resource_dir),
            model_dir: model_dir(data_dir),
        }
    }
}

/// The local pipeline for one capture session: a segmenter per channel and one shared model.
/// Feed it the filtered PCM of each channel (any frame sizes); it hands finished text segments
/// to the caller in spoken order.
pub struct LocalTranscription {
    engine: Engine,
    segmenters: Vec<(Channel, Segmenter)>,
    /// Per-channel text-segment sequence numbers.
    seqs: Vec<u64>,
    /// The session's first transcription error, until [`LocalTranscription::take_fault`].
    fault: Option<String>,
    faulted: bool,
}

/// Prepares local transcription at session start: downloads the model when it is not on disk
/// (reporting progress), loads it, and proves the Silero segmenter can be built, so a person who
/// cannot use local transcription knows at once and no meeting is left open. The pipeline itself
/// is assembled on the capture thread (`LocalTranscription::new`), because Silero keeps raw
/// pointers that must not cross threads.
pub fn prepare(paths: &Paths, on_progress: impl FnMut(Progress)) -> Result<Engine, String> {
    if !is_downloaded(&paths.model_dir) {
        download(&paths.model_dir, engine::SOURCE_BASE_URL, on_progress)?;
    }
    let engine = Engine::new();
    engine.load(&paths.model_dir, &paths.runtime)?;
    // Prove the segmenter builds before the meeting starts.
    drop(Segmenter::new(SegmenterConfig::default())?);
    Ok(engine)
}

impl LocalTranscription {
    /// Assembles the pipeline on the capture thread around an engine `prepare` loaded.
    pub fn new(engine: Engine, threshold: f32) -> Result<LocalTranscription, String> {
        let config = SegmenterConfig {
            threshold,
            ..SegmenterConfig::default()
        };
        let mut segmenters = Vec::new();
        for channel in [Channel::Call, Channel::Mic] {
            segmenters.push((channel, Segmenter::new(config)?));
        }
        Ok(LocalTranscription {
            engine,
            segmenters,
            seqs: vec![0, 0],
            fault: None,
            faulted: false,
        })
    }

    /// The session's first transcription error, handed out once: that utterance is missing from
    /// the record, and a model that fails on every one must not flood the diagnostics log.
    pub fn take_fault(&mut self) -> Option<String> {
        self.fault.take()
    }

    /// Feeds one channel's filtered PCM and returns the text segments it completed, in spoken
    /// order. Transcription runs inline: the capture reader waits for it, which keeps both
    /// channels' segments ordered (and is what the scorecard measures as the local STT cost).
    pub fn push(&mut self, channel: Channel, pcm: &[u8]) -> Vec<TextSegment> {
        let Some(index) = self.segmenters.iter().position(|(c, _)| *c == channel) else {
            return Vec::new();
        };
        let utterances = self.segmenters[index].1.push(pcm);
        self.utterances(channel, index, utterances)
    }

    /// Ends the open utterances (the capture stopped), transcribing them.
    pub fn flush(&mut self) -> Vec<TextSegment> {
        let mut out = Vec::new();
        for index in 0..self.segmenters.len() {
            let channel = self.segmenters[index].0;
            if let Some(u) = self.segmenters[index].1.flush() {
                out.extend(self.utterances(channel, index, vec![u]));
            }
        }
        out
    }

    fn utterances(
        &mut self,
        channel: Channel,
        index: usize,
        utterances: Vec<Utterance>,
    ) -> Vec<TextSegment> {
        let mut out = Vec::new();
        for u in utterances {
            let samples: Vec<f32> = u
                .samples
                .iter()
                .map(|&s| s as f32 / i16::MAX as f32)
                .collect();
            let text = match self.engine.transcribe(&samples) {
                Ok(text) => text,
                Err(e) => {
                    if !self.faulted {
                        self.faulted = true;
                        self.fault = Some(e);
                    }
                    continue;
                }
            };
            if text.is_empty() {
                continue;
            }
            let seq = self.seqs[index];
            self.seqs[index] += 1;
            out.push(TextSegment {
                channel,
                seq,
                start_ms: u.start_ms,
                end_ms: u.end_ms,
                speech_end_ms: u.speech_end_ms,
                text,
            });
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dropped_utterance_is_reported_once_per_session() {
        // An engine with no model loaded fails every transcription.
        let mut pipeline = LocalTranscription {
            engine: Engine::new(),
            segmenters: Vec::new(),
            seqs: vec![0, 0],
            fault: None,
            faulted: false,
        };
        let utterance = || Utterance {
            samples: vec![0; 16],
            start_ms: 0,
            end_ms: 1,
            speech_end_ms: 1,
        };
        assert!(pipeline
            .utterances(Channel::Mic, 1, vec![utterance(), utterance()])
            .is_empty());
        assert_eq!(
            pipeline.take_fault().as_deref(),
            Some("no Parakeet model loaded")
        );
        pipeline.utterances(Channel::Mic, 1, vec![utterance()]);
        assert_eq!(pipeline.take_fault(), None);
    }

    #[test]
    fn the_model_is_never_bundled_but_lives_under_the_app_data_dir() {
        let paths = Paths::new(Path::new("/data"), Path::new("/res"));
        assert!(paths
            .model_dir
            .ends_with("models/parakeet/parakeet-tdt-0.6b-v3-int8"));
        assert!(!paths.model_dir.starts_with("/res"));
    }

    #[test]
    fn the_runtime_is_the_one_smart_turn_loads() {
        // The process loads ONNX Runtime once, from whichever model starts first, so both must
        // name the same bundled library.
        let res = Path::new("/res");
        let paths = Paths::new(Path::new("/data"), res);
        assert_eq!(
            paths.runtime,
            crate::smart_turn::ModelPaths::bundled(res).runtime
        );
    }

    #[test]
    fn a_pipeline_without_a_model_cannot_prepare_but_reports_why() {
        // A regular file where the model directory's parent should be: the download cannot even
        // create the directory, so this fails at once instead of fetching 671 MB.
        let dir = std::env::temp_dir().join(format!("qc-parakeet-nostart-{}", std::process::id()));
        let _ = std::fs::remove_file(&dir);
        std::fs::write(&dir, b"not a directory").unwrap();
        let paths = Paths {
            runtime: Path::new("/nonexistent").to_path_buf(),
            model_dir: dir.join("model"),
        };
        let err = prepare(&paths, |_| {}).unwrap_err();
        assert!(!err.is_empty(), "the failure must say why");
        let _ = std::fs::remove_file(&dir);
    }
}
