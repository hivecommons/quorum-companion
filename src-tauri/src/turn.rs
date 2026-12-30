//! The early end-of-turn hook (hivecommons/hive#21472, step C2): when a channel's speaker pauses,
//! score the trailing audio with the in-process smart-turn model (smart_turn.rs) and, when the
//! model is confident the turn is complete, tell the hive so it can finalize the speaker's line
//! before the full pause runs out.
//!
//! The hook mirrors quorum's own pause decision (src/companion/segmenter.ts and the early
//! transcription in adapter.ts) on exactly the bytes the companion uploads: 20 ms frames, a frame
//! RMS of 500 on the int16 scale counts as speech, an utterance is speech plus its pauses until
//! 500 ms of silence close it, and the hook fires when an utterance with at least 300 ms of speech
//! has been quiet for `QUORUM_COMPANION_EARLY_MS` (100 ms). Scoring and the report to the hive run
//! on a worker thread (spawned in session.rs); the reader only feeds bytes and never blocks, and
//! the audio itself is untouched.
//!
//! The whole stage sits behind the Settings toggle `smart_turn`, off by default: the consented
//! real-fixture scorecard on quorum-companion#148 governs enabling it. It is armed only when the
//! session uploads audio: with `transcribe_locally` also on, no audio chunk is ever sent (the
//! hive receives text segments), the companion itself cuts and transcribes each utterance, and
//! the hint's `seq` — a count of pushed audio chunks — would name a sequence the hive does not
//! hold (#540), so the hook is not built at all and no signal is sent in that mode. Whenever the
//! model or its ONNX Runtime cannot load, a scoring call fails, or the hive refuses the signal,
//! no signal is sent and the turn ends at the usual pause, exactly as with the toggle off: the
//! previous RMS/silence behavior is both the default and the fallback. The signal itself is additive
//! (`quorum.contract/v1.x`): a route older hives do not know, which answer 404, after which the
//! companion stops sending it for the session, so nothing changes for them.

use std::collections::{HashMap, VecDeque};
use std::sync::mpsc::SyncSender;

use crate::audio::Channel;
use crate::diagnostics::{Component, Kind};
use crate::smart_turn;

/// One gate frame, quorum's `FRAME_MS`.
pub const FRAME_MS: usize = 20;
/// Samples in one 20 ms frame at 16 kHz.
pub const FRAME_SAMPLES: usize = smart_turn::SAMPLE_RATE_HZ * FRAME_MS / 1000;
/// Frame RMS on the int16 scale at or above which a frame is speech (quorum's
/// `QUORUM_COMPANION_VAD_THRESHOLD` default).
const SPEECH_RMS: f64 = 500.0;
/// Speech an utterance needs before its pause can hint (quorum's
/// `QUORUM_COMPANION_MIN_SPEECH_MS` default).
const MIN_SPEECH_MS: usize = 300;
/// Silence that closes an utterance (quorum's `QUORUM_COMPANION_SILENCE_MS` default).
const SILENCE_MS: usize = 500;
/// Silence after speech that triggers the hook (quorum's `QUORUM_COMPANION_EARLY_MS` default).
const EARLY_MS: usize = 100;
/// The longest utterance, as quorum cuts it (quorum's `QUORUM_COMPANION_MAX_SEGMENT_S` default).
const MAX_SEGMENT_MS: usize = 20_000;
/// Samples in one uploaded chunk (audio.rs, one second).
const SAMPLES_PER_CHUNK: usize = crate::audio::CHUNK_BYTES / 2;
/// Turn-completion probability at or above which the hook reports the turn complete: the sidecar
/// quorum runs beside its transcription service uses the same default (quorum
/// tools/smart-turn/server.py). The consented scorecard on quorum-companion#148 sets the
/// operating threshold; until it does, this stays the sidecar's default.
pub const COMPLETE_THRESHOLD: f32 = 0.5;
/// Overrides COMPLETE_THRESHOLD for a run, 0..=1; anything unreadable keeps the default (and
/// `threshold_note` says so in the diagnostics log).
pub const THRESHOLD_ENV: &str = "QUORUM_COMPANION_SMART_TURN_THRESHOLD";
/// Hints waiting for the scorer: at one hint per pause this outlasts a busy meeting, and a full
/// queue drops the hint (it would be stale by the time the scorer took it anyway).
pub const QUEUE: usize = 16;

