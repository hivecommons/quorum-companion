//! Smart-turn's audio front end: the Whisper-compatible log-mel features that smart-turn v3.2
//! (`smart-turn-v3.2-cpu.onnx`, pipecat-ai/smart-turn-v3) takes as input.
//!
//! This is C2 groundwork for hivecommons/hive#21472 and is dormant: nothing in the capture path
//! calls it yet. The ONNX inference that consumes these features, and the hook at
//! `QUORUM_COMPANION_EARLY_MS`, are separate steps.
//!
//! It reproduces what the quorum sidecar (`tools/smart-turn/server.py`) does with HuggingFace's
//! `WhisperFeatureExtractor(chunk_length=8)` and `do_normalize=True`:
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
//! dependency.

// Dormant until the in-process inference step calls it (hivecommons/hive#21472).
#![cfg_attr(not(test), allow(dead_code))]

use std::f64::consts::PI;

/// The model's sample rate.
pub const SAMPLE_RATE_HZ: usize = 16_000;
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
            for (mel, filter) in self.filters.chunks_exact(N_BINS).enumerate() {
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
        if n % p == 0 {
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
    for (mel, row) in filters.chunks_exact_mut(N_BINS).enumerate() {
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
}
