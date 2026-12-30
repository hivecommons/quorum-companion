//! The capture-path resource soak (quorum-companion#185): the measurement behind design.md's
//! "Resource envelope" — what the speech filter, the echo suppressor and smart-turn cost the
//! computer during a call, as CPU percent and resident memory.
//!
//! `capture_soak` is an ignored test, the `scripts/spike-b/measure.sh` pattern: CI never runs
//! it, and `scripts/resource-soak/measure.sh` runs it once per configuration while sampling
//! `ps` for CPU and resident memory. The test runs the exact per-frame work the capture
//! session's reader thread does (`session.rs`'s `spawn_reader`: the echo suppressor, then one
//! speech filter per channel — the mic chain and the call chain — then the early-turn gate,
//! then the chunker; with smart-turn on, a worker thread scores every pause the gate hands
//! over, `spawn_turn`'s loop minus the report to the hive) on two-channel TTS speech paced at
//! real time — one second of call and microphone audio per second of wall clock, the rate a
//! capture actually receives — so a `ps` sampler watching this process reads the duty cycle a
//! call would produce.
//!
//! What it deliberately does not measure, recorded with the numbers in design.md: the capture
//! helper process, the sender and replies threads (no hive is contacted), the window, and the
//! battery — the real-call stretches on [#194](https://github.com/hivecommons/quorum-companion/issues/194)
//! carry those.
//!
//! Environment: `QUORUM_SOAK_SECS` (the window, default 600 s), `QUORUM_SOAK_FILTER` (`on` or
//! `off`, default `off`), `QUORUM_SOAK_SMART_TURN` (`on` or `off`, default `off`),
//! `QUORUM_SOAK_AUDIO_CALL` and `QUORUM_SOAK_AUDIO_MIC` (raw s16le 16 kHz mono PCM files, the
//! TTS speech `scripts/resource-soak/make-audio.py` builds; unset means the in-code formant
//! generator, the plumbing source — see [`ChannelAudio`]) and `QUORUM_SOAK_SMART_TURN_DIR`
//! (the directory holding the ONNX Runtime library and the model as
//! `scripts/fetch-smart-turn.sh` stages them; the default is `smart-turn/` beside the app
//! crate's manifest, so the standalone harness can point at the repository's copy).

#![cfg(test)]

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use crate::audio::{Channel, Chunker};
use crate::denoise::{CaptureFilter, FilterConfig, DEFAULT_VAD_THRESHOLD, SAMPLE_RATE_HZ};
use crate::echo::EchoSuppressor;
use crate::smart_turn::{ModelPaths, SmartTurn};
use crate::turn;

/// The soak feeds both channels in 100 ms pieces, call then mic, the order and rough size a
/// helper delivers; smaller than a second so the echo suppressor's cross-channel timing sees
/// the two channels in step, the steady state of a call. A call channel that starts late or has a
/// gap, as on Linux, is not exercised here; echo.rs's own tests cover its realignment.
const STEP_MS: usize = 100;
const STEP_SAMPLES: usize = SAMPLE_RATE_HZ * STEP_MS / 1000;
/// One second of 16 kHz mono s16le audio.
const SECOND_SAMPLES: usize = SAMPLE_RATE_HZ;

/// Which configuration a stretch runs: #185's three are filter off, filter on, and filter on
/// with smart-turn on.
#[derive(Clone, Copy, Debug, PartialEq)]
struct SoakConfig {
    filter: bool,
    smart_turn: bool,
}

impl SoakConfig {
    fn from_env() -> Self {
        SoakConfig {
            filter: flag("QUORUM_SOAK_FILTER"),
            smart_turn: flag("QUORUM_SOAK_SMART_TURN"),
        }
    }

    fn label(&self) -> String {
        format!(
            "filter {} smart_turn {}",
            on_off(self.filter),
            on_off(self.smart_turn)
        )
    }
}

/// An `on`/`off` environment flag, `off` when unset.
fn flag(name: &str) -> bool {
    match std::env::var(name).as_deref() {
        Ok("on") => true,
        Ok("off") | Err(_) => false,
        Ok(other) => panic!("{name} must be on or off, not {other:?}"),
    }
}

