//! The capture path's speech filter: a high-pass filter, RNNoise noise suppression and Silero
//! voice activity detection, all on the laptop, before the PCM is chunked and uploaded.
//!
//! The capture helpers emit 16 kHz mono s16le. The stage runs per channel across that stream and
//! is deliberately additive: it never changes the frame protocol or the sample count, so the
//! chunker (`audio.rs`) and quorum's segmenter (`src/companion/segmenter.ts`, RMS threshold and a
//! 500 ms silence window) keep working unchanged. Windows the model says are not speech go out as
//! digital silence, which is exactly what the segmenter already treats as silence.
//!
//! - `mic`: first-order high-pass (rumble and DC), then RNNoise at its native 48 kHz, then Silero.
//! - `call`: Silero only. The meeting app has already denoised the far end.
//!
//! `FilterConfig::enabled` turns the whole stage off, which passes every byte through untouched
//! (today's pipeline) so a session can be A/B compared.
//!
//! Attribution: Silero VAD weights and architecture are from [snakers4/silero-vad] (MIT), through
//! the `silero-vad-crs` crate (MIT; a C port with the weights embedded, so there is no ONNX
//! Runtime and no downloaded model); RNNoise is Xiph's, through the `nnnoiseless` crate
//! (BSD-3-Clause). See `NOTICE`.
//!
//! [snakers4/silero-vad]: https://github.com/snakers4/silero-vad

use nnnoiseless::DenoiseState;
use silero_vad_crs::SileroVad;

/// The companion's audio rate, the rate the helpers emit and the contract expects: read from
/// `capture/common`'s `TARGET_RATE` rather than restated. Of the filter's math only the high-pass
/// corner (`HighPass::new`) scales with it; the window and frame sizes below are sample-count
/// facts of the models, pinned to 16 kHz by their own comments, and keep their sizes across a
/// rate change — which the `CHUNK_BYTES` pin test (audio.rs) and smart-turn's const assert are
/// there to catch, not this module's window math.
pub const SAMPLE_RATE_HZ: usize = quorum_capture_common::TARGET_RATE as usize;
/// Silero's window at 16 kHz: 512 samples (32 ms). The barge-in trigger (barge.rs) scores the
/// same window.
pub const VAD_WINDOW: usize = 512;
/// RNNoise's native frame: 480 samples at 48 kHz, i.e. 160 samples (10 ms) at 16 kHz.
const RNNOISE_FRAME_16K: usize = 160;
const RNNOISE_FRAME_48K: usize = 480;
/// The default high-pass corner: below speech, above most room rumble and DC offset.
pub const DEFAULT_HIGHPASS_HZ: f32 = 80.0;
/// The default Silero probability above which a window counts as speech.
pub const DEFAULT_VAD_THRESHOLD: f32 = 0.5;
/// Windows kept after the last speech window, so a word's tail is never clipped to silence.
pub const SPEECH_HANGOVER_WINDOWS: usize = 2;
const BYTES_PER_SAMPLE: usize = 2;
const I16_MAX: f32 = i16::MAX as f32;
const I16_MIN: f32 = i16::MIN as f32;

/// How the stage should behave for one capture session.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FilterConfig {
    /// Run high-pass, RNNoise and Silero. When false every byte passes through untouched.
    pub enabled: bool,
    /// High-pass corner in Hz (mic only). 0 disables the high-pass.
    pub highpass_hz: f32,
    /// Silero speech probability at or above which a 32 ms window is kept. Clamped to 0..=1.
    pub vad_threshold: f32,
}

impl Default for FilterConfig {
    fn default() -> Self {
        FilterConfig {
            enabled: true,
            highpass_hz: DEFAULT_HIGHPASS_HZ,
            vad_threshold: DEFAULT_VAD_THRESHOLD,
        }
    }
}

impl FilterConfig {
    /// The config a capture session should use for the given settings.
    pub fn from_settings(enabled: bool, vad_threshold: f32) -> Self {
        FilterConfig {
            enabled,
            highpass_hz: DEFAULT_HIGHPASS_HZ,
            vad_threshold: vad_threshold.clamp(0.0, 1.0),
        }
    }
}

/// A first-order high-pass, applied to samples on the int16 scale.
#[derive(Clone, Copy, Debug)]
struct HighPass {
    alpha: f32,
    x1: f32,
    y1: f32,
}