/// One pause the hook decided to score: the channel; the chunk the pause landed in, as the number
/// of chunks the companion had pushed on that channel, so the hive can place the hint against its
/// own chunk sequence; and the trailing 8 s of the channel's audio in -1..1.
#[derive(Clone, Debug, PartialEq)]
pub struct TurnHint {
    pub channel: Channel,
    pub seq: u64,
    pub audio: Vec<f32>,
}

/// What the scorer does with one pause.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Report {
    /// The model scored the turn complete: tell the hive, with the probability it gave.
    Complete(f32),
    /// Say nothing: the model is unavailable, scoring failed, or the probability is under the
    /// threshold. The turn ends at the usual pause, exactly as with smart-turn off.
    Hold,
}

/// Scores one pause: complete at or above `threshold`, held otherwise. A scoring error holds (the
/// fallback), never fails the session.
pub fn report(probability: Result<f32, String>, threshold: f32) -> Report {
    match probability {
        Ok(p) if p >= threshold => Report::Complete(p),
        _ => Report::Hold,
    }
}

/// Which smart-turn scoring errors of one session get a diagnostics record: only the first, so a
/// model that fails on every pause leaves one line in the bounded log instead of pushing the
/// session's other faults out of it.
#[derive(Debug, Default)]
pub struct ScoringFaults {
    recorded: bool,
}

impl ScoringFaults {
    /// The error worth recording for this score, if any: the session's first scoring error.
    pub fn first<'a>(&mut self, probability: &'a Result<f32, String>) -> Option<&'a str> {
        match probability {
            Err(error) if !self.recorded => {
                self.recorded = true;
                Some(error)
            }
            _ => None,
        }
    }
}

/// The operating threshold: `COMPLETE_THRESHOLD`, or `QUORUM_COMPANION_SMART_TURN_THRESHOLD` when
/// it parses, clamped to 0..=1.
pub fn complete_threshold() -> f32 {
    parse_threshold(std::env::var(THRESHOLD_ENV).ok().as_deref())
}

/// The diagnostics line for a THRESHOLD_ENV value that is not in effect as set (it does not parse,
/// or is clamped), naming the variable, the value as set and the value in effect; `None` when the
/// variable is unset or honored.
pub fn threshold_note() -> Option<String> {
    threshold_note_for(std::env::var(THRESHOLD_ENV).ok().as_deref())
}

/// `complete_threshold`, first recording `threshold_note` as a configuration fault when there is one.
pub fn reported_threshold(app: &tauri::AppHandle) -> f32 {
    if let Some(note) = threshold_note() {
        crate::fault(
            app,
            Component::Capture,
            Kind::Config,
            "read smart-turn override",
            &note,
        );
    }
    complete_threshold()
}

fn threshold_note_for(value: Option<&str>) -> Option<String> {
    let raw = value?;
    let effective = parse_threshold(Some(raw));
    let honored = raw.trim().parse::<f32>().is_ok_and(|v| v == effective);
    (!honored).then(|| {
        format!(
            "{THRESHOLD_ENV} is {raw:?}, which cannot be used as set; running with {effective}"
        )
    })
}

/// Whether a THRESHOLD_ENV value overrides the default, and with what.
fn parse_threshold(value: Option<&str>) -> f32 {
    value
        .and_then(|v| v.trim().parse::<f32>().ok())
        .map(|v| v.clamp(0.0, 1.0))
        .unwrap_or(COMPLETE_THRESHOLD)
}

/// The early-turn hook for one capture session. Feed it the same filtered bytes the chunker gets
/// (exactly the audio the hive receives); each pause it scores hands the trailing 8 s of its
/// channel to the worker. Hints the worker cannot take (its queue is full, or it stopped because
/// the model could not load) are dropped, which only costs the early answer: the turn still ends
/// at the usual pause.
pub struct EarlyTurn {
    gates: HashMap<Channel, Gate>,
    tx: SyncSender<TurnHint>,
}

