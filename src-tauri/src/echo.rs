//! Cross-channel duplicate suppression: on laptop speakers the microphone also hears the call, so
//! the call would be transcribed twice (#201, decided on #159 as its option B).
//!
//! The companion compares each 100 ms `mic` window with the `call` audio that came before it,
//! at every speaker-to-microphone delay up to `MAX_DELAY_MS`, and sends a window that only
//! repeats the call as digital silence. That is the speech filter's own mechanism (denoise.rs):
//! the frame protocol, the sample count and the upload contract do not change, quorum's
//! segmenter treats the silence as silence, and with local transcription on the parakeet
//! segmenter cuts no utterance from it, so a duplicated `mic` utterance never reaches
//! `POST .../segments` either.
//!
//! The match is a similarity test, not time overlap: a window is silenced only when its
//! normalized correlation with the call at some delay reaches `MATCH_THRESHOLD`. The person
//! talking over someone in the call adds their own voice to the echo, which lowers the
//! correlation, so that window is kept. `call` audio passes through untouched; `mic` audio is
//! held until the call audio covering it has arrived (at most `HOLD_WINDOWS`, then it is judged
//! on what there is), so the stage fails open and never drops audio.
//!
//! Both channels are 16 kHz mono s16le and start together, so a sample's position in its
//! channel's stream is its time. The search runs at 4 kHz (averages of four samples), where
//! speech keeps its correlation and the search costs a few million multiply-adds a second.

use crate::audio::Channel;

/// Search rate divisor: 16 kHz down to 4 kHz.
const DECIMATE: usize = 4;
/// The judged unit: 1600 samples, 100 ms at 16 kHz.
pub const WINDOW: usize = 1_600;
const WINDOW_D: usize = WINDOW / DECIMATE;
const SAMPLES_PER_MS: usize = 16;
/// The longest speaker-to-microphone delay searched (output buffering included).
pub const MAX_DELAY_MS: usize = 500;
/// How far the microphone may run ahead of the call (the channels do not start at the same
/// instant on every platform).
pub const MAX_LEAD_MS: usize = 50;
const MAX_LAG_D: usize = MAX_DELAY_MS * SAMPLES_PER_MS / DECIMATE;
const MAX_LEAD_D: usize = MAX_LEAD_MS * SAMPLES_PER_MS / DECIMATE;
/// Normalized correlation at or above which a `mic` window is taken as a copy of the call. To be
/// judged on the consented fixture's laptop-speakers case (#148, #194).
pub const MATCH_THRESHOLD: f32 = 0.6;
/// A `mic` window quieter than this (RMS, int16 scale) is left alone: it has nothing to
/// transcribe, and quiet windows correlate by chance.
const MIN_RMS: f32 = 100.0;
/// `mic` windows held waiting for the call audio that covers them: one second.
pub const HOLD_WINDOWS: usize = 10;
/// The call history kept, so a capture with no `mic` frames does not grow it without bound.
const HISTORY_D: usize = MAX_LAG_D + MAX_LEAD_D + WINDOW_D * (HOLD_WINDOWS + 2);
const BYTES_PER_SAMPLE: usize = 2;

/// One session's suppressor. Feed it every helper frame; it returns the frames to pass on.
pub struct EchoSuppressor {
    enabled: bool,
    /// Call bytes that did not yet form a whole sample.
    call_pending: Vec<u8>,
    /// The running sum and count of call samples not yet forming one 4 kHz sample.
    call_acc: (f32, usize),
    /// 4 kHz call history; `call_base` is the 4 kHz position of its first sample.
    call: Vec<f32>,
    call_base: usize,
    /// Mic bytes that did not yet form a whole sample.
    mic_pending: Vec<u8>,
    /// Mic samples that did not yet form a window, and the position of its first sample.
    mic_window: Vec<i16>,
    mic_next: usize,
    /// Whole mic windows waiting for the call audio that covers them, with their positions.
    held: Vec<(usize, Vec<i16>)>,
}