fn on_off(on: bool) -> &'static str {
    if on {
        "on"
    } else {
        "off"
    }
}

/// Where the ONNX Runtime library and the smart-turn model are, as
/// `scripts/fetch-smart-turn.sh` stages them. The standalone harness (`scripts/spike-b/harness`,
/// whose manifest directory is not the app crate's) points `QUORUM_SOAK_SMART_TURN_DIR` at the
/// repository's copy.
fn smart_turn_paths() -> ModelPaths {
    match std::env::var("QUORUM_SOAK_SMART_TURN_DIR") {
        Ok(dir) => ModelPaths::staged(std::path::Path::new(&dir)),
        Err(_) => ModelPaths::staged(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("smart-turn")),
    }
}

/// One channel's audio for the soak. When its environment variable names a raw s16le 16 kHz
/// mono file — the TTS speech `scripts/resource-soak/make-audio.py` builds — that is the
/// source: Silero keeps real TTS speech, so the filter-on configurations send audio rather
/// than digital silence and the early-turn gate fires through the filter, which is what the
/// smart-turn stretch's cost rests on. Otherwise the source is the in-code formant generator
/// below, which is speech-shaped to the gate (bursts well over its 500 RMS floor, pauses over
/// its 100 ms early window) but rejected by Silero — right for the plumbing tests, which need
/// no downloads, and never quiet as a measurement: `capture_soak` asserts a hint floor, so a
/// smart-turn run on the wrong source fails instead of recording an idle scorer.
struct ChannelAudio {
    /// The channel's PCM, a stretch the feed wraps around.
    pcm: Vec<i16>,
    /// Where the next feed step reads.
    at: usize,
}

impl ChannelAudio {
    /// `env_var` names the raw PCM file when it is set; the seed and offset build the in-code
    /// generator when it is not.
    fn from_env(env_var: &str, seed: u32, offset_ms: usize) -> Self {
        let pcm = match std::env::var(env_var) {
            Ok(path) => read_pcm(&path),
            Err(_) => synthetic_speech(seed, offset_ms),
        };
        ChannelAudio { pcm, at: 0 }
    }

    /// The in-code generator, for the plumbing tests.
    fn synthetic(seed: u32, offset_ms: usize) -> Self {
        ChannelAudio {
            pcm: synthetic_speech(seed, offset_ms),
            at: 0,
        }
    }

    /// The next `STEP_MS` of PCM, wrapping around the stretch.
    fn step(&mut self) -> Vec<u8> {
        let len = self.pcm.len();
        let mut out = Vec::with_capacity(STEP_SAMPLES * 2);
        for _ in 0..STEP_SAMPLES {
            out.extend_from_slice(&self.pcm[self.at].to_le_bytes());
            self.at = (self.at + 1) % len;
        }
        out
    }
}

/// Reads raw s16le mono 16 kHz PCM, the format the helpers emit and the soak feeds.
fn read_pcm(path: &str) -> Vec<i16> {
    let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| i16::from_le_bytes(*c))
        .collect()
}

