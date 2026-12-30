//! Smart-turn v3.2 (`smart-turn-v3.2-cpu.onnx`, pipecat-ai/smart-turn-v3) in process: the
//! Whisper-compatible log-mel front end and the ONNX inference that turns its features into a
//! turn-completion probability.
//!
//! This is C2 for hivecommons/hive#21472: the early-turn hook (turn.rs) calls it, on a worker
//! thread, when the person turned smart-turn on in Settings (off by default, so most sessions
//! never load it), and the bundle self-test (`--smart-turn-selftest`) runs it on each OS in CI to
//! prove the bundled ONNX Runtime loads and scores a known input.
//!
//! The front end reproduces what the quorum sidecar (`tools/smart-turn/server.py`) does with
//! HuggingFace's `WhisperFeatureExtractor(chunk_length=8)` and `do_normalize=True`:
//!
//! 1. keep the last 8 s of 16 kHz mono audio, or zero-pad on the left to 8 s (left, so the end of
//!    the turn sits at the end of the window, which is what the model was trained on);
//! 2. normalize the window to zero mean and unit variance;
//! 3. a centered STFT (reflect padding, 400-point periodic Hann window, hop 160), power spectrum;
//! 4. 80 Slaney mel filters over 0-8 kHz, `log10` with a 1e-10 floor, drop the last frame;
//! 5. clamp to 8 below the window's maximum, then `(x + 4) / 4`.
//!
//! The output is `[80 mels][800 frames]` row major, the model's `input_features` layout. The
//! parity test checks it against features the extractor produced
//! (`fixtures/smart-turn/make_mel_reference.py`); model numbers are not trusted unless it passes.
//! The FFT is a small mixed-radix one written here (400 = 2^4 * 5^2), so there is no new
//! dependency for it.
//!
//! Inference uses `ort` with `load-dynamic`: ONNX Runtime is not linked into the binary but loaded
//! at runtime from the copy the bundle ships (`scripts/fetch-smart-turn.sh` stages it, and the
//! model, into `src-tauri/smart-turn/`). The session runs on one thread with every graph
//! optimization, as the sidecar does, and the model's single output is already the probability.

// Test-only helpers (ModelPaths::staged) would otherwise warn in the binary.
#![cfg_attr(not(test), allow(dead_code))]

use std::path::{Path, PathBuf};

use ort::environment::Environment;
use ort::session::builder::GraphOptimizationLevel;
use ort::session::Session;
use ort::value::Tensor;

use crate::ort_runtime;

use std::f64::consts::PI;

/// The model's sample rate.
pub const SAMPLE_RATE_HZ: usize = 16_000;
/// The model scores the capture stream's PCM — `turn.rs` sizes its windows from this rate and
/// feeds the filtered stream into them — so the model's rate must equal the stream's
/// (`capture/common`'s `TARGET_RATE`). Checked at compile time rather than left coincidental.
const _: () = assert!(
    SAMPLE_RATE_HZ == quorum_capture_common::TARGET_RATE as usize,
    "smart-turn's model rate must match the companion's stream rate"
);
/// The model's window: the last 8 s of the turn.
pub const WINDOW_SAMPLES: usize = 8 * SAMPLE_RATE_HZ;
/// Mel bins per frame.
pub const N_MELS: usize = 80;
/// STFT size, Whisper's 25 ms frame.
const N_FFT: usize = 400;
/// STFT hop, Whisper's 10 ms.
const HOP: usize = 160;
/// Frames in the window (the STFT's last frame is dropped, as Whisper does).
pub const N_FRAMES: usize = WINDOW_SAMPLES / HOP;
/// One-sided spectrum bins.
const N_BINS: usize = N_FFT / 2 + 1;
/// Highest mel filter edge.
const MAX_FREQUENCY_HZ: f64 = 8_000.0;
/// `log10` floor for the mel energies.
const MEL_FLOOR: f64 = 1e-10;
/// Dynamic range kept below the window's maximum, in `log10` units.
const DYNAMIC_RANGE: f64 = 8.0;
/// Added to the variance before the square root in the normalization.
const NORM_EPSILON: f64 = 1e-7;

type Complex = (f64, f64);