impl EchoSuppressor {
    /// With `enabled` false every frame passes through untouched, as with the speech filter off.
    pub fn new(enabled: bool) -> Self {
        EchoSuppressor {
            enabled,
            call_pending: Vec::new(),
            call_acc: (0.0, 0),
            call: Vec::new(),
            call_base: 0,
            mic_pending: Vec::new(),
            mic_window: Vec::with_capacity(WINDOW),
            mic_next: 0,
            held: Vec::new(),
        }
    }

    /// Takes one helper frame; returns the frames to pass on, in order. `call` comes back at once
    /// and unchanged; `mic` comes back once judged, with copies of the call as zeros.
    pub fn push(&mut self, channel: Channel, pcm: &[u8]) -> Vec<(Channel, Vec<u8>)> {
        if !self.enabled {
            return vec![(channel, pcm.to_vec())];
        }
        match channel {
            Channel::Call => {
                self.record_call(pcm);
                let mut out = vec![(Channel::Call, pcm.to_vec())];
                out.extend(self.release(false));
                out
            }
            Channel::Mic => {
                for sample in samples(&mut self.mic_pending, pcm) {
                    self.mic_window.push(sample);
                    if self.mic_window.len() == WINDOW {
                        self.held
                            .push((self.mic_next, std::mem::take(&mut self.mic_window)));
                        self.mic_next += WINDOW;
                    }
                }
                self.release(false)
            }
        }
    }

    /// Finishes the stream: judges every held window on the call audio there is, and returns the
    /// rest of the mic (the partial window unchanged). Call once at end of stream.
    pub fn flush(&mut self) -> Vec<(Channel, Vec<u8>)> {
        if !self.enabled {
            return Vec::new();
        }
        let mut out = self.release(true);
        let mut rest: Vec<u8> = std::mem::take(&mut self.mic_window)
            .iter()
            .flat_map(|s| s.to_le_bytes())
            .collect();
        rest.append(&mut self.mic_pending);
        if !rest.is_empty() {
            out.push((Channel::Mic, rest));
        }
        out
    }

    fn record_call(&mut self, pcm: &[u8]) {
        for sample in samples(&mut self.call_pending, pcm) {
            self.call_acc.0 += f32::from(sample);
            self.call_acc.1 += 1;
            if self.call_acc.1 == DECIMATE {
                self.call.push(self.call_acc.0 / DECIMATE as f32);
                self.call_acc = (0.0, 0);
            }
        }
    }

    /// The 4 kHz position one past the last call sample recorded.
    fn call_end(&self) -> usize {
        self.call_base + self.call.len()
    }

    /// Judges and returns the held mic windows the call has caught up with (all of them with
    /// `all`), then drops call history no held or future window can match.
    fn release(&mut self, all: bool) -> Vec<(Channel, Vec<u8>)> {
        let mut bytes = Vec::new();
        let mut done = 0;
        for (start, window) in &self.held {
            let covered = self.call_end() >= (start + WINDOW) / DECIMATE + MAX_LEAD_D;
            if !(all || covered || self.held.len() - done > HOLD_WINDOWS) {
                break;
            }
            let echo = self.is_echo(*start, window);
            for &s in window {
                let s = if echo { 0 } else { s };
                bytes.extend_from_slice(&s.to_le_bytes());
            }
            done += 1;
        }
        self.held.drain(..done);
        let oldest = self.held.first().map_or(self.mic_next, |(start, _)| *start);
        let needed = (oldest / DECIMATE).saturating_sub(MAX_LAG_D);
        let stale = needed
            .saturating_sub(self.call_base)
            .max(self.call.len().saturating_sub(HISTORY_D));
        // `needed` can run past the history when the mic is far ahead of the call, so the
        // history is never drained past what there is.
        let stale = stale.min(self.call.len());
        self.call.drain(..stale);
        self.call_base += stale;
        if bytes.is_empty() {
            Vec::new()
        } else {
            vec![(Channel::Mic, bytes)]
        }
    }