impl EarlyTurn {
    pub fn new(tx: SyncSender<TurnHint>) -> Self {
        EarlyTurn {
            gates: HashMap::new(),
            tx,
        }
    }

    /// Feeds one channel's outgoing PCM. Never blocks and never panics on a stopped worker.
    pub fn push(&mut self, channel: Channel, pcm: &[u8]) {
        let mut hints = Vec::new();
        self.gates.entry(channel).or_default().feed(pcm, &mut hints);
        for (seq, audio) in hints {
            let _ = self.tx.try_send(TurnHint {
                channel,
                seq,
                audio,
            });
        }
    }
}

/// The hook for a session: `None` unless the person turned smart-turn on and the session uploads
/// audio (`transcribe_locally` off), so the off states (the defaults) run nothing at all in the
/// capture path and send nothing on the wire. A local-transcription session sends text segments,
/// no audio chunks, so the hive holds no chunk sequence the hint's `seq` could name — and the
/// companion itself cuts and transcribes the utterances there, so there is no audio finalization
/// the signal could move earlier (#540).
pub fn hook(
    smart_turn: bool,
    transcribe_locally: bool,
    tx: SyncSender<TurnHint>,
) -> Option<EarlyTurn> {
    (smart_turn && !transcribe_locally).then(|| EarlyTurn::new(tx))
}

/// One channel's pause gate: quorum's segmenter rule (which frame is speech, when an utterance
/// opens and closes) closely enough to know when quorum's early-transcription pause is reached,
/// plus the trailing 8 s of audio for the model.
#[derive(Default)]
struct Gate {
    /// True while an utterance is open: from its first speech frame until silence or the maximum
    /// length closes it. Silence between utterances changes nothing, as in quorum's segmenter.
    open: bool,
    /// A sample byte split across two helper frames (never happens; cheap to hold).
    pending: Option<u8>,
    /// Sum of squares of the frame being filled, and its sample count.
    frame_sq: i64,
    frame_len: usize,
    /// Speech frames in the open utterance, and silence since its last speech frame.
    speech_ms: usize,
    silent_ms: usize,
    /// The utterance's whole length, speech and pauses.
    utterance_ms: usize,
    /// True once this pause has been handed over; cleared when the speaker carries on.
    hinted: bool,
    /// The channel's audio, the trailing 8 s, in -1..1.
    tail: VecDeque<f32>,
    /// Samples pushed so far: the clock the hint's chunk is read from.
    samples: u64,
}

impl Gate {
    /// Feeds PCM bytes; every pause that reaches the early window adds `(chunk, audio)` to `out`.
    fn feed(&mut self, pcm: &[u8], out: &mut Vec<(u64, Vec<f32>)>) {
        let mut rest = pcm;
        // A sample split across two frames: its low byte waited in `pending`.
        if let Some(low) = self.pending.take() {
            match rest.split_first() {
                Some((&high, tail)) => {
                    self.sample(i16::from_le_bytes([low, high]), out);
                    rest = tail;
                }
                None => self.pending = Some(low),
            }
        }
        let (pairs, remainder) = rest.as_chunks::<2>();
        for pair in pairs {
            self.sample(i16::from_le_bytes(*pair), out);
        }
        self.pending = remainder.first().copied();
    }

    /// Pushes one sample into the tail and, when it completes a 20 ms frame, closes the frame.
    fn sample(&mut self, sample: i16, out: &mut Vec<(u64, Vec<f32>)>) {
        self.tail.push_back(f32::from(sample) / 32768.0);
        if self.tail.len() > smart_turn::WINDOW_SAMPLES {
            self.tail.pop_front();
        }
        self.samples += 1;
        self.frame_sq += i64::from(sample) * i64::from(sample);
        self.frame_len += 1;
        if self.frame_len == FRAME_SAMPLES {
            self.frame(out);
        }
    }