/// Precomputed window, twiddles and mel filters. Build once and reuse.
pub struct LogMel {
    window: Vec<f64>,
    twiddles: Vec<Complex>,
    /// `[N_MELS][N_BINS]` row major.
    filters: Vec<f64>,
}

impl Default for LogMel {
    fn default() -> Self {
        Self::new()
    }
}

impl LogMel {
    pub fn new() -> Self {
        let window = (0..N_FFT)
            .map(|n| 0.5 - 0.5 * (2.0 * PI * n as f64 / N_FFT as f64).cos())
            .collect();
        let twiddles = (0..N_FFT)
            .map(|t| {
                let angle = -2.0 * PI * t as f64 / N_FFT as f64;
                (angle.cos(), angle.sin())
            })
            .collect();
        LogMel {
            window,
            twiddles,
            filters: mel_filters(),
        }
    }

    /// Log-mel features for `audio` (16 kHz mono in -1..1), `[N_MELS][N_FRAMES]` row major.
    pub fn features(&self, audio: &[f32]) -> Vec<f32> {
        let samples = normalized_window(audio);
        let padded = reflect_pad(&samples, N_FFT / 2);

        let mut log_mel = vec![0.0f64; N_MELS * N_FRAMES];
        let mut frame = vec![(0.0, 0.0); N_FFT];
        let mut spectrum = vec![(0.0, 0.0); N_FFT];
        let mut power = vec![0.0f64; N_BINS];
        for index in 0..N_FRAMES {
            let start = index * HOP;
            for ((slot, sample), weight) in frame
                .iter_mut()
                .zip(&padded[start..start + N_FFT])
                .zip(&self.window)
            {
                *slot = (sample * weight, 0.0);
            }
            fft(&frame, 0, 1, N_FFT, &self.twiddles, &mut spectrum);
            for (value, (re, im)) in power.iter_mut().zip(&spectrum) {
                *value = re * re + im * im;
            }
            for (mel, filter) in self.filters.as_chunks::<N_BINS>().0.iter().enumerate() {
                let energy: f64 = filter.iter().zip(&power).map(|(w, p)| w * p).sum();
                log_mel[mel * N_FRAMES + index] = energy.max(MEL_FLOOR).log10();
            }
        }

        let top = log_mel.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let floor = top - DYNAMIC_RANGE;
        log_mel
            .into_iter()
            .map(|value| ((value.max(floor) + 4.0) / 4.0) as f32)
            .collect()
    }
}

/// The last `WINDOW_SAMPLES` of `audio`, zero-padded on the left, normalized to zero mean and
/// unit variance (population variance plus `NORM_EPSILON`).
fn normalized_window(audio: &[f32]) -> Vec<f64> {
    let tail = &audio[audio.len().saturating_sub(WINDOW_SAMPLES)..];
    let mut samples = vec![0.0f64; WINDOW_SAMPLES - tail.len()];
    samples.extend(tail.iter().map(|&s| f64::from(s)));
    let count = samples.len() as f64;
    let mean = samples.iter().sum::<f64>() / count;
    let variance = samples.iter().map(|s| (s - mean) * (s - mean)).sum::<f64>() / count;
    let scale = 1.0 / (variance + NORM_EPSILON).sqrt();
    for sample in &mut samples {
        *sample = (*sample - mean) * scale;
    }
    samples
}

/// `samples` with `pad` samples mirrored on each side, not repeating the edge (numpy `reflect`).
fn reflect_pad(samples: &[f64], pad: usize) -> Vec<f64> {
    let len = samples.len();
    let mut padded = Vec::with_capacity(len + 2 * pad);
    padded.extend((1..=pad).rev().map(|i| samples[i]));
    padded.extend_from_slice(samples);
    padded.extend((1..=pad).map(|i| samples[len - 1 - i]));
    padded
}

fn smallest_factor(n: usize) -> usize {
    let mut p = 2;
    while p * p <= n {
        if n.is_multiple_of(p) {
            return p;
        }
        p += 1;
    }
    n
}

