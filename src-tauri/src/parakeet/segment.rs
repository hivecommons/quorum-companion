//! Model-based segmentation for local transcription: Silero VAD (the same embedded model the
//! speech filter uses, spike A) decides which 32 ms windows are speech, and an utterance is cut
//! the way quorum's energy segmenter cuts it (`src/companion/segmenter.ts`), so the text
//! segments the companion sends line up with the audio segments quorum would have cut itself:
//!
//! - an utterance opens at the first speech window and closes once `SILENCE_MS` of non-speech
//!   windows follow it (the trailing silence is kept; it helps the transcriber end the
//!   sentence), or at `MAX_SEGMENT_MS` so a monologue still produces segments;
//! - utterances with less than `MIN_SPEECH_MS` of speech are dropped as noise;
//! - start, end and speech-end are milliseconds from the first sample this channel received,
//!   the clock the text-segment route's `start_ms`/`end_ms` carry.
//!
//! Unlike the speech filter this stage must know where speech is (not only gate it), so a Silero
//! model that will not load is an error, not a fail-open: local transcription is an explicit
//! opt-in and the session start says why it cannot run.

use silero_vad_crs::SileroVad;

use crate::denoise::SAMPLE_RATE_HZ;

/// Silero's window at 16 kHz: 512 samples (32 ms).
const WINDOW: usize = 512;
const WINDOW_MS: u32 = 32;
/// Defaults that match quorum's segmenter (`QUORUM_COMPANION_*`): 500 ms of silence ends an
/// utterance, 300 ms of speech is the least an utterance may have, 20 s is the cap.
pub const DEFAULT_SILENCE_MS: u32 = 500;
pub const DEFAULT_MIN_SPEECH_MS: u32 = 300;
pub const DEFAULT_MAX_SEGMENT_MS: u32 = 20_000;
const BYTES_PER_SAMPLE: usize = 2;
const I16_MAX: f32 = i16::MAX as f32;

/// One finished utterance: its audio and its times on the channel's audio clock.
#[derive(Debug, PartialEq)]
pub struct Utterance {
    /// 16 kHz mono s16le, the utterance including its trailing silence.
    pub samples: Vec<i16>,
    /// Milliseconds from the channel's first sample.
    pub start_ms: u64,
    pub end_ms: u64,
    /// Where the last speech window ended, on the same clock.
    pub speech_end_ms: u64,
}

/// How the segmenter cuts utterances.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SegmenterConfig {
    pub silence_ms: u32,
    pub min_speech_ms: u32,
    pub max_segment_ms: u32,
    /// Silero speech probability at or above which a window counts as speech.
    pub threshold: f32,
}

impl Default for SegmenterConfig {
    fn default() -> Self {
        SegmenterConfig {
            silence_ms: DEFAULT_SILENCE_MS,
            min_speech_ms: DEFAULT_MIN_SPEECH_MS,
            max_segment_ms: DEFAULT_MAX_SEGMENT_MS,
            threshold: crate::denoise::DEFAULT_VAD_THRESHOLD,
        }
    }
}

/// Decides whether one 32 ms window is speech. Production uses Silero; the tests inject a
/// deterministic decision so utterance boundaries are asserted against known input, not against
/// what Silero happens to score a synthetic tone. Not `Send`: Silero keeps raw pointers, so a
/// segmenter is built on the thread that uses it (the capture thread).
type Detect = Box<dyn FnMut(&[f32]) -> bool>;

/// One channel's Silero segmenter. Feed it PCM in any frame sizes; it returns finished
/// utterances oldest first.
pub struct Segmenter {
    config: SegmenterConfig,
    speech: Detect,
    /// Input bytes that did not yet form a whole sample.
    pending: Vec<u8>,
    /// Samples that did not yet form a whole 32 ms window.
    window: Vec<i16>,
    /// Samples received so far, the clock the utterance times are measured on.
    received: usize,
    /// The open utterance's windows, from its first speech window.
    frames: Vec<Vec<i16>>,
    start_sample: usize,
    speech_end_sample: usize,
    speech_ms: u32,
    silent_ms: u32,
}

impl Segmenter {
    /// The config in force (the threshold clamped to 0..=1). (Used by the tests.)
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn config(&self) -> SegmenterConfig {
        self.config
    }

    /// Fails only when the embedded Silero model will not load.
    pub fn new(config: SegmenterConfig) -> Result<Segmenter, String> {
        let threshold = config.threshold.clamp(0.0, 1.0);
        let mut vad = SileroVad::new().map_err(|e| format!("Silero VAD: {e}"))?;
        Ok(Segmenter::with_detector(
            SegmenterConfig {
                threshold,
                ..config
            },
            Box::new(move |samples: &[f32]| {
                // A model error must never lose audio: treat it as speech and keep going.
                vad.forward_chunk(samples)
                    .map(|prob| prob >= threshold)
                    .unwrap_or(true)
            }),
        ))
    }