    /// Closes one 20 ms frame: speech or silence, the early-pause check, then the utterance close,
    /// each as quorum's segmenter and adapter do it.
    fn frame(&mut self, out: &mut Vec<(u64, Vec<f32>)>) {
        let speech = (self.frame_sq as f64 / FRAME_SAMPLES as f64).sqrt() >= SPEECH_RMS;
        self.frame_sq = 0;
        self.frame_len = 0;
        if !self.open {
            if !speech {
                return;
            }
            self.open = true;
            self.speech_ms = 0;
            self.silent_ms = 0;
            self.utterance_ms = 0;
            self.hinted = false;
        }
        self.utterance_ms += FRAME_MS;
        if speech {
            self.speech_ms += FRAME_MS;
            self.silent_ms = 0;
            self.hinted = false;
        } else {
            self.silent_ms += FRAME_MS;
            if !self.hinted && self.silent_ms >= EARLY_MS && self.speech_ms >= MIN_SPEECH_MS {
                self.hinted = true;
                out.push((self.pause_chunk(), self.tail.iter().copied().collect()));
            }
        }
        if self.silent_ms >= SILENCE_MS || self.utterance_ms >= MAX_SEGMENT_MS {
            // The utterance is closed, as quorum's segmenter closes it; the next one needs its own
            // speech before its pause can hint.
            self.open = false;
            self.speech_ms = 0;
            self.silent_ms = 0;
            self.utterance_ms = 0;
            self.hinted = false;
        }
    }