/// Mixed-radix decimation-in-time DFT of `input[offset + stride * j]` for `j` in `0..n`, into
/// `out[..n]`. `twiddles[t]` is `exp(-2 pi i t / N_FFT)`; `n` must divide `N_FFT`.
fn fft(
    input: &[Complex],
    offset: usize,
    stride: usize,
    n: usize,
    twiddles: &[Complex],
    out: &mut [Complex],
) {
    if n == 1 {
        out[0] = input[offset];
        return;
    }
    let p = smallest_factor(n);
    let m = n / p;
    let mut sub = vec![(0.0, 0.0); n];
    for (r, part) in sub.chunks_exact_mut(m).enumerate() {
        fft(input, offset + stride * r, stride * p, m, twiddles, part);
    }
    let step = twiddles.len() / n;
    for (index, slot) in out.iter_mut().take(n).enumerate() {
        let k = index % m;
        let mut acc = (0.0, 0.0);
        for r in 0..p {
            let (a, b) = sub[r * m + k];
            let (c, d) = twiddles[(r * index * step) % twiddles.len()];
            acc.0 += a * c - b * d;
            acc.1 += a * d + b * c;
        }
        *slot = acc;
    }
}

/// Slaney mel scale: linear below 1 kHz, logarithmic above.
fn hz_to_mel(hz: f64) -> f64 {
    if hz < 1_000.0 {
        3.0 * hz / 200.0
    } else {
        15.0 + (hz / 1_000.0).ln() * 27.0 / 6.4f64.ln()
    }
}

fn mel_to_hz(mel: f64) -> f64 {
    if mel < 15.0 {
        200.0 * mel / 3.0
    } else {
        1_000.0 * (6.4f64.ln() * (mel - 15.0) / 27.0).exp()
    }
}

/// Triangular Slaney-normalized mel filters over 0..`MAX_FREQUENCY_HZ`, `[N_MELS][N_BINS]`.
fn mel_filters() -> Vec<f64> {
    let mel_max = hz_to_mel(MAX_FREQUENCY_HZ);
    let edges: Vec<f64> = (0..N_MELS + 2)
        .map(|i| mel_to_hz(mel_max * i as f64 / (N_MELS + 1) as f64))
        .collect();
    let nyquist = SAMPLE_RATE_HZ as f64 / 2.0;
    let mut filters = vec![0.0f64; N_MELS * N_BINS];
    for (mel, row) in filters.as_chunks_mut::<N_BINS>().0.iter_mut().enumerate() {
        let (low, center, high) = (edges[mel], edges[mel + 1], edges[mel + 2]);
        let norm = 2.0 / (high - low);
        for (bin, weight) in row.iter_mut().enumerate() {
            let hz = nyquist * bin as f64 / (N_BINS - 1) as f64;
            let down = (hz - low) / (center - low);
            let up = (high - hz) / (high - center);
            *weight = down.min(up).max(0.0) * norm;
        }
    }
    filters
}

/// The model file, under the `smart-turn` resource directory.
pub const MODEL_FILE: &str = "smart-turn-v3.2-cpu.onnx";

/// ONNX Runtime's library file for this OS, as `scripts/fetch-smart-turn.sh` stages it.
#[cfg(target_os = "macos")]
pub const RUNTIME_FILE: &str = "libonnxruntime.dylib";
#[cfg(target_os = "windows")]
pub const RUNTIME_FILE: &str = "onnxruntime.dll";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub const RUNTIME_FILE: &str = "libonnxruntime.so";

/// The model's input name.
const INPUT_NAME: &str = "input_features";

/// The ONNX Runtime library the app bundle ships, given the app's resource directory: next to
/// the smart-turn model on Linux (`.deb`, AppImage) and Windows (`.msi`), and in
/// `Contents/Frameworks` on macOS, where the bundler signs it with the app. Every in-process
/// model (smart-turn, parakeet) loads this one file, so this is the only place that knows where
/// it is.
pub fn bundled_runtime(resource_dir: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        resource_dir.join("../Frameworks").join(RUNTIME_FILE)
    } else {
        resource_dir.join("smart-turn").join(RUNTIME_FILE)
    }
}

/// Where the ONNX Runtime library and the model are.
#[derive(Debug, Clone)]
pub struct ModelPaths {
    pub runtime: PathBuf,
    pub model: PathBuf,
}