    /// Assembles a segmenter around an explicit speech decision (the tests; `new` uses it with
    /// Silero).
    fn with_detector(config: SegmenterConfig, speech: Detect) -> Segmenter {
        Segmenter {
            config,
            speech,
            pending: Vec::with_capacity(WINDOW * BYTES_PER_SAMPLE),
            window: Vec::with_capacity(WINDOW),
            received: 0,
            frames: Vec::new(),
            start_sample: 0,
            speech_end_sample: 0,
            speech_ms: 0,
            silent_ms: 0,
        }
    }

    /// Feeds PCM and returns every utterance it completed, oldest first.
    pub fn push(&mut self, pcm: &[u8]) -> Vec<Utterance> {
        self.pending.extend_from_slice(pcm);
        let whole = self.pending.len() - self.pending.len() % BYTES_PER_SAMPLE;
        let mut done = Vec::new();
        for at in (0..whole).step_by(BYTES_PER_SAMPLE) {
            let sample = i16::from_le_bytes([self.pending[at], self.pending[at + 1]]);
            self.window.push(sample);
            if self.window.len() >= WINDOW {
                let block = std::mem::replace(&mut self.window, Vec::with_capacity(WINDOW));
                if let Some(u) = self.push_window(block, WINDOW) {
                    done.push(u);
                }
            }
        }
        self.pending.drain(..whole);
        done
    }

    /// Ends the open utterance, if any (the channel stopped or the meeting ended).
    pub fn flush(&mut self) -> Option<Utterance> {
        if !self.window.is_empty() {
            let valid = self.window.len();
            let mut block = std::mem::take(&mut self.window);
            block.resize(WINDOW, 0);
            if let Some(u) = self.push_window(block, valid) {
                return Some(u);
            }
        }
        self.close()
    }

    /// Scores one window and folds it into the open utterance. `Some` when the utterance ended.
    /// `valid` is how many leading samples of `block` are real audio (the rest is the zero
    /// padding of a flushed partial window): only those are kept and counted on the clock.
    fn push_window(&mut self, mut block: Vec<i16>, valid: usize) -> Option<Utterance> {
        let window_start = self.received;
        self.received += valid;
        let mut samples = [0.0f32; WINDOW];
        for (dst, src) in samples.iter_mut().zip(block.iter()) {
            *dst = *src as f32 / I16_MAX;
        }
        let speech = (self.speech)(&samples);
        if self.frames.is_empty() {
            if !speech {
                return None;
            }
            self.start_sample = window_start;
            self.speech_ms = 0;
            self.silent_ms = 0;
        }
        if speech {
            self.speech_ms += WINDOW_MS;
            self.silent_ms = 0;
            self.speech_end_sample = window_start + valid;
        } else {
            self.silent_ms += WINDOW_MS;
        }
        let length_ms = (self.frames.len() + 1) as u32 * WINDOW_MS;
        block.truncate(valid);
        self.frames.push(block);
        if self.silent_ms >= self.config.silence_ms || length_ms >= self.config.max_segment_ms {
            return self.close();
        }
        None
    }

    fn close(&mut self) -> Option<Utterance> {
        let speech_ms = self.speech_ms;
        let frames = std::mem::take(&mut self.frames);
        self.speech_ms = 0;
        self.silent_ms = 0;
        if speech_ms < self.config.min_speech_ms || frames.is_empty() {
            return None;
        }
        let samples: Vec<i16> = frames.concat();
        let start_ms = samples_to_ms(self.start_sample);
        Some(Utterance {
            end_ms: start_ms + samples_to_ms(samples.len()),
            samples,
            start_ms,
            speech_end_ms: samples_to_ms(self.speech_end_sample),
        })
    }
}