impl HighPass {
    fn new(cutoff_hz: f32, sample_rate_hz: f32) -> Self {
        if cutoff_hz <= 0.0 || sample_rate_hz <= 0.0 {
            return HighPass {
                alpha: 0.0,
                x1: 0.0,
                y1: 0.0,
            };
        }
        let dt = 1.0 / sample_rate_hz;
        let rc = 1.0 / (std::f32::consts::TAU * cutoff_hz);
        HighPass {
            alpha: rc / (rc + dt),
            x1: 0.0,
            y1: 0.0,
        }
    }

    fn process(&mut self, x: f32) -> f32 {
        if self.alpha == 0.0 {
            return x;
        }
        let y = self.alpha * (self.y1 + x - self.x1);
        self.x1 = x;
        self.y1 = y;
        y
    }
}

/// One channel's filter state. Feed it the helper's PCM in any frame sizes; it returns exactly as
/// many bytes as it was given, with non-speech windows replaced by zeros.
pub struct CaptureFilter {
    config: FilterConfig,
    is_mic: bool,
    highpass: HighPass,
    rnnoise: Option<Box<DenoiseState<'static>>>,
    /// RNNoise's first output frame is not valid; the first block is passed through instead.
    rnnoise_started: bool,
    vad: Option<SileroVad>,
    hangover: usize,
    /// Input bytes that did not yet form a whole sample.
    pending: Vec<u8>,
    /// Samples that did not yet form a 10 ms frame.
    frame: Vec<i16>,
    /// Denoised samples that did not yet form a 32 ms VAD window.
    window: Vec<i16>,
    /// The previous window, held one window back so a speech onset can release it as audio.
    held: Option<(Vec<i16>, usize)>,
    held_speech: bool,
}

impl CaptureFilter {
    /// Builds a filter for one channel. If the Silero model cannot load, the stage still runs the
    /// high-pass and RNNoise but keeps every window (it fails open, never dropping audio).
    pub fn new(is_mic: bool, config: FilterConfig) -> Self {
        let config = FilterConfig {
            vad_threshold: config.vad_threshold.clamp(0.0, 1.0),
            ..config
        };
        let rnnoise = (config.enabled && is_mic).then(DenoiseState::new);
        let vad = config.enabled.then(|| SileroVad::new().ok()).flatten();
        CaptureFilter {
            config,
            is_mic,
            highpass: HighPass::new(config.highpass_hz, SAMPLE_RATE_HZ as f32),
            rnnoise,
            rnnoise_started: false,
            vad,
            hangover: 0,
            pending: Vec::with_capacity(RNNOISE_FRAME_16K * BYTES_PER_SAMPLE),
            frame: Vec::with_capacity(RNNOISE_FRAME_16K),
            window: Vec::with_capacity(VAD_WINDOW),
            held: None,
            held_speech: false,
        }
    }

    /// True when the model-based parts loaded; false means the stage fails open.
    pub fn vad_active(&self) -> bool {
        self.vad.is_some()
    }

    /// Filters one helper frame. The returned bytes always have the frame's exact length.
    pub fn process(&mut self, pcm: &[u8]) -> Vec<u8> {
        if !self.config.enabled {
            return pcm.to_vec();
        }
        self.pending.extend_from_slice(pcm);
        let whole = self.pending.len() - self.pending.len() % BYTES_PER_SAMPLE;
        let mut out = Vec::with_capacity(whole);
        for at in (0..whole).step_by(BYTES_PER_SAMPLE) {
            let sample = i16::from_le_bytes([self.pending[at], self.pending[at + 1]]);
            self.push_sample(sample, &mut out);
        }
        self.pending.drain(..whole);
        out
    }

    /// Finishes the stream: flushes the last partial frame and VAD window. Returns the remaining
    /// bytes (the same count `process` has not yet emitted). Call once at end of stream.
    pub fn flush(&mut self) -> Vec<u8> {
        if !self.config.enabled {
            let rest = std::mem::take(&mut self.pending);
            return rest;
        }
        let mut out = Vec::new();
        if !self.frame.is_empty() {
            let valid = self.frame.len();
            let mut block = std::mem::take(&mut self.frame);
            block.resize(RNNOISE_FRAME_16K, 0);
            let denoised = self.denoise_block(&block);
            self.window.extend_from_slice(&denoised[..valid]);
        }
        // The tail can push the leftover past one window; only the last partial one is padded.
        self.drain_windows(&mut out);
        if !self.window.is_empty() {
            let valid = self.window.len();
            let mut block = std::mem::take(&mut self.window);
            block.resize(VAD_WINDOW, 0);
            self.push_window(&block, valid, &mut out);
        }
        if let Some((prev, prev_valid)) = self.held.take() {
            write_window(&prev, prev_valid, self.held_speech, &mut out);
        }
        // A partial sample (the helpers never send one) is passed through rather than dropped.
        out.extend_from_slice(&self.pending);
        self.pending.clear();
        out
    }

