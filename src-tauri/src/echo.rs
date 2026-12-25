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
//! Both channels are 16 kHz mono s16le, and a sample's position in its channel's stream is its
//! time. That needs the channels to start together and run without gaps, which the call does not
//! always do: on Linux it carries nothing until the meeting app opens an output stream, and
//! nothing again while the helper follows the app to a new one (#429). So when call audio
//! resumes further behind the mic than the search reaches, and stays there, its position here is
//! moved to just behind the mic's (`realign_call`, `REALIGN_BEHIND_D`). The mic can have a gap
//! too: the Linux helper restarts its recorder when that exits, and the call then stays ahead for
//! good (#438), so the mic's position is moved forward the same way (`realign_mic`). Only the
//! positions used for matching move, never the audio passed on.
//!
//! The search runs at 4 kHz (averages of four samples), where speech keeps its correlation and
//! the search costs a few million multiply-adds a second.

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
/// How far the call may be ahead of the mic before the mic is realigned: 200 ms. The search reaches
/// only `MAX_LEAD_MS` plus the speaker delay that way, so this is much shorter than the call's
/// limit, but it stays clear of the jitter between the two channels' frames.
const MAX_CALL_AHEAD_D: usize = 200 * SAMPLES_PER_MS / DECIMATE;
/// Audio that must arrive on a lagging channel with the lag holding before that channel is
/// realigned: 200 ms. Late audio delivered in a burst catches up instead, and its position was
/// right all along.
const STEADY_D: usize = 200 * SAMPLES_PER_MS / DECIMATE;
/// How far behind the mic the call is after either channel is realigned: 100 ms. The two channels'
/// frames arrive with some jitter, and this keeps the echo inside the search range, whose lead
/// side is short. It adds to every later echo's lag, so delays up to about 400 ms are matched
/// after a move.
const REALIGN_BEHIND_D: usize = 100 * SAMPLES_PER_MS / DECIMATE;
const BYTES_PER_SAMPLE: usize = 2;

/// One channel's audio that resumed too far behind the other's to match, in 4 kHz samples.
struct Lagging {
    /// Where in the lagging channel the audio resumed.
    resumed: usize,
    /// The position in it the lag is being timed from, and the lag there.
    since: usize,
    behind: usize,
}