impl ModelPaths {
    /// Where the bundle puts them, given the app's resource directory: the model under
    /// `smart-turn/` in the resources everywhere, the runtime at [`bundled_runtime`].
    pub fn bundled(resource_dir: &Path) -> Self {
        ModelPaths {
            runtime: bundled_runtime(resource_dir),
            model: resource_dir.join("smart-turn").join(MODEL_FILE),
        }
    }

    /// Both files in one directory, as `scripts/fetch-smart-turn.sh` stages them.
    pub fn staged(dir: &Path) -> Self {
        ModelPaths {
            runtime: dir.join(RUNTIME_FILE),
            model: dir.join(MODEL_FILE),
        }
    }
}

/// Smart-turn v3.2 with its front end: audio in, turn-completion probability out.
pub struct SmartTurn {
    mel: LogMel,
    session: Session,
}

/// A one-thread session with every graph optimization, as the sidecar configures it, plus the
/// precise quantized matmul, which the sidecar does not set. The model is int8 quantized, and on
/// x86-64 CPUs without VNNI ONNX Runtime's default U8S8 matmul can saturate. That is a suspected,
/// not a confirmed, cause of one known input scoring 0.15 instead of the sidecar's 0.89 on a
/// Linux CI runner whose CPU was not recorded. ONNX Runtime applies the setting only where that
/// overflow can happen (x86-64 without VNNI), so on Apple Silicon and VNNI CPUs the session is
/// the sidecar's. On x86-64 without VNNI the companion intentionally differs from a sidecar
/// without the setting.
fn session(environment: &Environment, model: &Path) -> ort::Result<Session> {
    let mut builder = Session::builder(environment)?
        .with_optimization_level(GraphOptimizationLevel::All)?
        .with_intra_threads(1)?
        .with_inter_threads(1)?
        .with_precise_qmm()?;
    builder.commit_from_file(model)
}

fn describe(context: &str, path: &Path, error: impl std::fmt::Display) -> String {
    format!("{context} {}: {error}", path.display())
}

impl SmartTurn {
    /// Loads ONNX Runtime from `paths.runtime` (once per process; later calls reuse the first
    /// library) and the model from `paths.model`.
    pub fn load(paths: &ModelPaths) -> Result<Self, String> {
        let environment = ort_runtime::environment(&paths.runtime)
            .map_err(|e| describe("loading ONNX Runtime from", &paths.runtime, e))?;
        let session = session(&environment, &paths.model)
            .map_err(|e| describe("loading the smart-turn model from", &paths.model, e))?;
        Ok(SmartTurn {
            mel: LogMel::new(),
            session,
        })
    }

    /// Probability that the turn ending at the end of `audio` (16 kHz mono in -1..1, only the
    /// last 8 s are used) is complete.
    pub fn probability(&mut self, audio: &[f32]) -> Result<f32, String> {
        let features = self.mel.features(audio);
        self.probability_of_features(features)
    }

    /// Probability for `[N_MELS][N_FRAMES]` row-major log-mel features.
    pub fn probability_of_features(&mut self, features: Vec<f32>) -> Result<f32, String> {
        if features.len() != N_MELS * N_FRAMES {
            return Err(format!(
                "expected {} features, got {}",
                N_MELS * N_FRAMES,
                features.len()
            ));
        }
        let input = Tensor::from_array(([1usize, N_MELS, N_FRAMES], features))
            .map_err(|e| format!("building the input tensor: {e}"))?;
        let outputs = self
            .session
            .run(ort::inputs![INPUT_NAME => input])
            .map_err(|e| format!("running smart-turn: {e}"))?;
        let (_, values) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| format!("reading the smart-turn output: {e}"))?;
        let probability = *values
            .first()
            .ok_or_else(|| "smart-turn returned an empty output".to_string())?;
        if !(0.0..=1.0).contains(&probability) {
            return Err(format!(
                "smart-turn returned {probability}, not a probability"
            ));
        }
        Ok(probability)
    }
}