/// Builds `SPEECH_SECS` of in-code synthetic speech: a glottal pulse train — a harmonic stack
/// with drifting intonation, shaped by vowel formants — gated into syllables during bursts,
/// over a low noise floor in the pauses. Speech-shaped to the early-turn gate (see
/// [`ChannelAudio`]) but rejected by Silero, whose model wants real speech; the measurement
/// runs on TTS audio instead. The two channels take different seeds and cycle offsets so they
/// are independent and never pause together. Seeded, so a run is reproducible and every
/// configuration processes the same audio; precomputed, so synthesizing it costs a measurement
/// window nothing.
fn synthetic_speech(seed: u32, offset_ms: usize) -> Vec<i16> {
    // A per-harmonic phase, seeded, so the two channels are independent.
    let mut phase_seed = seed;
    let mut phases: Vec<f32> = (0..40)
        .map(|_| {
            phase_seed = phase_seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (phase_seed >> 8) as f32 / 16_777_216.0 * std::f32::consts::TAU
        })
        .collect();
    let mut noise_seed = seed ^ 0x9e37_79b9;
    let mut noise = || {
        noise_seed = noise_seed.wrapping_mul(1664525).wrapping_add(1013904223);
        ((noise_seed >> 16) as f32 / 32768.0) - 1.0
    };
    // The syllable envelope, smoothed one-pole so bursts have no clicks.
    let mut envelope = 0.0f32;
    // The harmonic stack and the pause floor, kept apart until the stack is normalized to the
    // speech peak: the stack's absolute level depends on the harmonic count, and the pause
    // floor must stay a small fixed amplitude beside the scaled speech, not beside the raw
    // stack (whose peak is a few units — normalizing the mix would amplify the pauses and
    // bury the speech).
    let mut stack = Vec::with_capacity(SPEECH_SECS * SECOND_SAMPLES);
    let mut floor = Vec::with_capacity(SPEECH_SECS * SECOND_SAMPLES);
    let mut loudest = 0.0f32;
    for i in 0..SPEECH_SECS * SECOND_SAMPLES {
        let t = i as f32 / SAMPLE_RATE_HZ as f32;
        let at_ms = offset_ms + i * 1000 / SAMPLE_RATE_HZ;
        let in_cycle = at_ms % CYCLE_MS;
        let speech = in_cycle < CYCLE_MS - 1200;
        let voiced = speech && in_cycle % SYLLABLE_MS < VOICED_MS;
        let target = voiced as u8 as f32;
        envelope += (target - envelope) * 0.02;
        let pitch =
            PITCH_HZ + PITCH_DRIFT_HZ * (std::f32::consts::TAU * 0.9 * t + seed as f32).sin();
        let mut harmonic = envelope * noise() * 0.05;
        for (phase, harmonic_index) in phases.iter_mut().zip(1..) {
            let frequency = pitch * harmonic_index as f32;
            if frequency >= 4000.0 {
                break;
            }
            let gain: f32 = FORMANTS
                .iter()
                .map(|&(f, bandwidth)| 1.0 / (1.0 + ((frequency - f) / bandwidth).powi(2)))
                .sum();
            harmonic += envelope * gain * phase.sin();
            *phase += std::f32::consts::TAU * frequency / SAMPLE_RATE_HZ as f32;
            if *phase >= std::f32::consts::TAU {
                *phase -= std::f32::consts::TAU;
            }
        }
        loudest = loudest.max(harmonic.abs());
        stack.push(harmonic);
        floor.push((1.0 - envelope) * noise() * PAUSE_PEAK);
    }
    let scale = SPEECH_PEAK / loudest.max(1.0);
    stack
        .iter()
        .zip(&floor)
        .map(|(&harmonic, &pause)| (harmonic * scale + pause) as i16)
        .collect()
}

/// One speech/pause cycle: 2.8 s of speech, then 1.2 s of pause, so a channel hands the
/// trailing 8 s to the scorer once per cycle.
const CYCLE_MS: usize = 4000;
/// Speech within a burst is gated into syllables — 140 ms voiced, 40 ms breath — so the
/// models see on/off structure; the 40 ms gaps stay under the 100 ms early window, so a burst
/// is one utterance to the gate.
const SYLLABLE_MS: usize = 180;
const VOICED_MS: usize = 140;
/// How many seconds of audio the in-code generator builds and the feed wraps.
const SPEECH_SECS: usize = 20;
/// The speech's peak amplitude (RMS about 4000, well over the gate's 500) and the pauses'
/// noise floor (RMS under 50, below the echo suppressor's 100 floor and the gate's 500).
const SPEECH_PEAK: f32 = 12_000.0;
const PAUSE_PEAK: f32 = 80.0;
/// The glottal pulse train's base pitch, in Hz, and the depth of its intonation drift.
const PITCH_HZ: f32 = 115.0;
const PITCH_DRIFT_HZ: f32 = 12.0;
/// Vowel formants the harmonic stack is shaped with, as (frequency, bandwidth) pairs.
const FORMANTS: [(f32, f32); 3] = [(550.0, 90.0), (1650.0, 110.0), (2600.0, 170.0)];