impl Lagging {
    /// Whether the lag held for `STEADY_D` of the channel's audio, which now ends at `end`,
    /// `behind` the other channel.
    fn is_steady(&mut self, end: usize, behind: usize) -> bool {
        if end - self.since < STEADY_D {
            return false;
        }
        if behind + STEADY_D / 2 < self.behind {
            // Catching up: time the lag again from here. A burst closes the lag by about as much
            // as it delivers; half of that tells it from the jitter of a steady lag.
            self.since = end;
            self.behind = behind;
            return false;
        }
        true
    }
}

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
    /// Set while the call is further behind the mic than the search reaches.
    call_lagging: Option<Lagging>,
    /// Set while the mic is further behind the call than `MAX_CALL_AHEAD_D`.
    mic_lagging: Option<Lagging>,
    /// Mic bytes that did not yet form a whole sample.
    mic_pending: Vec<u8>,
    /// Mic samples that did not yet form a window, and the position of its first sample (moved
    /// forward when the mic is realigned, so not a count of the samples received).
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
            call_lagging: None,
            mic_lagging: None,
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
                let resumed = self.call_end();
                self.record_call(pcm);
                let mut out = vec![(Channel::Call, pcm.to_vec())];
                out.extend(self.realign_call(resumed));
                out.extend(self.release(false));
                out
            }
            Channel::Mic => {
                let resumed = self.mic_end();
                for sample in samples(&mut self.mic_pending, pcm) {
                    self.mic_window.push(sample);
                    if self.mic_window.len() == WINDOW {
                        self.held
                            .push((self.mic_next, std::mem::take(&mut self.mic_window)));
                        self.mic_next += WINDOW;
                    }
                }
                self.realign_mic(resumed);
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

    /// The 4 kHz position one past the last mic sample recorded.
    fn mic_end(&self) -> usize {
        (self.mic_next + self.mic_window.len()) / DECIMATE
    }

    /// Moves the call to just behind the mic when its newest audio, a frame starting at `from`, is
    /// further behind than the search reaches and the lag holds. Returns the held mic windows from
    /// before the call resumed, judged on the call audio there was before the move.
    fn realign_call(&mut self, from: usize) -> Vec<(Channel, Vec<u8>)> {
        let call_end = self.call_end();
        let behind = self.mic_end().saturating_sub(call_end);
        if behind <= MAX_LAG_D {
            self.call_lagging = None;
            return Vec::new();
        }
        let lagging = self.call_lagging.get_or_insert(Lagging {
            resumed: from,
            since: call_end,
            behind,
        });
        if !lagging.is_steady(call_end, behind) {
            return Vec::new();
        }
        let resumed = lagging.resumed.max(self.call_base);
        let moved_to = resumed + behind - REALIGN_BEHIND_D;
        let before = self
            .held
            .iter()
            .take_while(|(start, _)| start / DECIMATE < moved_to)
            .count();
        let out = self.judge(before);
        self.call.drain(..resumed - self.call_base);
        self.call_base = moved_to;
        self.call_lagging = None;
        out
    }

    /// Moves the mic to just ahead of the call when its newest audio, a frame starting at `from`,
    /// is further behind than `MAX_CALL_AHEAD_D` and the lag holds. The windows held since the mic
    /// resumed (`awaits_realign`) move with it.
    fn realign_mic(&mut self, from: usize) {
        let mic_end = self.mic_end();
        let behind = self.call_end().saturating_sub(mic_end);
        if behind <= MAX_CALL_AHEAD_D {
            self.mic_lagging = None;
            return;
        }
        let lagging = self.mic_lagging.get_or_insert(Lagging {
            resumed: from,
            since: mic_end,
            behind,
        });
        if !lagging.is_steady(mic_end, behind) {
            return;
        }
        let forward = (behind + REALIGN_BEHIND_D) * DECIMATE;
        for (start, _) in &mut self.held {
            if *start / DECIMATE >= lagging.resumed {
                *start += forward;
            }
        }
        self.mic_next += forward;
        self.mic_lagging = None;
    }

    /// Whether the mic window starting at `start` arrived since the mic fell behind, so that its
    /// position may still move. Not once the call has run on without the mic for as long as a
    /// window is held: the mic stopped again, and what it sent does not wait for it.
    fn awaits_realign(&self, start: usize) -> bool {
        self.mic_lagging.as_ref().is_some_and(|lagging| {
            let behind = self.call_end().saturating_sub(self.mic_end());
            start / DECIMATE >= lagging.resumed
                && behind <= lagging.behind + HOLD_WINDOWS * WINDOW_D
        })
    }

    /// Judges the first `count` held mic windows and returns them as one frame, copies of the
    /// call as zeros.
    fn judge(&mut self, count: usize) -> Vec<(Channel, Vec<u8>)> {
        let mut bytes = Vec::with_capacity(count * WINDOW * BYTES_PER_SAMPLE);
        for (start, window) in &self.held[..count] {
            let echo = self.is_echo(*start, window);
            for &s in window {
                let s = if echo { 0 } else { s };
                bytes.extend_from_slice(&s.to_le_bytes());
            }
        }
        self.held.drain(..count);
        if bytes.is_empty() {
            Vec::new()
        } else {
            vec![(Channel::Mic, bytes)]
        }
    }

    /// Judges and returns the held mic windows the call has caught up with (all of them with
    /// `all`), then drops call history no held or future window can match.
    fn release(&mut self, all: bool) -> Vec<(Channel, Vec<u8>)> {
        let call_end = self.call_end();
        let held = self.held.len();
        let ready = self
            .held
            .iter()
            .enumerate()
            .take_while(|(done, (start, _))| {
                let covered = call_end >= (start + WINDOW) / DECIMATE + MAX_LEAD_D
                    && !self.awaits_realign(*start);
                all || covered || held - done > HOLD_WINDOWS
            })
            .count();
        let out = self.judge(ready);
        let oldest = self.held.first().map_or(self.mic_next, |(start, _)| *start);
        let mut needed = (oldest / DECIMATE).saturating_sub(MAX_LAG_D);
        if let Some(lagging) = &self.call_lagging {
            // The resumed audio looks stale only until it is realigned.
            needed = needed.min(lagging.resumed);
        }
        let stale = needed
            .saturating_sub(self.call_base)
            .max(self.call.len().saturating_sub(HISTORY_D));
        // `needed` can run past the history when the mic is far ahead of the call, so the
        // history is never drained past what there is.
        let stale = stale.min(self.call.len());
        self.call.drain(..stale);
        self.call_base += stale;
        out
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

    /// What `run_with_gap` saw.
    struct GapRun {
        call_sent: Vec<u8>,
        call_out: Vec<u8>,
        mic_out: Vec<u8>,
        /// Mic windows still held at the end, before the flush.
        held: usize,
    }

    /// Plays a call whose helper sends nothing during `silent` (sample positions on the mic's
    /// clock), as on Linux while the meeting app has no output stream. With `late`, the call
    /// frames from the silent span are not lost: they all arrive at once when it ends.
    fn run_with_gap(
        call: &[i16],
        mic: &[i16],
        silent: std::ops::Range<usize>,
        late: bool,
    ) -> GapRun {
        let mut suppressor = EchoSuppressor::new(true);
        let (mut call_sent, mut queued, mut out) = (Vec::new(), Vec::new(), Vec::new());
        for (i, (c, m)) in call.chunks(320).zip(mic.chunks(320)).enumerate() {
            out.extend(suppressor.push(Channel::Mic, &bytes(m)));
            let is_silent = silent.contains(&(i * 320));
            if late || !is_silent {
                queued.push(bytes(c));
            }
            if !is_silent {
                for frame in queued.drain(..) {
                    out.extend(suppressor.push(Channel::Call, &frame));
                    call_sent.extend(frame);
                }
            }
        }
        let held = suppressor.held.len();
        out.extend(suppressor.flush());
        let (mut call_out, mut mic_out) = (Vec::new(), Vec::new());
        for (channel, pcm) in out {
            match channel {
                Channel::Call => call_out.extend(pcm),
                Channel::Mic => mic_out.extend(pcm),
            }
        }
        GapRun {
            call_sent,
            call_out,
            mic_out,
            held,
        }
    }

    #[test]
    fn a_call_that_starts_seconds_after_the_mic_is_still_matched() {
        let start = 16_000 * 5;
        let mut call = noise(1, start + N, 8_000.0);
        call[..start].fill(0);
        let mut mic = echo_of(&call, DELAY, 0.5);
        // The person speaks before the call starts.
        let own = noise(2, start, 8_000.0);
        mic[..start].copy_from_slice(&own);
        let run = run_with_gap(&call, &mic, 0..start, false);
        assert_eq!(
            run.call_out, run.call_sent,
            "the call passes through untouched"
        );
        assert_eq!(run.mic_out.len(), mic.len() * 2, "no mic audio is dropped");
        assert_eq!(run.mic_out[..start * 2], bytes(&own), "own speech is kept");
        assert_eq!(silenced(&run.mic_out, (start + DELAY) / WINDOW + 1), 1.0);
        assert!(
            run.held < HOLD_WINDOWS / 2,
            "{} mic windows still wait for the call",
            run.held
        );
    }

    #[test]
    fn a_call_that_resumes_after_a_gap_is_still_matched() {
        let gap = N..N + 16_000 * 3;
        let mut call = noise(1, gap.end + N, 8_000.0);
        call[gap.clone()].fill(0);
        let mic = echo_of(&call, DELAY, 0.5);
        let run = run_with_gap(&call, &mic, gap.clone(), false);
        assert_eq!(run.call_out, run.call_sent);
        assert_eq!(run.mic_out.len(), mic.len() * 2);
        assert_eq!(
            silenced(&run.mic_out[..gap.start * 2], DELAY / WINDOW + 1),
            1.0
        );
        assert_eq!(silenced(&run.mic_out, (gap.end + DELAY) / WINDOW + 1), 1.0);
    }

    #[test]
    fn late_call_audio_that_catches_up_is_not_realigned() {
        // Nothing is missing from the call, so its positions were right and must not move.
        let stall = N..N + 16_000 * 2;
        let call = noise(1, stall.end + N, 8_000.0);
        let mic = echo_of(&call, DELAY, 0.5);
        let run = run_with_gap(&call, &mic, stall.clone(), true);
        assert_eq!(run.call_out, bytes(&call));
        assert_eq!(silenced(&run.mic_out, stall.end / WINDOW + 1), 1.0);
    }

    #[test]
    fn own_speech_is_kept_when_the_call_starts_late() {
        let start = 16_000 * 5;
        let call = noise(1, start + N, 8_000.0);
        let mic = noise(2, start + N, 8_000.0);
        let run = run_with_gap(&call, &mic, 0..start, false);
        assert_eq!(run.mic_out, bytes(&mic));
    }

    /// Plays a mic whose helper sends nothing during `silent`, as on Linux while the microphone
    /// recorder restarts. With `late`, the frames from the silent span all arrive when it ends.
    /// Returns the mic audio sent and what came out for it; the call must come out untouched.
    fn run_with_mic_gap(
        call: &[i16],
        mic: &[i16],
        silent: std::ops::Range<usize>,
        late: bool,
    ) -> (Vec<u8>, Vec<u8>) {
        let mut suppressor = EchoSuppressor::new(true);
        let (mut mic_sent, mut queued, mut out) = (Vec::new(), Vec::new(), Vec::new());
        for (i, (c, m)) in call.chunks(320).zip(mic.chunks(320)).enumerate() {
            out.extend(suppressor.push(Channel::Call, &bytes(c)));
            let is_silent = silent.contains(&(i * 320));
            if late || !is_silent {
                queued.push(bytes(m));
            }
            if !is_silent {
                for frame in queued.drain(..) {
                    out.extend(suppressor.push(Channel::Mic, &frame));
                    mic_sent.extend(frame);
                }
            }
        }
        out.extend(suppressor.flush());
        let (mut call_out, mut mic_out) = (Vec::new(), Vec::new());
        for (channel, pcm) in out {
            match channel {
                Channel::Call => call_out.extend(pcm),
                Channel::Mic => mic_out.extend(pcm),
            }
        }
        assert_eq!(call_out, bytes(call), "the call passes through untouched");
        (mic_sent, mic_out)
    }

    #[test]
    fn a_mic_that_resumes_after_a_gap_is_still_matched() {
        // The gap starts inside a window; 5 s is longer than the call history kept.
        let start = N + 320;
        for gap_ms in [340, 1_000, 2_500, 5_000] {
            let gap = start..start + gap_ms * SAMPLES_PER_MS;
            // The mic sent ends on a whole window: a partial one is passed on unjudged.
            let call = noise(1, gap.end + N - 320, 8_000.0);
            let mic = echo_of(&call, DELAY, 0.5);
            let (sent, out) = run_with_mic_gap(&call, &mic, gap, false);
            assert_eq!(out.len(), sent.len(), "no mic audio is dropped");
            assert_eq!(silenced(&out[..N * 2], DELAY / WINDOW + 1), 1.0);
            // Every window after the one that straddles the gap is a copy again.
            assert_eq!(silenced(&out, N / WINDOW + 1), 1.0, "{gap_ms} ms gap");
        }
    }

    #[test]
    fn repeated_mic_gaps_are_each_corrected() {
        let call = noise(1, N * 5, 8_000.0);
        let mic = echo_of(&call, DELAY, 0.5);
        let mut suppressor = EchoSuppressor::new(true);
        let mut out = Vec::new();
        for (i, (c, m)) in call.chunks(320).zip(mic.chunks(320)).enumerate() {
            suppressor.push(Channel::Call, &bytes(c));
            // The first second of every four is missing.
            if i * 320 % N >= 16_000 {
                for (_, pcm) in suppressor.push(Channel::Mic, &bytes(m)) {
                    out.extend(pcm);
                }
            }
        }
        for (_, pcm) in suppressor.flush() {
            out.extend(pcm);
        }
        assert_eq!(silenced(&out, 0), 1.0);
    }

    #[test]
    fn late_mic_audio_that_catches_up_is_not_realigned() {
        // Nothing is missing from the mic, so its positions were right and must not move.
        let stall = N..N + 16_000 * 2;
        let call = noise(1, stall.end + N, 8_000.0);
        let mic = echo_of(&call, DELAY, 0.5);
        let mut suppressor = EchoSuppressor::new(true);
        for frame in call[..stall.end].chunks(320) {
            suppressor.push(Channel::Call, &bytes(frame));
        }
        for frame in mic[..stall.end].chunks(320) {
            suppressor.push(Channel::Mic, &bytes(frame));
        }
        assert_eq!(suppressor.mic_end(), stall.end / DECIMATE);
        let (sent, out) = run_with_mic_gap(&call, &mic, stall.clone(), true);
        assert_eq!(out.len(), sent.len());
        assert_eq!(silenced(&out, stall.end / WINDOW + 1), 1.0);
    }

    #[test]
    fn own_speech_is_kept_after_a_mic_gap() {
        let gap = N..N + 16_000 * 2;
        let call = noise(1, gap.end + N, 8_000.0);
        let own = noise(2, gap.end + N, 8_000.0);
        let (sent, out) = run_with_mic_gap(&call, &own, gap.clone(), false);
        assert_eq!(out, sent);
        let over = mix(&own, &echo_of(&call, DELAY, 0.5));
        let (sent, out) = run_with_mic_gap(&call, &over, gap, false);
        assert_eq!(out, sent);
    }

    #[test]
    fn a_mic_that_stops_again_is_not_held_for_good() {
        let call = noise(1, N, 8_000.0);
        let mut suppressor = EchoSuppressor::new(true);
        for frame in call[..N / 2].chunks(320) {
            suppressor.push(Channel::Call, &bytes(frame));
        }
        // One window, too little to realign on, then nothing more.
        let own = noise(2, WINDOW, 8_000.0);
        assert!(suppressor.push(Channel::Mic, &bytes(&own)).is_empty());
        let mut out = Vec::new();
        for frame in call[N / 2..].chunks(320) {
            for (channel, pcm) in suppressor.push(Channel::Call, &bytes(frame)) {
                if channel == Channel::Mic {
                    out.extend(pcm);
                }
            }
        }
        assert_eq!(out, bytes(&own), "released before the stream ends");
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