/// The bundle self-test: loads the bundled runtime and model, scores one second of silence and
/// prints the probability. Returns the process exit code (0 on success). CI runs it from the
/// installed `.app`, `.msi`, `.deb` and AppImage, so a runtime that is missing, cannot be
/// located or will not load fails the build. Not reachable from the capture path.
pub fn selftest(resource_dir: Result<PathBuf, String>) -> i32 {
    let result = resource_dir.and_then(|dir| {
        let paths = ModelPaths::bundled(&dir);
        let mut model = SmartTurn::load(&paths)?;
        let probability = model.probability(&[0.0; SAMPLE_RATE_HZ])?;
        Ok((paths, probability))
    });
    match result {
        Ok((paths, probability)) => {
            println!(
                "smart-turn ok: runtime {}, model {}, silence probability {probability:.6}",
                paths.runtime.display(),
                paths.model.display()
            );
            0
        }
        Err(error) => {
            eprintln!("smart-turn self-test failed: {error}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Features from HuggingFace `WhisperFeatureExtractor`, the extractor the quorum sidecar
    /// uses. Regenerate with `fixtures/smart-turn/make_mel_reference.py`.
    const REFERENCE: &str = include_str!("../fixtures/smart-turn/mel_reference.json");
    /// The reference is rounded to 6 decimals; the extractor's complex64 STFT adds about 1e-6.
    const TOLERANCE: f32 = 1e-4;

    #[test]
    fn matches_whisper_feature_extractor() {
        let reference: serde_json::Value = serde_json::from_str(REFERENCE).unwrap();
        let audio: Vec<f32> = reference["pcm_s16"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_i64().unwrap() as f32 / 32768.0)
            .collect();
        let frames = reference["frames"].as_array().unwrap();
        let expected = reference["features"].as_array().unwrap();
        assert_eq!(frames.len(), expected.len());

        let features = LogMel::new().features(&audio);
        assert_eq!(features.len(), N_MELS * N_FRAMES);

        for (frame, column) in frames.iter().zip(expected) {
            let frame = frame.as_u64().unwrap() as usize;
            let column = column.as_array().unwrap();
            assert_eq!(column.len(), N_MELS);
            for (mel, want) in column.iter().enumerate() {
                let want = want.as_f64().unwrap() as f32;
                let got = features[mel * N_FRAMES + frame];
                let diff = (got - want).abs();
                assert!(
                    diff <= TOLERANCE,
                    "mel {mel} frame {frame}: got {got}, extractor {want} (diff {diff})"
                );
            }
        }
    }

    #[test]
    fn silence_is_the_floor_everywhere() {
        // Normalized silence is all zeros, so every mel energy hits the 1e-10 floor:
        // (log10(1e-10) + 4) / 4 = -1.5, as the extractor returns.
        let features = LogMel::new().features(&[0.0; SAMPLE_RATE_HZ]);
        assert!(features.iter().all(|&v| (v + 1.5).abs() < 1e-6));
    }

    #[test]
    fn keeps_only_the_last_eight_seconds() {
        let tone = |i: usize| (i as f32 * 0.037).sin() * 0.2 + ((i * 7919) % 101) as f32 * 1e-3;
        let long: Vec<f32> = (0..WINDOW_SAMPLES + 12_345).map(tone).collect();
        let mel = LogMel::new();
        assert_eq!(
            mel.features(&long),
            mel.features(&long[long.len() - WINDOW_SAMPLES..])
        );
    }

    #[test]
    fn fft_matches_a_direct_dft() {
        let mel = LogMel::new();
        let input: Vec<Complex> = (0..N_FFT)
            .map(|i| (((i * 31) % 17) as f64 - 8.0, ((i * 7) % 5) as f64 - 2.0))
            .collect();
        let mut fast = vec![(0.0, 0.0); N_FFT];
        fft(&input, 0, 1, N_FFT, &mel.twiddles, &mut fast);
        for (k, got) in fast.iter().enumerate() {
            let mut want = (0.0, 0.0);
            for (n, (a, b)) in input.iter().enumerate() {
                let (c, d) = mel.twiddles[(k * n) % N_FFT];
                want.0 += a * c - b * d;
                want.1 += a * d + b * c;
            }
            assert!((got.0 - want.0).abs() < 1e-9 && (got.1 - want.1).abs() < 1e-9);
        }
    }

    /// Probabilities the quorum sidecar's onnxruntime gave for known inputs. Regenerate with
    /// `fixtures/smart-turn/make_probability_reference.py`. ONNX Runtime picks its int8 matmul
    /// kernel by CPU (on x86-64, with or without VNNI), so a mismatch can depend on the machine
    /// the test runs on: the assertions name the CPU so a failure can be traced to one.
    const PROBABILITY_REFERENCE: &str =
        include_str!("../fixtures/smart-turn/probability_reference.json");
    /// The front end is within 1e-4 of the extractor and CPU kernels differ slightly by OS.
    const PROBABILITY_TOLERANCE: f32 = 2e-3;

    /// The runtime and model `scripts/fetch-smart-turn.sh` staged for the build. The build
    /// scripts (and so CI on every OS) stage them before `cargo test`; this fails, rather than
    /// skips, when they are missing, so CI cannot pass without running the model.
    fn staged_model() -> SmartTurn {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("smart-turn");
        SmartTurn::load(&ModelPaths::staged(&dir)).unwrap_or_else(|e| {
            panic!("{e} (run scripts/fetch-smart-turn.sh to stage ONNX Runtime and the model)")
        })
    }

    /// The CPU the test runs on, for parity failure messages. VNNI is read from `/proc/cpuinfo`
    /// and so is only known on Linux; GitHub-hosted runners do not pin a CPU model.
    fn cpu() -> String {
        let info = std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
        let model = info
            .lines()
            .find(|line| line.starts_with("model name"))
            .and_then(|line| line.split(':').nth(1))
            .map(str::trim)
            .unwrap_or("model unknown");
        let has_vnni = info
            .split_whitespace()
            .any(|flag| flag == "avx512_vnni" || flag == "avx_vnni");
        let vnni = match (info.is_empty(), has_vnni) {
            (true, _) => "unknown",
            (false, true) => "yes",
            (false, false) => "no",
        };
        format!("{} {model}, VNNI {vnni}", std::env::consts::ARCH)
    }

    fn reference_probability(key: &str) -> f32 {
        let reference: serde_json::Value = serde_json::from_str(PROBABILITY_REFERENCE).unwrap();
        reference[key].as_f64().unwrap() as f32
    }

    #[test]
    fn scores_known_inputs_like_the_sidecar() {
        let mut model = staged_model();

        let silence = model.probability(&[0.0; SAMPLE_RATE_HZ]).unwrap();
        let want = reference_probability("silence");
        assert!(
            (silence - want).abs() <= PROBABILITY_TOLERANCE,
            "silence: got {silence}, sidecar {want} (CPU: {})",
            cpu()
        );

        let reference: serde_json::Value = serde_json::from_str(REFERENCE).unwrap();
        let audio: Vec<f32> = reference["pcm_s16"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_i64().unwrap() as f32 / 32768.0)
            .collect();
        let glide = model.probability(&audio).unwrap();
        let want = reference_probability("mel_reference");
        assert!(
            (glide - want).abs() <= PROBABILITY_TOLERANCE,
            "mel_reference input: got {glide}, sidecar {want} (CPU: {})",
            cpu()
        );
    }

    #[test]
    fn rejects_features_of_the_wrong_size() {
        let mut model = staged_model();
        assert!(model.probability_of_features(vec![0.0; 10]).is_err());
    }

    #[test]
    fn bundled_paths_follow_each_bundle_layout() {
        let paths = ModelPaths::bundled(Path::new("res"));
        assert_eq!(paths.model, Path::new("res/smart-turn").join(MODEL_FILE));
        if cfg!(target_os = "macos") {
            assert_eq!(
                paths.runtime,
                Path::new("res/../Frameworks").join(RUNTIME_FILE)
            );
        } else {
            assert_eq!(
                paths.runtime,
                Path::new("res/smart-turn").join(RUNTIME_FILE)
            );
        }
    }

    #[test]
    fn selftest_fails_without_a_runtime() {
        let missing = std::env::temp_dir().join("quorum-smart-turn-no-such-dir");
        assert_eq!(selftest(Ok(missing)), 1);
        assert_eq!(selftest(Err("no resource dir".into())), 1);
    }
}
