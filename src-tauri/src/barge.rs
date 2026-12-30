//! The companion-side barge-in trigger, the path decided on
//! [#154](https://github.com/hivecommons/quorum-companion/issues/154) (its option A): while one
//! of Betty's spoken clips is playing, Silero voice activity detection on the meeting app's own
//! audio watches for a person talking over her and stops the clip she is playing, locally,
//! behind the same `QUORUM_BARGE_IN` flag that gates the hive's `cancel_speech` (#85, #86).
//!
//! Why the companion and not quorum: quorum's shipped trigger is energy-based and false-fires on
//! echo and noise, which is why the paired flags are off by default (the README, "Barge-in (off
//! by default)"). The `call` channel is the place to look: it carries the other participants and
//! never Betty's own playback (her clips go into the virtual microphone the meeting app records;
//! see design.md "Betty's voice setup"), so her voice cannot echo into the trigger the way it
//! does into quorum's energy gate, which watches the `mic` stream and there hears the call
//! itself on laptop speakers (design.md "Echo"). The `mic` channel is not used.
//!
//! A false cancel makes Betty go silent mid-sentence, so the trigger needs confirmed speech, not
//! one window of it: it fires only after speech — with the speech filter's two-window hangover
//! bridging the gaps inside an utterance — has run for `MIN_SPEECH_MS` while a clip is playing,
//! and the confirmation restarts with each clip, so speech from before a clip began never counts
//! toward stopping it. `QUORUM_COMPANION_BARGE_IN_MS` and
//! `QUORUM_COMPANION_BARGE_IN_THRESHOLD` override the window and the Silero threshold for a run,
//! so the consented real-fixture scorecard (#148) can tune them without a rebuild.
//!
//! A clip this trigger stops is reported failed with reason [`crate::speech::BARGED_IN`] on the
//! report route every clip already uses, so the hive settles the line and falls back to chat
//! exactly as when the person pressed Stop — no contract change (a "person talking" event the
//! hive could act on would be one; that stays quorum's `cancel_speech` to send). If someone is already
//! talking when the clip starts, the trigger stops it just the same: Betty yields the floor
//! rather than talk over them.
//!
//! The gate lives on the reader thread, like the speech filter (whose Silero state must not
//! cross threads), and scores the raw `call` frames before the filter, so it also runs with the
//! filter off; it never blocks and never touches the captured audio or the upload. It scores
//! the `call` audio continuously, so the model's state is current at each clip's start, but
//! counts toward a stop only while a clip is playing, and each clip (by id) starts a fresh
//! confirmation, back-to-back clips included. When the model cannot load, the trigger stays silent for the whole
//! meeting — a clip is never cut short on a guess — and the reader writes one line to the
//! diagnostics log.

use std::sync::Arc;

use silero_vad_crs::SileroVad;

use crate::audio::Channel;
use crate::denoise::{self, DEFAULT_VAD_THRESHOLD, SPEECH_HANGOVER_WINDOWS, VAD_WINDOW};
use crate::diagnostics::{Component, Kind};
use crate::speech::Barge;

/// How much speech (with the hangover bridging gaps) the trigger needs while a clip is playing
/// before it fires: about a syllable and a half, long enough that a cough or a door closing does
/// not cut Betty off, short enough to stop her within a word or two of being talked over.
pub const MIN_SPEECH_MS: usize = 256;
/// One Silero window in milliseconds (512 samples at 16 kHz).
const WINDOW_MS: usize = VAD_WINDOW * 1000 / denoise::SAMPLE_RATE_HZ;
/// `QUORUM_COMPANION_BARGE_IN_MS`: overrides `MIN_SPEECH_MS` for a run, in milliseconds. The
/// window is whole 32 ms Silero windows with a floor of one, so the value is rounded up to the
/// next multiple of 32 (`100` runs as 128); `override_notes` logs any value that is not in effect
/// as set.
pub const MS_ENV: &str = "QUORUM_COMPANION_BARGE_IN_MS";
/// `QUORUM_COMPANION_BARGE_IN_THRESHOLD`: overrides the Silero speech threshold for a run,
/// 0..=1 (the speech filter's default 0.5 when unset or unreadable).
pub const THRESHOLD_ENV: &str = "QUORUM_COMPANION_BARGE_IN_THRESHOLD";
const BYTES_PER_SAMPLE: usize = 2;
const I16_MAX: f32 = i16::MAX as f32;