/// The capture session's reader-thread state for the soak: exactly the pieces of
/// `spawn_reader` that need no running app and no hive, wired the same way.
struct SoakPath {
    suppressor: EchoSuppressor,
    filters: HashMap<Channel, CaptureFilter>,
    early: Option<turn::EarlyTurn>,
    chunkers: HashMap<Channel, Chunker>,
    /// Bytes pushed in and let through, per channel: the reader's invariant is that the stage
    /// never drops audio, so the two must match at end of stream.
    bytes_in: HashMap<Channel, usize>,
    bytes_out: HashMap<Channel, usize>,
    chunks: usize,
}

impl SoakPath {
    fn new(filter: FilterConfig, early: Option<turn::EarlyTurn>) -> Self {
        SoakPath {
            suppressor: EchoSuppressor::new(filter.enabled),
            // One filter per channel, as the reader builds them: Silero keeps streaming state,
            // and only the mic is denoised.
            filters: HashMap::from([
                (Channel::Mic, CaptureFilter::new(true, filter)),
                (Channel::Call, CaptureFilter::new(false, filter)),
            ]),
            early,
            chunkers: HashMap::new(),
            bytes_in: HashMap::new(),
            bytes_out: HashMap::new(),
            chunks: 0,
        }
    }

    /// One helper frame, exactly as the reader thread processes it: the echo suppressor first
    /// (on the raw frame), then each frame it lets through the channel's filter, the
    /// early-turn gate (on the same filtered bytes the chunker gets) and the chunker.
    fn push(&mut self, channel: Channel, pcm: &[u8]) {
        *self.bytes_in.entry(channel).or_default() += pcm.len();
        for (channel, pcm) in self.suppressor.push(channel, pcm) {
            self.frame(channel, pcm);
        }
    }

    fn frame(&mut self, channel: Channel, pcm: Vec<u8>) {
        let filtered = match self.filters.get_mut(&channel) {
            Some(f) => f.process(&pcm),
            None => pcm,
        };
        if let Some(early) = self.early.as_mut() {
            early.push(channel, &filtered);
        }
        self.chunks += self
            .chunkers
            .entry(channel)
            .or_default()
            .push(&filtered)
            .len();
        *self.bytes_out.entry(channel).or_default() += filtered.len();
    }

    /// End of stream, the reader's order: the suppressor's held windows go through the same
    /// per-frame loop, then each filter's tail is flushed into the chunkers.
    fn finish(&mut self) {
        for (channel, pcm) in self.suppressor.flush() {
            self.frame(channel, pcm);
        }
        for (channel, mut filter) in std::mem::take(&mut self.filters) {
            let rest = filter.flush();
            if rest.is_empty() {
                continue;
            }
            self.chunks += self.chunkers.entry(channel).or_default().push(&rest).len();
            *self.bytes_out.entry(channel).or_default() += rest.len();
        }
    }
}

/// Smart-turn's worker: `spawn_turn`'s loop minus the app and the report to the hive — load
/// the model, then score every pause the gate hands over at the session's threshold. Returns
/// the pauses scored and the ones reported complete, so a caller can tell a measured window
/// from an idle one.
fn scorer(rx: mpsc::Receiver<turn::TurnHint>, ready: mpsc::Sender<()>) -> (usize, usize) {
    let mut model = SmartTurn::load(&smart_turn_paths())
        .unwrap_or_else(|e| panic!("loading smart-turn for the soak: {e}"));
    let threshold = turn::complete_threshold();
    ready.send(()).expect("the soak waits for the model");
    let mut scored = 0usize;
    let mut complete = 0usize;
    for hint in rx {
        match model.probability(&hint.audio) {
            Ok(p) if p >= threshold => complete += 1,
            Ok(_) => {}
            // A scoring error would silently under-measure the configuration, so the soak
            // fails instead of recording a number it cannot stand behind.
            Err(e) => panic!("scoring a pause: {e}"),
        }
        scored += 1;
        eprintln!("SCORECARD turn_hint {scored} scored");
    }
    eprintln!("SCORECARD turn_hints {scored} reported_complete {complete}");
    (scored, complete)
}