    /// The chunk the pause's last sample landed in: the chunks pushed so far on this channel.
    fn pause_chunk(&self) -> u64 {
        (self.samples - 1) / SAMPLES_PER_CHUNK as u64
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{self, TryRecvError};

    #[test]
    fn only_the_first_scoring_error_of_a_session_is_recorded() {
        let mut faults = ScoringFaults::default();
        assert_eq!(faults.first(&Ok(0.9)), None);
        assert_eq!(
            faults.first(&Err("running smart-turn: bad input".to_string())),
            Some("running smart-turn: bad input")
        );
        assert_eq!(faults.first(&Err("again".to_string())), None);
        assert_eq!(faults.first(&Ok(0.1)), None);
    }

    /// PCM of `ms` of speech: every sample at full 6000, so every frame's RMS is 6000, well over
    /// the 500 speech threshold, and the pattern the tail ends up carrying does not matter here.
    fn speech_pcm(ms: usize) -> Vec<u8> {
        pcm(ms, 6000)
    }

    /// PCM of `ms` of silence.
    fn silence_pcm(ms: usize) -> Vec<u8> {
        pcm(ms, 0)
    }

    /// PCM of `ms` of a constant `level` (alternating sign, so the tail is not constant).
    fn pcm(ms: usize, level: i16) -> Vec<u8> {
        let samples = ms * smart_turn::SAMPLE_RATE_HZ / 1000;
        (0..samples)
            .flat_map(|i| {
                let value = if level == 0 || i.is_multiple_of(2) {
                    level
                } else {
                    -level
                };
                value.to_le_bytes()
            })
            .collect()
    }

    /// A hook with its receiver, so tests can read the hints back.
    struct Harness {
        early: EarlyTurn,
        rx: mpsc::Receiver<TurnHint>,
    }

    impl Harness {
        fn new() -> Harness {
            let (tx, rx) = mpsc::sync_channel(QUEUE);
            Harness {
                early: EarlyTurn::new(tx),
                rx,
            }
        }

        fn push(&mut self, channel: Channel, pcm: &[u8]) {
            self.early.push(channel, pcm);
        }

        fn hints(&self) -> Vec<TurnHint> {
            let mut hints = Vec::new();
            while let Ok(hint) = self.rx.try_recv() {
                hints.push(hint);
            }
            hints
        }
    }

    #[test]
    fn fires_once_per_pause_at_the_early_window() {
        let mut h = Harness::new();
        h.push(Channel::Mic, &speech_pcm(400));
        assert_eq!(h.hints(), Vec::new(), "no pause yet");
        h.push(Channel::Mic, &silence_pcm(80));
        assert_eq!(
            h.hints(),
            Vec::new(),
            "80 ms is under the 100 ms early window"
        );
        h.push(Channel::Mic, &silence_pcm(40));
        let hints = h.hints();
        assert_eq!(hints.len(), 1, "one hint when the pause reaches 100 ms");
        assert_eq!(hints[0].channel, Channel::Mic);
        // 400 + 120 ms = 6560 samples, all inside the first chunk.
        assert_eq!(hints[0].seq, 0);
        // The same pause never hints twice, however long the silence runs.
        h.push(Channel::Mic, &silence_pcm(1000));
        assert_eq!(h.hints(), Vec::new());
        // The speaker carries on and pauses again: a new hint, in the chunk the pause landed in.
        h.push(Channel::Mic, &speech_pcm(400));
        h.push(Channel::Mic, &silence_pcm(120));
        let hints = h.hints();
        assert_eq!(hints.len(), 1);
        // 1520 ms of the first utterance and its silence, then 400 ms of speech and 100 ms of
        // silence: 2020 ms = 32320 samples, so the pause's last sample is in chunk 2.
        assert_eq!(hints[0].seq, 2, "1520 + 400 + 100 ms of audio");
    }

    #[test]
    fn a_pause_under_the_early_window_never_hints() {
        let mut h = Harness::new();
        h.push(Channel::Mic, &speech_pcm(400));
        h.push(Channel::Mic, &silence_pcm(80));
        h.push(Channel::Mic, &speech_pcm(400));
        h.push(Channel::Mic, &silence_pcm(80));
        assert_eq!(h.hints(), Vec::new());
    }

    #[test]
    fn an_utterance_under_the_minimum_speech_never_hints() {
        let mut h = Harness::new();
        h.push(Channel::Call, &speech_pcm(280));
        h.push(Channel::Call, &silence_pcm(400));
        assert_eq!(
            h.hints(),
            Vec::new(),
            "280 ms of speech is under the 300 ms minimum"
        );
    }

    #[test]
    fn silence_alone_never_hints() {
        let mut h = Harness::new();
        h.push(Channel::Mic, &silence_pcm(2000));
        h.push(Channel::Call, &silence_pcm(2000));
        assert_eq!(h.hints(), Vec::new());
    }

    #[test]
    fn the_hint_carries_the_trailing_eight_seconds() {
        let mut h = Harness::new();
        h.push(Channel::Call, &speech_pcm(9000));
        h.push(Channel::Call, &silence_pcm(120));
        let hints = h.hints();
        assert_eq!(hints.len(), 1);
        assert_eq!(hints[0].audio.len(), smart_turn::WINDOW_SAMPLES);
    }

    #[test]
    fn a_monologue_is_cut_like_quorum_cuts_it() {
        // 20 s of speech closes the utterance, as quorum's segmenter does at
        // QUORUM_COMPANION_MAX_SEGMENT_S; the speech after it is a new utterance that needs its
        // own 300 ms of speech and its own pause before it can hint.
        let mut h = Harness::new();
        h.push(Channel::Mic, &speech_pcm(20_000));
        h.push(Channel::Mic, &speech_pcm(280));
        h.push(Channel::Mic, &silence_pcm(600));
        assert_eq!(h.hints(), Vec::new(), "the new utterance is too short");
        h.push(Channel::Mic, &speech_pcm(400));
        h.push(Channel::Mic, &silence_pcm(120));
        assert_eq!(h.hints().len(), 1);
    }

    #[test]
    fn channels_gate_independently() {
        let mut h = Harness::new();
        h.push(Channel::Mic, &speech_pcm(400));
        h.push(Channel::Call, &silence_pcm(400));
        h.push(Channel::Mic, &silence_pcm(120));
        let hints = h.hints();
        assert_eq!(hints.len(), 1);
        assert_eq!(hints[0].channel, Channel::Mic);
    }

    #[test]
    fn odd_frame_sizes_count_the_same_audio() {
        let one = {
            let mut h = Harness::new();
            h.push(Channel::Mic, &speech_pcm(400));
            h.push(Channel::Mic, &silence_pcm(120));
            h.hints()
        };
        let split = {
            let mut h = Harness::new();
            let mut stream = speech_pcm(400);
            stream.extend(silence_pcm(120));
            // Frames that straddle samples and 20 ms gates alike.
            for chunk in stream.chunks(37) {
                h.push(Channel::Mic, chunk);
            }
            h.hints()
        };
        assert_eq!(one, split);
    }

    #[test]
    fn nothing_runs_when_the_setting_is_off() {
        let (tx, _rx) = mpsc::sync_channel(QUEUE);
        assert!(hook(false, false, tx).is_none());
        let (tx, _rx) = mpsc::sync_channel(QUEUE);
        assert!(hook(true, false, tx).is_some());
    }

    #[test]
    fn a_local_transcription_session_never_arms_the_hook() {
        // #540: with local transcription on the session sends text segments, not audio chunks,
        // so the hive holds no chunk sequence the hint's seq could name — and the companion
        // itself cuts and transcribes the utterances, so there is no audio finalization the
        // signal could move earlier. "No signal" is the same fallback every other unavailable
        // case already defines.
        let (tx, _rx) = mpsc::sync_channel(QUEUE);
        assert!(hook(true, true, tx).is_none());
        let (tx, _rx) = mpsc::sync_channel(QUEUE);
        assert!(hook(false, true, tx).is_none());
    }

    #[test]
    fn hints_are_dropped_when_the_scorer_is_gone() {
        // The worker stops when the model cannot load; the reader must go on without it.
        let (tx, rx) = mpsc::sync_channel(QUEUE);
        drop(rx);
        let mut early = EarlyTurn::new(tx);
        early.push(Channel::Mic, &speech_pcm(400));
        early.push(Channel::Mic, &silence_pcm(120));
        early.push(Channel::Mic, &silence_pcm(120));
    }

    #[test]
    fn reports_complete_only_at_or_above_the_threshold() {
        assert_eq!(report(Ok(0.499), 0.5), Report::Hold);
        assert_eq!(report(Ok(0.5), 0.5), Report::Complete(0.5));
        assert_eq!(report(Ok(0.9), 0.5), Report::Complete(0.9));
        // A scoring error holds: the fallback, never a failed session.
        assert_eq!(
            report(Err("smart-turn returned 1.5".into()), 0.5),
            Report::Hold
        );
    }

    #[test]
    fn the_threshold_env_overrides_and_bad_values_keep_the_default() {
        assert_eq!(parse_threshold(None), COMPLETE_THRESHOLD);
        assert_eq!(parse_threshold(Some("junk")), COMPLETE_THRESHOLD);
        assert_eq!(parse_threshold(Some(" 0.7 ")), 0.7);
        assert_eq!(parse_threshold(Some("1.5")), 1.0);
        assert_eq!(parse_threshold(Some("-3")), 0.0);
    }

    #[test]
    fn an_override_that_is_not_in_effect_as_set_is_named() {
        assert_eq!(threshold_note_for(None), None);
        assert_eq!(threshold_note_for(Some(" 0.7 ")), None);
        let note = threshold_note_for(Some("0,5")).unwrap();
        assert!(note.contains(THRESHOLD_ENV) && note.contains("\"0,5\""));
        assert!(note.contains("running with 0.5"));
        let empty = threshold_note_for(Some("")).unwrap();
        assert!(empty.contains("running with 0.5"));
        let clamped = threshold_note_for(Some("1.5")).unwrap();
        assert!(clamped.contains("running with 1"));
    }

    #[test]
    fn a_full_queue_drops_the_hint_rather_than_blocking_the_reader() {
        // A rendezvous queue nobody reads from: every hint is dropped, nothing blocks or panics.
        let (tx, rx) = mpsc::sync_channel(0);
        let mut early = EarlyTurn::new(tx);
        early.push(Channel::Mic, &speech_pcm(400));
        early.push(Channel::Mic, &silence_pcm(120));
        assert!(matches!(rx.try_recv(), Err(TryRecvError::Empty)));
    }
}