/// The trigger for one capture session: one Silero instance watching the `call` channel while
/// the speaker plays a clip ([`Barge::playing`]), built on the reader thread. The session
/// builds it only with `QUORUM_BARGE_IN` set on the companion, so the off state (the default)
/// runs nothing at all in the capture path.
pub struct Gate {
    barge: Arc<Barge>,
    vad: Option<SileroVad>,
    threshold: f32,
    min_windows: usize,
    /// The clip the run belongs to; a different playing clip restarts the confirmation.
    clip: Option<u64>,
    /// Windows of speech (or hangover) in a row; the trigger fires when the run reaches
    /// `min_windows`.
    run: usize,
    hangover: usize,
    /// Input bytes that did not yet form a whole sample.
    pending: Vec<u8>,
    /// Samples that did not yet form a whole 32 ms window.
    window: Vec<i16>,
}

impl Gate {
    /// `new`, first recording each `override_notes` line as a configuration fault so a report's
    /// "overrides:" row can be checked against what the run used.
    pub fn reporting(barge: Arc<Barge>, app: &tauri::AppHandle) -> Gate {
        for note in override_notes() {
            crate::fault(
                app,
                Component::Capture,
                Kind::Config,
                "read barge-in override",
                &note,
            );
        }
        Gate::new(barge)
    }

    /// Builds the gate with this run's `MS_ENV` and `THRESHOLD_ENV` overrides.
    pub fn new(barge: Arc<Barge>) -> Gate {
        Gate::with(barge, threshold(), min_speech_windows())
    }

    fn with(barge: Arc<Barge>, threshold: f32, min_windows: usize) -> Gate {
        Gate {
            barge,
            vad: SileroVad::new().ok(),
            threshold,
            min_windows: min_windows.max(1),
            clip: None,
            run: 0,
            hangover: 0,
            pending: Vec::new(),
            window: Vec::with_capacity(VAD_WINDOW),
        }
    }

    /// True when the model loaded; false means the trigger stays silent for the session.
    pub fn vad_active(&self) -> bool {
        self.vad.is_some()
    }

    /// Feeds one captured frame, before the speech filter. Only the `call` channel is scored.
    /// Windows are scored continuously so the model's state is current when a clip begins, but
    /// count toward a stop only while a clip plays, and each clip restarts the confirmation.
    /// Never blocks and never panics.
    pub fn push(&mut self, channel: Channel, pcm: &[u8]) {
        if channel != Channel::Call {
            return;
        }
        self.pending.extend_from_slice(pcm);
        let whole = self.pending.len() - self.pending.len() % BYTES_PER_SAMPLE;
        for at in (0..whole).step_by(BYTES_PER_SAMPLE) {
            let sample = i16::from_le_bytes([self.pending[at], self.pending[at + 1]]);
            self.window.push(sample);
            if self.window.len() >= VAD_WINDOW {
                let rest = self.window.split_off(VAD_WINDOW);
                let block = std::mem::replace(&mut self.window, rest);
                let speech = self.is_speech(&block);
                // Sampled per window, so a clip swap mid-frame restarts the confirmation
                // before the new clip's first window is scored.
                let playing = self.barge.playing();
                if playing != self.clip {
                    self.clip = playing;
                    self.run = 0;
                    self.hangover = 0;
                }
                if self.clip.is_some() {
                    self.count(speech);
                }
            }
        }
        self.pending.drain(..whole);
    }