#[test]
#[ignore = "the #185 resource soak; run by scripts/resource-soak/measure.sh"]
fn capture_soak() {
    let config = SoakConfig::from_env();
    let window = std::env::var("QUORUM_SOAK_SECS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(600);
    let tts = std::env::var("QUORUM_SOAK_AUDIO_CALL").is_ok()
        && std::env::var("QUORUM_SOAK_AUDIO_MIC").is_ok();
    eprintln!("SCORECARD configuration {}", config.label());
    eprintln!("SCORECARD window_seconds {window}");
    eprintln!(
        "SCORECARD audio_source {}",
        if tts {
            "tts files"
        } else {
            "in-code formant (the plumbing source)"
        }
    );

    // The early-turn hook and its worker, as a session with smart-turn on and audio upload
    // builds them (the soak runs the audio route; #540 keeps the hook off in
    // local-transcription sessions); the model loads before the window starts, so the
    // measurement does not include it.
    let (turn_tx, turn_rx) = mpsc::sync_channel(turn::QUEUE);
    let early = turn::hook(config.smart_turn, false, turn_tx);
    let scorer_thread = config.smart_turn.then(|| {
        let (ready_tx, ready_rx) = mpsc::channel();
        let handle = thread::spawn(move || scorer(turn_rx, ready_tx));
        ready_rx
            .recv()
            .expect("the smart-turn model must load before the window starts");
        handle
    });

    let filter = FilterConfig::from_settings(config.filter, DEFAULT_VAD_THRESHOLD);
    if filter.enabled {
        // A filter whose model cannot load fails open and scores as off; the soak must not.
        let probe = CaptureFilter::new(false, filter);
        assert!(
            probe.vad_active(),
            "Silero did not load, so the filter would fail open and measure as off"
        );
    }
    let mut path = SoakPath::new(filter, early);
    let mut call = ChannelAudio::from_env("QUORUM_SOAK_AUDIO_CALL", 0x5eed_c0de, 0);
    let mut mic = ChannelAudio::from_env("QUORUM_SOAK_AUDIO_MIC", 0x5eed_1dea, CYCLE_MS / 2);
    let started = Instant::now();
    let mut seconds = 0u64;
    while started.elapsed() < Duration::from_secs(window) {
        // One second of two-channel audio, then pace to the wall clock.
        for _ in 0..(1000 / STEP_MS) {
            path.push(Channel::Call, &call.step());
            path.push(Channel::Mic, &mic.step());
        }
        seconds += 1;
        let target = started + Duration::from_secs(seconds);
        let now = Instant::now();
        if target > now {
            thread::sleep(target - now);
        }
    }
    path.finish();
    for channel in [Channel::Call, Channel::Mic] {
        let sent = path.bytes_in[&channel];
        let got = path.bytes_out[&channel];
        assert_eq!(sent, got, "{channel:?}: the stage must never drop audio");
    }
    eprintln!(
        "SCORECARD audio_seconds {seconds} chunks {} ({} s per channel)",
        path.chunks, seconds
    );
    // Dropping the path drops the hook's hint sender, which ends the worker's loop.
    drop(path);
    if let Some(handle) = scorer_thread {
        let (scored, _) = handle.join().expect("the smart-turn worker");
        // The TTS speech pauses roughly once per 2 s per channel (phrase ends and the commas
        // inside them), so a window holds several times this floor; the in-code source is
        // rejected by Silero and fires no hints through the filter, so the floor is what
        // catches a run on the wrong source before it records a number.
        assert!(
            scored >= window as usize / 8,
            "the gate must keep firing through the window ({scored} hints), or the soak's \
             smart-turn stretch measures a worker that went idle — was the run given the TTS \
             audio (QUORUM_SOAK_AUDIO_CALL / QUORUM_SOAK_AUDIO_MIC)?"
        );
    }
}

/// The synthetic audio keeps the reader's invariants in every configuration — every byte in
/// comes back out per channel, and the audio chunks at one second — and, with the gate on and
/// the filter off, its pauses hand windows to the scorer at the rate the soak's smart-turn
/// cost rests on. "Every configuration" spans the filter and smart-turn toggles only: the
/// hook below passes `transcribe_locally` as `false` because the soak runs the audio route,
/// the only route that arms the hook at all (#540).
fn assert_capture_invariants(filter: bool, smart_turn: bool) {
    let (tx, rx) = mpsc::sync_channel(turn::QUEUE);
    let early = turn::hook(smart_turn, false, tx);
    let mut path = SoakPath::new(
        FilterConfig::from_settings(filter, DEFAULT_VAD_THRESHOLD),
        early,
    );
    let mut call = ChannelAudio::synthetic(0x5eed_c0de, 0);
    let mut mic = ChannelAudio::synthetic(0x5eed_1dea, CYCLE_MS / 2);
    for _ in 0..10 * (1000 / STEP_MS) {
        path.push(Channel::Call, &call.step());
        path.push(Channel::Mic, &mic.step());
    }
    let mut hints = 0usize;
    while rx.try_recv().is_ok() {
        hints += 1;
    }
    path.finish();
    for channel in [Channel::Call, Channel::Mic] {
        // Ten seconds per channel: 320,000 bytes in, 320,000 out, ten chunks.
        assert_eq!(path.bytes_in[&channel], 10 * SECOND_SAMPLES * 2);
        assert_eq!(path.bytes_out[&channel], path.bytes_in[&channel]);
    }
    assert_eq!(path.chunks, 20, "ten one-second chunks per channel");
    if smart_turn && !filter {
        // On the in-code source the gate fires only with the filter off: Silero
        // rejects the formant speech, so a filter-on run sends it as digital silence
        // and the gate stays quiet. That is why the measurement itself runs on TTS
        // audio through the filter, where `capture_soak` asserts the hint floor.
        assert!(
            hints >= 2,
            "the gate must fire on the raw synthetic speech (got {hints} hints in 10 s)"
        );
    }
}

#[test]
fn every_configuration_keeps_the_capture_invariants_plain() {
    assert_capture_invariants(false, false);
}

#[test]
fn every_configuration_keeps_the_capture_invariants_smart_turn_only() {
    assert_capture_invariants(false, true);
}

#[test]
fn every_configuration_keeps_the_capture_invariants_filter_only() {
    assert_capture_invariants(true, false);
}

#[test]
fn every_configuration_keeps_the_capture_invariants_filter_and_smart_turn() {
    assert_capture_invariants(true, true);
}

/// The smart-turn configuration really scores: the gate's pauses reach the worker and the
/// model answers, so the soak's third configuration measures inference and not an idle worker.
/// Runs with the filter off, on the in-code source — the plumbing combination CI can build
/// with no downloads (Silero rejects that source, and with the filter off the gate sees it
/// raw); the measurement itself runs on TTS audio through the filter and asserts its hint
/// floor in `capture_soak`. Needs the staged model (`scripts/fetch-smart-turn.sh`), as the
/// smart-turn parity tests do.
#[test]
fn the_smart_turn_configuration_scores_pauses() {
    let (tx, rx) = mpsc::sync_channel(turn::QUEUE);
    let early = turn::hook(true, false, tx);
    let (ready_tx, ready_rx) = mpsc::channel();
    let worker = thread::spawn(move || scorer(rx, ready_tx));
    ready_rx
        .recv()
        .expect("the staged model (scripts/fetch-smart-turn.sh) must load");
    let mut path = SoakPath::new(
        FilterConfig::from_settings(false, DEFAULT_VAD_THRESHOLD),
        early,
    );
    let mut call = ChannelAudio::synthetic(0x5eed_c0de, 0);
    let mut mic = ChannelAudio::synthetic(0x5eed_1dea, CYCLE_MS / 2);
    for _ in 0..10 * (1000 / STEP_MS) {
        path.push(Channel::Call, &call.step());
        path.push(Channel::Mic, &mic.step());
    }
    path.finish();
    drop(path);
    let (scored, _) = worker.join().expect("the smart-turn worker");
    assert!(
        scored >= 2,
        "the model must have scored the pauses (got {scored} in 10 s), or the soak's \
         smart-turn stretch measures an idle worker"
    );
}