    /// Whether the mic window starting at `start` is a copy of the call at some delay.
    fn is_echo(&self, start: usize, window: &[i16]) -> bool {
        let raw_energy: f32 = window.iter().map(|&s| f32::from(s).powi(2)).sum();
        if (raw_energy / window.len() as f32).sqrt() < MIN_RMS {
            return false;
        }
        let mic = decimate(window);
        let mic_energy: f32 = mic.iter().map(|m| m * m).sum();
        let at = start / DECIMATE;
        for lag in -(MAX_LEAD_D as isize)..=(MAX_LAG_D as isize) {
            let Ok(from) = usize::try_from(at as isize - lag) else {
                continue;
            };
            if from < self.call_base || from + WINDOW_D > self.call_end() {
                continue;
            }
            let call = &self.call[from - self.call_base..from - self.call_base + WINDOW_D];
            if similarity(&mic, mic_energy, call) >= MATCH_THRESHOLD {
                return true;
            }
        }
        false
    }
}

/// Normalized correlation of a mic window with a call window, by magnitude: an echo can come
/// back with its polarity inverted by the speaker and microphone chain.
fn similarity(mic: &[f32], mic_energy: f32, call: &[f32]) -> f32 {
    let (mut dot, mut call_energy) = (0.0f32, 0.0f32);
    for (m, c) in mic.iter().zip(call) {
        dot += m * c;
        call_energy += c * c;
    }
    let norm = (mic_energy * call_energy).sqrt();
    if norm <= f32::EPSILON {
        return 0.0;
    }
    (dot / norm).abs()
}

fn decimate(window: &[i16]) -> Vec<f32> {
    window
        .chunks(DECIMATE)
        .map(|c| c.iter().map(|&s| f32::from(s)).sum::<f32>() / DECIMATE as f32)
        .collect()
}