    /// One window's verdict from the model. When the model is missing or fails, the window
    /// counts as silence: the trigger must never cut a clip short on a guess.
    fn is_speech(&mut self, block: &[i16]) -> bool {
        let Some(vad) = self.vad.as_mut() else {
            return false;
        };
        let mut samples = [0.0f32; VAD_WINDOW];
        for (dst, src) in samples.iter_mut().zip(block.iter()) {
            *dst = *src as f32 / I16_MAX;
        }
        vad.forward_chunk(&samples)
            .map(|prob| prob >= self.threshold)
            .unwrap_or(false)
    }

    /// The confirmation state machine: speech extends the run and refills the hangover, the
    /// hangover bridges a short gap, and silence beyond it restarts the run. When the run
    /// reaches `min_windows` the playing clip is stopped through the same `Barge` the hive's
    /// `cancel_speech` uses, with the cause recorded so the speaker reports the clip failed
    /// with `speech::BARGED_IN` (the hive did not settle this one itself).
    fn count(&mut self, speech: bool) {
        if self.run >= self.min_windows {
            return; // already fired for this clip; the speaker is stopping it
        }
        if speech {
            self.run += 1;
            self.hangover = SPEECH_HANGOVER_WINDOWS;
        } else if self.hangover > 0 {
            self.run += 1;
            self.hangover -= 1;
        } else {
            self.run = 0;
            return;
        }
        if self.run >= self.min_windows {
            self.barge.interrupt();
        }
    }
}

/// The confirmation window for this run, in whole Silero windows: `MIN_SPEECH_MS`, or
/// `QUORUM_COMPANION_BARGE_IN_MS` when it parses, at least one window.
fn min_speech_windows() -> usize {
    parse_ms(std::env::var(MS_ENV).ok().as_deref())
}

/// Diagnostics lines for `MS_ENV` and `THRESHOLD_ENV` values that are not in effect as set (they
/// do not parse, are rounded to whole windows, or are clamped): each names the variable, the value
/// as set and the value in effect. Empty when neither is set or both are honored.
pub fn override_notes() -> Vec<String> {
    override_notes_for(
        std::env::var(MS_ENV).ok().as_deref(),
        std::env::var(THRESHOLD_ENV).ok().as_deref(),
    )
}

fn override_notes_for(ms: Option<&str>, threshold: Option<&str>) -> Vec<String> {
    let mut notes = Vec::new();
    if let Some(raw) = ms {
        let effective = parse_ms(Some(raw)) * WINDOW_MS;
        if raw.trim().parse::<usize>().ok() != Some(effective) {
            notes.push(format!(
                "{MS_ENV} is {raw:?}, which cannot be used as set; running with {effective} ms"
            ));
        }
    }
    if let Some(raw) = threshold {
        let effective = parse_threshold(Some(raw));
        if !raw.trim().parse::<f32>().is_ok_and(|v| v == effective) {
            notes.push(format!(
                "{THRESHOLD_ENV} is {raw:?}, which cannot be used as set; running with {effective}"
            ));
        }
    }
    notes
}

fn parse_ms(value: Option<&str>) -> usize {
    let ms = value
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(MIN_SPEECH_MS)
        .max(WINDOW_MS);
    ms.div_ceil(WINDOW_MS)
}

/// The Silero speech threshold for this run: the speech filter's default, or
/// `QUORUM_COMPANION_BARGE_IN_THRESHOLD` when it parses, clamped to 0..=1.
fn threshold() -> f32 {
    parse_threshold(std::env::var(THRESHOLD_ENV).ok().as_deref())
}