fn samples_to_ms(n: usize) -> u64 {
    (n as u64 * 1000) / SAMPLE_RATE_HZ as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A segmenter whose detector counts a window as speech when its first sample is loud, so
    /// utterance boundaries are asserted against known input, not against what Silero scores a
    /// synthetic tone.
    fn loud_is_speech(config: SegmenterConfig) -> Segmenter {
        Segmenter::with_detector(
            config,
            Box::new(|samples: &[f32]| samples.iter().any(|s| s.abs() > 0.2)),
        )
    }

    /// Samples at a level (fraction of full scale) for `ms`.
    fn level(ms: usize, amplitude: f32) -> Vec<u8> {
        let n = ms * SAMPLE_RATE_HZ / 1000;
        (0..n)
            .map(|i| {
                let wave = ((i as f32) * 0.06).sin() * amplitude;
                (wave * I16_MAX) as i16
            })
            .flat_map(|s| s.to_le_bytes())
            .collect()
    }

    fn speech(ms: usize) -> Vec<u8> {
        level(ms, 0.5)
    }

    fn silence(ms: usize) -> Vec<u8> {
        vec![0u8; ms * SAMPLE_RATE_HZ / 1000 * BYTES_PER_SAMPLE]
    }

    #[test]
    fn an_utterance_ends_after_the_silence_window_and_keeps_its_times() {
        let mut s = loud_is_speech(SegmenterConfig::default());
        assert!(s.push(&speech(400)).is_empty());
        let done = s.push(&silence(600));
        assert_eq!(done.len(), 1);
        let u = &done[0];
        assert_eq!(u.start_ms, 0);
        // 400 ms of speech plus 500 ms of trailing silence (rounded to 32 ms windows).
        assert!((u.end_ms as i64 - 900).abs() <= 32, "{}", u.end_ms);
        assert!(
            (u.speech_end_ms as i64 - 400).abs() <= 32,
            "{}",
            u.speech_end_ms
        );
        assert_eq!(u.samples.len(), u.end_ms as usize * SAMPLE_RATE_HZ / 1000);
    }

    #[test]
    fn short_bursts_are_dropped_as_noise() {
        let mut s = loud_is_speech(SegmenterConfig::default());
        // 200 ms of speech is under the 300 ms floor.
        assert!(s.push(&speech(200)).is_empty());
        assert!(s.push(&silence(600)).is_empty());
        assert!(s.flush().is_none());
    }

    #[test]
    fn a_monologue_is_cut_at_the_cap() {
        let mut s = loud_is_speech(SegmenterConfig {
            max_segment_ms: 2000,
            ..SegmenterConfig::default()
        });
        let mut done = Vec::new();
        for _ in 0..100 {
            done.extend(s.push(&speech(100)));
        }
        // 10 s of speech at a 2 s cap: four closed utterances of just over 2 s, the fifth open.
        assert_eq!(done.len(), 4, "one utterance per 2 s cap");
        for (i, u) in done.iter().enumerate() {
            assert!(
                (u.end_ms as i64 - u.start_ms as i64 - 2000).abs() <= 64,
                "utterance {i}: {}..{}",
                u.start_ms,
                u.end_ms
            );
            assert_eq!(u.start_ms + u.samples.len() as u64 * 1000 / 16000, u.end_ms);
        }
        assert_eq!(done[1].start_ms, done[0].end_ms, "the cap reopens at once");
        assert!(s.flush().is_some(), "the fifth utterance is still open");
    }

    #[test]
    fn flush_returns_the_open_utterance_and_pads_the_last_partial_window() {
        let mut s = loud_is_speech(SegmenterConfig::default());
        assert!(s.push(&speech(400)).is_empty());
        assert!(s.push(&silence(100)).is_empty());
        // 100 samples (about 6 ms) do not form a window; flush pads and scores them.
        s.push(&[0u8; 200]);
        let u = s.flush().expect("the open utterance is flushed");
        // 6400 + 1600 + 100 real samples; the padding of the last window is not counted.
        assert_eq!(u.samples.len(), 8100);
        assert_eq!(u.end_ms, 506);
        assert!(s.flush().is_none());
    }

    #[test]
    fn a_flushed_utterance_ends_at_the_last_real_sample() {
        let mut s = loud_is_speech(SegmenterConfig::default());
        // 400 ms is 12 whole windows and 256 samples left for flush to pad and score as speech.
        assert!(s.push(&speech(400)).is_empty());
        let u = s.flush().expect("the open utterance is flushed");
        assert_eq!(u.samples.len(), 6400);
        assert_eq!(u.start_ms, 0);
        assert_eq!(u.end_ms, 400);
        assert_eq!(u.speech_end_ms, 400);
        assert_eq!(s.received, 6400);
    }

    #[test]
    fn odd_frame_sizes_never_lose_samples() {
        let mut s = loud_is_speech(SegmenterConfig::default());
        let audio = speech(1000);
        let mut sent = 0usize;
        for len in [1usize, 7, 513, 4000, 99] {
            let frame: Vec<u8> = audio.iter().take(len).copied().collect();
            sent += frame.len();
            s.push(&frame);
        }
        // Whole windows were consumed; what is left is under one window plus one byte.
        assert!(s.received * BYTES_PER_SAMPLE + WINDOW * BYTES_PER_SAMPLE + 1 >= sent);
    }

    #[test]
    fn the_threshold_is_clamped() {
        let s = Segmenter::new(SegmenterConfig {
            threshold: 5.0,
            ..SegmenterConfig::default()
        })
        .unwrap();
        assert_eq!(s.config().threshold, 1.0);
        let s = Segmenter::new(SegmenterConfig {
            threshold: -1.0,
            ..SegmenterConfig::default()
        })
        .unwrap();
        assert_eq!(s.config().threshold, 0.0);
    }

    #[test]
    fn silero_loads_and_scores_a_loud_tone_above_digital_silence() {
        // The production detector: the embedded model loads, and it separates a loud tone from
        // digital silence.
        let s = Segmenter::new(SegmenterConfig::default()).unwrap();
        let _ = s.config();
        let loud: Vec<f32> = (0..WINDOW)
            .map(|i| ((i as f32) * 0.06).sin() * 0.5)
            .collect();
        let quiet = [0.0f32; WINDOW];
        let mut vad = silero_vad_crs::SileroVad::new().unwrap();
        let loud_score = vad.forward_chunk(&loud).unwrap();
        let silence_score = silero_vad_crs::SileroVad::new()
            .unwrap()
            .forward_chunk(&quiet)
            .unwrap();
        assert!(
            loud_score > silence_score,
            "a loud tone must score above digital silence ({loud_score} vs {silence_score})"
        );
    }
}