/// Parses whole little-endian samples from `pending` plus `pcm`, leaving a lone byte in `pending`.
fn samples(pending: &mut Vec<u8>, pcm: &[u8]) -> Vec<i16> {
    pending.extend_from_slice(pcm);
    let whole = pending.len() - pending.len() % BYTES_PER_SAMPLE;
    let out = pending[..whole]
        .as_chunks::<BYTES_PER_SAMPLE>()
        .0
        .iter()
        .map(|b| i16::from_le_bytes(*b))
        .collect();
    pending.drain(..whole);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A deterministic noise source standing in for speech: no two seeds correlate.
    fn noise(seed: u32, n: usize, amplitude: f32) -> Vec<i16> {
        let mut state = seed.wrapping_mul(2_654_435_761).wrapping_add(1);
        (0..n)
            .map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let unit = (state >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0;
                (unit * amplitude) as i16
            })
            .collect()
    }

    fn bytes(samples: &[i16]) -> Vec<u8> {
        samples.iter().flat_map(|s| s.to_le_bytes()).collect()
    }

    fn to_samples(bytes: &[u8]) -> Vec<i16> {
        bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes(*b))
            .collect()
    }

    /// The far end delayed by `delay` samples at `gain`, as laptop speakers feed it back.
    fn echo_of(call: &[i16], delay: usize, gain: f32) -> Vec<i16> {
        let mut out = vec![0i16; delay.min(call.len())];
        for &s in &call[..call.len() - out.len()] {
            out.push((f32::from(s) * gain) as i16);
        }
        out
    }

    fn mix(a: &[i16], b: &[i16]) -> Vec<i16> {
        a.iter().zip(b).map(|(x, y)| x.saturating_add(*y)).collect()
    }

    /// Runs both channels through in 20 ms frames, interleaved as the helpers send them, and
    /// returns what comes out of each.
    fn run(enabled: bool, call: &[i16], mic: &[i16]) -> (Vec<u8>, Vec<u8>) {
        let mut suppressor = EchoSuppressor::new(enabled);
        let (mut call_out, mut mic_out) = (Vec::new(), Vec::new());
        let mut collect = |frames: Vec<(Channel, Vec<u8>)>| {
            for (channel, pcm) in frames {
                match channel {
                    Channel::Call => call_out.extend(pcm),
                    Channel::Mic => mic_out.extend(pcm),
                }
            }
        };
        let frame = 320;
        for at in (0..call.len().max(mic.len())).step_by(frame) {
            if at < call.len() {
                let end = (at + frame).min(call.len());
                collect(suppressor.push(Channel::Call, &bytes(&call[at..end])));
            }
            if at < mic.len() {
                let end = (at + frame).min(mic.len());
                collect(suppressor.push(Channel::Mic, &bytes(&mic[at..end])));
            }
        }
        collect(suppressor.flush());
        (call_out, mic_out)
    }

    /// The share of mic windows, after the first `skip`, that came out as digital silence.
    fn silenced(mic_out: &[u8], skip: usize) -> f32 {
        let windows: Vec<_> = to_samples(mic_out)
            .chunks(WINDOW)
            .skip(skip)
            .map(|w| w.iter().all(|&s| s == 0))
            .collect();
        windows.iter().filter(|&&z| z).count() as f32 / windows.len() as f32
    }

    const SECONDS: usize = 4;
    const N: usize = 16_000 * SECONDS;
    /// SPIKE-A's laptop-speakers case: the call fed back 250 ms late at half gain.
    const DELAY: usize = 250 * 16;

    #[test]
    fn a_mic_that_only_repeats_the_call_is_sent_as_digital_silence() {
        let call = noise(1, N, 8_000.0);
        let mic = echo_of(&call, DELAY, 0.5);
        let (call_out, mic_out) = run(true, &call, &mic);
        assert_eq!(call_out, bytes(&call), "the call passes through untouched");
        assert_eq!(mic_out.len(), mic.len() * 2, "no mic audio is dropped");
        // The first windows are the echo's lead-in silence; every window after it is a copy.
        assert_eq!(silenced(&mic_out, DELAY / WINDOW + 1), 1.0);
    }

    #[test]
    fn the_persons_own_speech_is_kept() {
        let call = noise(1, N, 8_000.0);
        let mic = noise(2, N, 8_000.0);
        let (_, mic_out) = run(true, &call, &mic);
        assert_eq!(mic_out, bytes(&mic));
    }

    #[test]
    fn talking_over_the_call_is_kept_not_dropped_for_overlapping() {
        // Overlap in time alone would drop this: the person speaks while the echo plays.
        let call = noise(1, N, 8_000.0);
        let own = noise(2, N, 8_000.0);
        let mic = mix(&own, &echo_of(&call, DELAY, 0.5));
        let (_, mic_out) = run(true, &call, &mic);
        assert_eq!(mic_out, bytes(&mic));
    }

    #[test]
    fn an_inverted_echo_is_still_a_copy() {
        let call = noise(3, N, 8_000.0);
        let mic = echo_of(&call, DELAY, -0.5);
        let (_, mic_out) = run(true, &call, &mic);
        assert_eq!(silenced(&mic_out, DELAY / WINDOW + 1), 1.0);
    }

    #[test]
    fn a_mic_without_call_audio_is_released_unchanged_and_bounded() {
        let mic = noise(4, N, 8_000.0);
        let mut suppressor = EchoSuppressor::new(true);
        let mut out = Vec::new();
        for chunk in mic.chunks(320) {
            for (channel, pcm) in suppressor.push(Channel::Mic, &bytes(chunk)) {
                assert_eq!(channel, Channel::Mic);
                out.extend(pcm);
            }
            assert!(suppressor.held.len() <= HOLD_WINDOWS);
        }
        for (_, pcm) in suppressor.flush() {
            out.extend(pcm);
        }
        assert_eq!(out, bytes(&mic));
    }

    #[test]
    fn call_history_stays_bounded_without_a_mic() {
        let mut suppressor = EchoSuppressor::new(true);
        for chunk in noise(5, N * 4, 8_000.0).chunks(320) {
            suppressor.push(Channel::Call, &bytes(chunk));
        }
        assert!(suppressor.call.len() <= HISTORY_D);
    }

    #[test]
    fn odd_frames_keep_every_byte() {
        let call = bytes(&noise(6, 4_000, 8_000.0));
        let mic = bytes(&noise(7, 4_000, 8_000.0));
        let mut suppressor = EchoSuppressor::new(true);
        let (mut call_out, mut mic_out) = (Vec::new(), Vec::new());
        let mut frames: Vec<(Channel, Vec<u8>)> = Vec::new();
        for (c, m) in call.chunks(333).zip(mic.chunks(333)) {
            frames.extend(suppressor.push(Channel::Call, c));
            frames.extend(suppressor.push(Channel::Mic, m));
        }
        frames.extend(suppressor.flush());
        for (channel, pcm) in frames {
            match channel {
                Channel::Call => call_out.extend(pcm),
                Channel::Mic => mic_out.extend(pcm),
            }
        }
        assert_eq!(call_out, call);
        assert_eq!(mic_out, mic);
    }

    #[test]
    fn off_passes_every_frame_through_at_once() {
        let call = noise(1, N, 8_000.0);
        let mic = echo_of(&call, DELAY, 0.5);
        let mut suppressor = EchoSuppressor::new(false);
        assert_eq!(
            suppressor.push(Channel::Mic, &bytes(&mic[..320])),
            vec![(Channel::Mic, bytes(&mic[..320]))]
        );
        assert!(suppressor.flush().is_empty());
        let (_, mic_out) = run(false, &call, &mic);
        assert_eq!(mic_out, bytes(&mic));
    }

    #[test]
    fn similarity_is_scale_free_and_zero_for_silence() {
        let a: Vec<f32> = (0..WINDOW_D).map(|i| (i as f32 * 0.3).sin()).collect();
        let energy: f32 = a.iter().map(|x| x * x).sum();
        let scaled: Vec<f32> = a.iter().map(|x| x * 0.25).collect();
        assert!((similarity(&a, energy, &scaled) - 1.0).abs() < 1e-4);
        assert_eq!(similarity(&a, energy, &[0.0; WINDOW_D]), 0.0);
    }

    /// Reads raw s16le mono 16 kHz PCM, the format the capture helpers emit.
    fn read_raw(path: &std::path::Path) -> Vec<i16> {
        let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        bytes
            .as_chunks::<BYTES_PER_SAMPLE>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes(*b))
            .collect()
    }

    /// The #201 echo scorecard harness: the two-channel synthetic fixture
    /// (`scripts/synthetic-fixture/make-echo-fixture.py`) through this suppressor unchanged —
    /// the same interleaved-frame `run()` the tests above use. Writes each case's mic back with
    /// the windows it judged as echo zeroed (`mic-suppressed.raw`), which `score-echo.py` judges
    /// against the fixture's ground truth: the duplicated call speech left in and the person's
    /// own speech wrongly removed. Never run by CI; the recorded numbers live in
    /// `scripts/synthetic-fixture/results/echo/`.
    #[test]
    #[ignore = "the echo scorecard harness (#201); run by scripts/synthetic-fixture/score-echo.sh"]
    fn echo_scorecard_suppresses_the_two_channel_fixture() {
        let Some(dir) = std::env::var_os("QUORUM_ECHO_FIXTURE") else {
            panic!("QUORUM_ECHO_FIXTURE: the echo fixture directory make-echo-fixture.py wrote");
        };
        let mut cases: Vec<std::path::PathBuf> = std::fs::read_dir(&dir)
            .unwrap_or_else(|e| panic!("{}: {e}", dir.to_string_lossy()))
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .filter(|path| {
                path.is_dir()
                    && path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| name.starts_with("case-"))
            })
            .collect();
        cases.sort();
        assert!(!cases.is_empty(), "no case-* directories in {dir:?}");
        for case in &cases {
            let call = read_raw(&case.join("call.raw"));
            let mic = read_raw(&case.join("mic.raw"));
            let (_, mic_out) = run(true, &call, &mic);
            assert_eq!(
                mic_out.len(),
                mic.len() * BYTES_PER_SAMPLE,
                "no mic audio is dropped"
            );
            std::fs::write(case.join("mic-suppressed.raw"), &mic_out)
                .unwrap_or_else(|e| panic!("{}: {e}", case.display()));
        }
    }
}