    fn push_sample(&mut self, sample: i16, out: &mut Vec<u8>) {
        let filtered = if self.is_mic {
            let y = self.highpass.process(sample as f32);
            clamp_i16(y)
        } else {
            sample
        };
        self.frame.push(filtered);
        if self.frame.len() >= RNNOISE_FRAME_16K {
            let mut block = std::mem::take(&mut self.frame);
            block.resize(RNNOISE_FRAME_16K, 0);
            let denoised = self.denoise_block(&block);
            self.window.extend_from_slice(&denoised);
            self.drain_windows(out);
            self.frame.reserve(RNNOISE_FRAME_16K);
        }
    }

    /// Scores every whole VAD window buffered so far.
    fn drain_windows(&mut self, out: &mut Vec<u8>) {
        while self.window.len() >= VAD_WINDOW {
            let rest = self.window.split_off(VAD_WINDOW);
            let block = std::mem::replace(&mut self.window, rest);
            self.push_window(&block, VAD_WINDOW, out);
        }
    }

    /// Runs RNNoise on one 10 ms block. On non-mic channels (or when RNNoise is absent) the block
    /// is returned unchanged. The first output frame is discarded, per RNNoise's API.
    fn denoise_block(&mut self, block: &[i16]) -> Vec<i16> {
        let Some(rnnoise) = self.rnnoise.as_mut() else {
            return block.to_vec();
        };
        if !self.rnnoise_started {
            self.rnnoise_started = true;
            return block.to_vec();
        }
        let mut up = [0.0f32; RNNOISE_FRAME_48K];
        for (i, sample) in block.iter().enumerate() {
            let cur = *sample as f32;
            let next = block.get(i + 1).copied().unwrap_or(*sample) as f32;
            for k in 0..3 {
                up[i * 3 + k] = cur + (next - cur) * (k as f32) / 3.0;
            }
        }
        let mut down = [0.0f32; RNNOISE_FRAME_48K];
        rnnoise.process_frame(&mut down, &up);
        let mut out = Vec::with_capacity(block.len());
        for triple in down.as_chunks::<3>().0 {
            out.push(clamp_i16((triple[0] + triple[1] + triple[2]) / 3.0));
        }
        out
    }

    /// Scores one window with Silero and writes the previous one, or digital silence. The output is
    /// one window (32 ms) behind the input, so a speech onset releases the window before it as
    /// audio instead of clipping the first word's onset to silence.
    fn push_window(&mut self, block: &[i16], valid: usize, out: &mut Vec<u8>) {
        let speech = self.is_speech(block);
        let keep = speech || self.hangover > 0;
        if let Some((prev, prev_valid)) = self.held.take() {
            let keep_prev = keep || self.held_speech;
            write_window(&prev, prev_valid, keep_prev, out);
        }
        if speech {
            self.hangover = SPEECH_HANGOVER_WINDOWS;
        } else {
            self.hangover = self.hangover.saturating_sub(1);
        }
        self.held = Some((block.to_vec(), valid));
        self.held_speech = keep;
    }

    fn is_speech(&mut self, block: &[i16]) -> bool {
        let Some(vad) = self.vad.as_mut() else {
            return true;
        };
        let mut samples = [0.0f32; VAD_WINDOW];
        for (dst, src) in samples.iter_mut().zip(block.iter()) {
            *dst = *src as f32 / I16_MAX;
        }
        // A model error must never drop audio: treat it as speech and keep going.
        vad.forward_chunk(&samples)
            .map(|prob| prob >= self.config.vad_threshold)
            .unwrap_or(true)
    }
}

fn write_window(block: &[i16], valid: usize, keep: bool, out: &mut Vec<u8>) {
    for sample in &block[..valid] {
        let value = if keep { *sample } else { 0 };
        out.extend_from_slice(&value.to_le_bytes());
    }
}