fn parse_threshold(value: Option<&str>) -> f32 {
    value
        .and_then(|v| v.trim().parse::<f32>().ok())
        .filter(|v| v.is_finite())
        .map(|v| v.clamp(0.0, 1.0))
        .unwrap_or(DEFAULT_VAD_THRESHOLD)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// PCM of `ms` of pseudo-noise on the int16 scale. The pattern does not matter: the
    /// threshold extremes decide the model's verdict, as in denoise.rs's tests.
    fn noise_pcm(ms: usize) -> Vec<u8> {
        let samples = ms * denoise::SAMPLE_RATE_HZ / 1000;
        let mut seed = 1u32;
        (0..samples)
            .flat_map(|_| {
                seed = seed.wrapping_mul(1103515245).wrapping_add(12345);
                ((seed >> 16) as i16 / 4).to_le_bytes()
            })
            .collect()
    }

    /// A gate over a `Barge` with clip 7 playing: the gate, the ledger and the clip's abort flag.
    fn playing(threshold: f32, min_windows: usize) -> (Gate, Arc<Barge>, Arc<AtomicBool>) {
        let barge = Arc::new(Barge::new(true));
        barge.queued(7);
        let abort = barge.begin(7).expect("clip 7 plays");
        assert!(barge.speaking());
        let gate = Gate::with(barge.clone(), threshold, min_windows);
        assert!(gate.vad_active(), "the embedded model must load");
        (gate, barge, abort)
    }

    #[test]
    fn confirmed_speech_stops_the_playing_clip() {
        // Threshold 0: every window counts as speech, as in denoise.rs's tests.
        let (mut gate, barge, abort) = playing(0.0, 2);
        gate.push(Channel::Call, &noise_pcm(100));
        assert!(abort.load(Ordering::SeqCst), "the clip is stopped");
        assert!(
            barge.take_interrupted(7),
            "the cause is the companion's own trigger"
        );
        assert!(!barge.take_interrupted(7), "the mark is taken once");
    }

    #[test]
    fn speech_below_the_confirmation_window_does_not_stop_the_clip() {
        let (mut gate, _, abort) = playing(0.0, 8);
        gate.push(Channel::Call, &noise_pcm(100));
        assert!(!abort.load(Ordering::SeqCst), "about 3 windows is under 8");
    }

    #[test]
    fn silence_never_stops_the_clip() {
        // Threshold 1: noise never reaches a probability of 1, so no window is speech.
        let (mut gate, _, abort) = playing(1.0, 1);
        gate.push(Channel::Call, &noise_pcm(500));
        assert!(!abort.load(Ordering::SeqCst));
    }

    #[test]
    fn only_the_call_channel_is_scored() {
        let (mut gate, _, abort) = playing(0.0, 1);
        gate.push(Channel::Mic, &noise_pcm(200));
        assert!(!abort.load(Ordering::SeqCst), "the mic is not watched");
    }

    #[test]
    fn speech_from_before_the_clip_does_not_count_toward_stopping_it() {
        let barge = Arc::new(Barge::new(true));
        let mut gate = Gate::with(barge.clone(), 0.0, 2);
        gate.push(Channel::Call, &noise_pcm(100));
        barge.queued(7);
        let abort = barge.begin(7).unwrap();
        gate.push(Channel::Call, &noise_pcm(WINDOW_MS));
        assert!(
            !abort.load(Ordering::SeqCst),
            "one window in the clip is under the confirmation"
        );
        gate.push(Channel::Call, &noise_pcm(WINDOW_MS));
        assert!(abort.load(Ordering::SeqCst), "the second window confirms");
    }

    #[test]
    fn the_next_queued_clip_gets_a_fresh_confirmation_without_an_idle_frame() {
        let (mut gate, barge, abort) = playing(0.0, 2);
        gate.push(Channel::Call, &noise_pcm(100));
        assert!(abort.load(Ordering::SeqCst), "clip 7 is stopped");
        // The speaker moves straight on to clip 8; no frame arrives while nothing plays.
        barge.queued(8);
        barge.finish(7);
        let next = barge.begin(8).expect("clip 8 plays");
        gate.push(Channel::Call, &noise_pcm(WINDOW_MS));
        assert!(
            !next.load(Ordering::SeqCst),
            "one window is under the confirmation"
        );
        gate.push(Channel::Call, &noise_pcm(WINDOW_MS));
        assert!(next.load(Ordering::SeqCst), "clip 8 is protected too");
        assert!(barge.take_interrupted(8));
    }

    #[test]
    fn hangover_bridges_short_gaps_and_silence_restarts_the_run() {
        let (mut gate, _, abort) = playing(0.5, 5);
        gate.count(true);
        gate.count(true);
        gate.count(false); // hangover window 1
        gate.count(false); // hangover window 2
        assert!(!abort.load(Ordering::SeqCst), "4 of 5 windows");
        gate.count(false); // past the hangover: the run restarts
        gate.count(true);
        gate.count(true);
        gate.count(true);
        gate.count(true);
        assert!(
            !abort.load(Ordering::SeqCst),
            "4 after the restart is still under 5"
        );
        gate.count(true);
        assert!(abort.load(Ordering::SeqCst), "the fifth window confirms");
    }

    #[test]
    fn odd_frame_sizes_count_the_same_windows() {
        let whole = {
            let (mut gate, _, _) = playing(0.0, 100); // never fires: count the windows
            gate.push(Channel::Call, &noise_pcm(70));
            gate.run
        };
        let split = {
            let (mut gate, _, _) = playing(0.0, 100);
            for chunk in noise_pcm(70).chunks(37) {
                gate.push(Channel::Call, chunk);
            }
            gate.run
        };
        assert_eq!(whole, split);
        assert_eq!(whole, 2, "70 ms is two whole 32 ms windows");
    }

    #[test]
    fn a_gate_without_the_model_never_stops_a_clip() {
        let (mut gate, _, abort) = playing(0.0, 1);
        gate.vad = None;
        assert!(!gate.vad_active());
        gate.push(Channel::Call, &noise_pcm(200));
        assert!(
            !abort.load(Ordering::SeqCst),
            "a clip is never cut short on a guess"
        );
    }

    #[test]
    fn the_ms_env_overrides_and_bad_values_keep_the_default() {
        assert_eq!(parse_ms(None), 8, "MIN_SPEECH_MS is 8 windows");
        assert_eq!(parse_ms(Some("junk")), 8);
        assert_eq!(parse_ms(Some(" 64 ")), 2);
        assert_eq!(parse_ms(Some("1")), 1);
        assert_eq!(parse_ms(Some("0")), 1, "at least one window");
    }

    #[test]
    fn overrides_not_in_effect_as_set_are_named() {
        assert!(override_notes_for(None, None).is_empty());
        assert!(override_notes_for(Some(" 64 "), Some("0.7")).is_empty());
        let notes = override_notes_for(Some("100"), None);
        assert_eq!(notes.len(), 1);
        assert!(notes[0].contains(MS_ENV) && notes[0].contains("\"100\""));
        assert!(notes[0].contains("128 ms"));
        let notes = override_notes_for(Some("junk"), Some("0,5"));
        assert_eq!(notes.len(), 2);
        assert!(notes[0].contains("256 ms"));
        assert!(notes[1].contains(THRESHOLD_ENV) && notes[1].contains("\"0,5\""));
    }

    #[test]
    fn the_threshold_env_overrides_and_bad_values_keep_the_default() {
        assert_eq!(parse_threshold(None), DEFAULT_VAD_THRESHOLD);
        assert_eq!(parse_threshold(Some("junk")), DEFAULT_VAD_THRESHOLD);
        assert_eq!(parse_threshold(Some(" 0.7 ")), 0.7);
        assert_eq!(parse_threshold(Some("1.5")), 1.0);
        assert_eq!(parse_threshold(Some("-3")), 0.0);
        assert_eq!(parse_threshold(Some("NaN")), DEFAULT_VAD_THRESHOLD);
        assert_eq!(parse_threshold(Some("inf")), DEFAULT_VAD_THRESHOLD);
    }
}