fn clamp_i16(value: f32) -> i16 {
    value.clamp(I16_MIN, I16_MAX) as i16
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(enabled: bool) -> FilterConfig {
        FilterConfig {
            enabled,
            ..FilterConfig::default()
        }
    }

    #[test]
    fn off_passes_every_byte_through() {
        let mut f = CaptureFilter::new(true, config(false));
        let pcm: Vec<u8> = (0..101u16).map(|i| (i * 37 % 256) as u8).collect();
        assert_eq!(f.process(&pcm), pcm);
        assert_eq!(f.flush(), Vec::<u8>::new());
    }

    #[test]
    fn preserves_the_sample_count_across_odd_frames() {
        let mut f = CaptureFilter::new(true, config(true));
        let mut sent = 0usize;
        let mut got = 0usize;
        let mut seed = 1u32;
        for len in [1usize, 3, 17, 159, 320, 999, 2000] {
            let pcm: Vec<u8> = (0..len)
                .map(|_| {
                    seed = seed.wrapping_mul(1103515245).wrapping_add(12345);
                    (seed >> 16) as u8
                })
                .collect();
            sent += len;
            got += f.process(&pcm).len();
        }
        got += f.flush().len();
        assert_eq!(sent, got);
    }

    #[test]
    fn flushes_a_tail_longer_than_one_vad_window() {
        for is_mic in [true, false] {
            let mut f = CaptureFilter::new(is_mic, config(true));
            // 580 samples: 480 wait in the VAD window and 100 in the 10 ms frame.
            let mut got = f.process(&[0u8; 1160]).len();
            got += f.flush().len();
            assert_eq!(got, 1160);
        }
    }

    /// Runs non-silent pseudo-noise through the call channel (Silero only, so a kept window is
    /// byte-identical to its input) in frames that straddle the VAD window.
    fn gate_noise(vad_threshold: f32) -> (Vec<u8>, Vec<u8>) {
        let mut f = CaptureFilter::new(
            false,
            FilterConfig {
                vad_threshold,
                ..config(true)
            },
        );
        assert!(f.vad_active(), "the embedded model must load");
        let mut seed = 1u32;
        let pcm: Vec<u8> = (0..4000)
            .flat_map(|_| {
                seed = seed.wrapping_mul(1103515245).wrapping_add(12345);
                ((seed >> 16) as i16 / 4).to_le_bytes()
            })
            .collect();
        let mut out = Vec::new();
        for frame in pcm.chunks(700) {
            out.extend(f.process(frame));
        }
        out.extend(f.flush());
        (pcm, out)
    }

    #[test]
    fn kept_windows_come_out_unchanged_and_in_order() {
        // Every probability is at least 0, so every window counts as speech.
        let (pcm, out) = gate_noise(0.0);
        assert_eq!(out, pcm);
    }

    #[test]
    fn windows_below_the_threshold_become_digital_silence() {
        // Noise never reaches a probability of 1, so no window counts as speech.
        let (pcm, out) = gate_noise(1.0);
        assert_eq!(out, vec![0u8; pcm.len()]);
    }

    #[test]
    fn digital_silence_stays_silent() {
        let mut f = CaptureFilter::new(true, config(true));
        let mut out = Vec::new();
        for _ in 0..40 {
            out.extend(f.process(&vec![0u8; 3200]));
        }
        out.extend(f.flush());
        assert_eq!(out.len(), 40 * 3200);
        assert!(
            out.iter().all(|b| *b == 0),
            "silence must stay digital silence"
        );
    }

    #[test]
    fn high_pass_removes_a_dc_offset() {
        let mut hp = HighPass::new(80.0, SAMPLE_RATE_HZ as f32);
        let mut last = 0.0;
        for _ in 0..(SAMPLE_RATE_HZ / 2) {
            last = hp.process(10_000.0);
        }
        assert!(last.abs() < 1.0, "dc offset should decay, got {last}");
    }

    #[test]
    fn high_pass_is_off_at_zero_cutoff() {
        let mut hp = HighPass::new(0.0, SAMPLE_RATE_HZ as f32);
        assert_eq!(hp.process(1234.0), 1234.0);
    }

    #[test]
    fn vad_threshold_is_clamped() {
        let f = FilterConfig::from_settings(true, 5.0);
        assert_eq!(f.vad_threshold, 1.0);
        let f = FilterConfig::from_settings(true, -1.0);
        assert_eq!(f.vad_threshold, 0.0);
    }

    #[test]
    fn clamp_never_wraps() {
        assert_eq!(clamp_i16(40_000.0), i16::MAX);
        assert_eq!(clamp_i16(-40_000.0), i16::MIN);
    }
}
