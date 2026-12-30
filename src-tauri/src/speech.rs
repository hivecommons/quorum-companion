//! Betty's spoken replies: clips the hive hands over in `speech` (quorum docs/contract.md,
//! "Companion audio") are played by the capture helper's `play DEVICE_ID` mode into the output
//! device the person chose (their virtual microphone), one at a time in arrival order, and each is
//! reported back as played or failed so the hive falls back to chat for every clip not played.
//!
//! Speech is off by default and opt-in per meeting: the tick in the consent prompt is never
//! stored, and a meeting is started with `speech_allowed: true` only when the tick is on and a
//! device is chosen. The companion never installs an audio driver and never plays a clip on the
//! default output.

use std::collections::HashSet;
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// Reason reported for a clip that arrives in a meeting started without the tick.
pub const NOT_ALLOWED: &str = "speech_not_allowed";
/// Reason reported for a clip that arrives with no output device chosen.
pub const NO_DEVICE: &str = "no_output_device";
/// Reason reported for a clip whose audio is not valid base64.
pub const BAD_AUDIO: &str = "unreadable_audio";
/// Reason reported when the helper does not finish in time.
pub const TIMED_OUT: &str = "playback_timed_out";
/// Reason reported for a clip cut short (or never started) because the person pressed Stop.
pub const STOPPED: &str = "stopped";
/// Reason reported for a clip the companion's own barge-in trigger (barge.rs) cut short because
/// someone talked over Betty: the hive did not settle this one itself, so it is reported failed
/// — the same shape as [`STOPPED`] — and the hive falls back to chat for the line.
pub const BARGED_IN: &str = "barge_in";
/// Internal outcome of a clip the hive cancelled (barge-in); it is never reported to the hive.
pub const CANCELLED: &str = "cancelled";
/// Reason reported for a clip whose `duration_ms` is past `MAX_CLIP` or gives no usable deadline.
pub const BAD_DURATION: &str = "unplayable_duration";
/// Quorum keeps a reason to its first 200 characters.
pub const MAX_REASON_CHARS: usize = 200;
/// How long past the clip's own length the helper may take before it is stopped.
const PLAY_GRACE: Duration = Duration::from_secs(10);
const PLAY_POLL: Duration = Duration::from_millis(50);
/// The longest clip played. A spoken reply is a sentence or two; anything near this is a broken
/// `duration_ms`, and a deadline that far out would hold the speaker for every later clip.
const MAX_CLIP: Duration = Duration::from_secs(60 * 60);

/// Read `QUORUM_BARGE_IN` (default false) the way quorum does: 1, true, yes or on.
pub fn barge_in_enabled() -> bool {
    parse_barge_in(std::env::var("QUORUM_BARGE_IN").ok().as_deref())
}

/// Whether a `QUORUM_BARGE_IN` value turns barge-in on. Anything else, including unset, is off.
pub fn parse_barge_in(value: Option<&str>) -> bool {
    matches!(
        value.map(str::trim),
        Some(v) if v.eq_ignore_ascii_case("1")
            || v.eq_ignore_ascii_case("true")
            || v.eq_ignore_ascii_case("yes")
            || v.eq_ignore_ascii_case("on")
    )
}

/// Which clips are waiting or playing, so a `cancel_speech` from the hive can stop the right one
/// — and so the companion's own barge-in trigger (barge.rs) can stop the one that is playing. A
/// clip is known from the moment it is queued until it finishes; an id that is not known (it
/// already finished, or never arrived) is ignored. Off unless `QUORUM_BARGE_IN` is set on the
/// companion: the companion's own trigger runs on that flag alone, and quorum's flag only gates
/// whether quorum sends `cancel_speech`, which the trigger neither needs nor reads.
#[derive(Default)]
pub struct Barge {
    enabled: bool,
    state: Mutex<BargeState>,
}

#[derive(Default)]
struct BargeState {
    known: HashSet<u64>,
    cancelled: HashSet<u64>,
    /// The clips this companion's own trigger stopped (barge.rs), so the speaker can tell them
    /// from the hive's cancels and report them failed with [`BARGED_IN`].
    interrupted: HashSet<u64>,
    playing: Option<u64>,
    abort: Arc<AtomicBool>,
}

impl Barge {
    pub fn new(enabled: bool) -> Barge {
        Barge {
            enabled,
            state: Mutex::new(BargeState::default()),
        }
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// Notes a clip as queued for the speaker.
    pub fn queued(&self, id: u64) {
        if let Ok(mut s) = self.state.lock() {
            s.known.insert(id);
        }
    }

    /// Cancels clip `id`: a playing clip is stopped, a queued one is dropped when its turn
    /// comes, an unknown or finished one is ignored. True when something was cancelled.
    pub fn cancel(&self, id: u64) -> bool {
        if !self.enabled() {
            return false;
        }
        let Ok(mut s) = self.state.lock() else {
            return false;
        };
        if !s.known.contains(&id) {
            return false;
        }
        if s.playing == Some(id) {
            s.abort.store(true, Ordering::SeqCst);
        } else {
            s.cancelled.insert(id);
        }
        true
    }

    /// The speaker is about to play `id`: `None` when it was cancelled while queued, else the
    /// flag that turns true if it is cancelled while playing.
    pub fn begin(&self, id: u64) -> Option<Arc<AtomicBool>> {
        let mut s = self.state.lock().ok()?;
        if s.cancelled.remove(&id) {
            s.known.remove(&id);
            return None;
        }
        s.playing = Some(id);
        s.abort = Arc::new(AtomicBool::new(false));
        Some(s.abort.clone())
    }

    /// Whether a clip is playing right now (the barge-in trigger reads [`Barge::playing`]
    /// instead, to key on the clip id); kept for the tests.
    #[cfg(test)]
    pub fn speaking(&self) -> bool {
        self.playing().is_some()
    }

    /// The id of the clip playing right now. The barge-in trigger keys its confirmation on it,
    /// so a new clip always starts with a fresh run, however brief the gap before it.
    pub fn playing(&self) -> Option<u64> {
        self.state.lock().ok().and_then(|s| s.playing)
    }

    /// The companion's own barge-in trigger fired (barge.rs): someone is talking over Betty, so
    /// the clip she is playing is stopped the way a hive `cancel_speech` stops it — except that
    /// the hive did not settle this clip, so the speaker reports it failed with [`BARGED_IN`]
    /// instead of leaving it unreported. True when a playing clip was stopped. The first cause
    /// wins: a clip the hive already cancelled is not re-marked.
    pub fn interrupt(&self) -> bool {
        if !self.enabled() {
            return false;
        }
        let Ok(mut s) = self.state.lock() else {
            return false;
        };
        let Some(id) = s.playing else {
            return false;
        };
        if !s.abort.swap(true, Ordering::SeqCst) {
            s.interrupted.insert(id);
        }
        true
    }

    /// Takes the mark [`interrupt`] left on clip `id`: true when this companion stopped the clip
    /// and the speaker owes the hive a failed report for it. The speaker itself reads the mark
    /// through [`Barge::settle`]; this stays for the tests.
    #[cfg(test)]
    pub fn take_interrupted(&self, id: u64) -> bool {
        let Ok(mut s) = self.state.lock() else {
            return false;
        };
        s.interrupted.remove(&id)
    }

    /// The speaker is done with `id`; true when it was cancelled meanwhile. The speaker itself
    /// uses [`Barge::settle`]; this stays for the tests.
    #[cfg(test)]
    pub fn finish(&self, id: u64) -> bool {
        self.settle(id).cancelled
    }

    /// The speaker is done with `id`: clears it and returns, in one step under the lock, whether
    /// it was cancelled meanwhile and whether this companion's own trigger left a mark on it.
    /// Reading both together means an interrupt landing just before the clip is settled cannot
    /// be lost between two calls.
    pub fn settle(&self, id: u64) -> Settled {
        let Ok(mut s) = self.state.lock() else {
            return Settled::default();
        };
        s.known.remove(&id);
        let interrupted = s.interrupted.remove(&id);
        let was_playing = s.playing == Some(id);
        if was_playing {
            s.playing = None;
        }
        // The abort flag belongs to the clip that was playing; a second settle for the same id
        // (or one for a clip that never played) must not inherit its cancel.
        Settled {
            cancelled: was_playing && s.abort.load(Ordering::SeqCst),
            interrupted,
        }
    }
}

/// How a clip ended, as [`Barge::settle`] saw it.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Settled {
    /// The abort flag was set, by the hive's cancel or by this companion's trigger.
    pub cancelled: bool,
    /// This companion's own trigger set it (the hive did not settle the clip).
    pub interrupted: bool,
}

/// What the speaker owes the hive for a clip that ended with `outcome`.
#[derive(Debug, PartialEq, Eq)]
pub enum ClipReport {
    /// Nothing: the hive cancelled the clip itself and quorum settled it already.
    None,
    /// This companion's trigger cut the clip off: report it failed with [`BARGED_IN`].
    BargedIn,
    /// Report the outcome as it is (played, stopped, or failed).
    Outcome,
}

/// Decides the report for a clip. A trigger mark only means "barged in" when the clip was in
/// fact cut off; a clip that finished (or failed, or was stopped) in the same instant as the
/// interrupt is reported as what happened to it, so the hive never waits on a missing report.
pub fn clip_report(outcome: &Result<(), String>, settled: Settled) -> ClipReport {
    let cut_off = outcome.as_ref().err().map(String::as_str) == Some(CANCELLED);
    if cut_off && settled.interrupted {
        ClipReport::BargedIn
    } else if cut_off || (settled.cancelled && !settled.interrupted) {
        ClipReport::None
    } else {
        ClipReport::Outcome
    }
}

/// One audio output device from the helper's `outputs` mode.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Output {
    pub id: String,
    pub name: String,
    /// A best-effort hint (BlackHole, VB-CABLE, a PipeWire null sink); only sorts and labels.
    #[serde(default, rename = "virtual")]
    pub is_virtual: bool,
}

/// Parses the helper's `outputs` answer, virtual devices first. Anything that is not the
/// documented JSON array (an older helper without the mode) is no devices, not an error.
pub fn parse_outputs(stdout: &[u8]) -> Vec<Output> {
    let mut outputs: Vec<Output> = serde_json::from_slice(stdout).unwrap_or_default();
    outputs.retain(|o| !o.id.trim().is_empty());
    outputs.sort_by(|a, b| {
        b.is_virtual
            .cmp(&a.is_virtual)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    outputs
}

/// The `speech_allowed` field of the meeting start: `Some(true)` only when the person ticked
/// "Let Betty speak" and a device is chosen; otherwise left out so an older hive is unaffected.
pub fn allowed_field(tick: bool, device: &str) -> Option<bool> {
    (tick && !device.trim().is_empty()).then_some(true)
}

/// Decides whether a clip is played: the WAV bytes to play, or the reason to report it failed.
pub fn gate(allowed: bool, device: &str, audio_base64: &str) -> Result<Vec<u8>, String> {
    if !allowed {
        return Err(NOT_ALLOWED.into());
    }
    if device.trim().is_empty() {
        return Err(NO_DEVICE.into());
    }
    match decode_base64(audio_base64) {
        Some(wav) if !wav.is_empty() => Ok(wav),
        _ => Err(BAD_AUDIO.into()),
    }
}

/// Cuts a reason to what quorum keeps, on a character boundary.
pub fn clip_reason(reason: &str) -> String {
    let one_line = reason.lines().next().unwrap_or_default().trim();
    one_line.chars().take(MAX_REASON_CHARS).collect()
}

/// How often Betty's chime sounds in the test clip.
pub const TEST_CHIMES: usize = 3;
/// Silence between the chimes of the test clip, so a microphone meter shows three distinct bumps.
pub const TEST_GAP_MS: u64 = 300;
/// The format the helper's `play` mode accepts (and quorum sends): 24 kHz, mono, 16-bit PCM.
const WAV_CHANNELS: u16 = 1;
const WAV_BITS: u16 = 16;

/// The "test Betty's voice" clip (#176): her listening chime three times with a short gap, as a
/// WAV the helper's `play` mode accepts, and its length in milliseconds. The person plays it into
/// the chosen device from Settings and checks the meeting app's microphone meter (or a test call)
/// to tell a working setup from a broken one before a real call. It is rendered here, never sent
/// to the hive, and only ever played into the device the person picked.
pub fn test_clip() -> (Vec<u8>, u64) {
    let chime = crate::tone::render();
    let gap = (u64::from(crate::tone::TONE_RATE_HZ) * TEST_GAP_MS / 1000) as usize;
    let mut samples = Vec::with_capacity(TEST_CHIMES * chime.len() + (TEST_CHIMES - 1) * gap);
    for i in 0..TEST_CHIMES {
        if i > 0 {
            samples.extend(std::iter::repeat_n(0i16, gap));
        }
        samples.extend_from_slice(&chime);
    }
    let duration_ms = samples.len() as u64 * 1000 / u64::from(crate::tone::TONE_RATE_HZ);
    (wav(&samples, crate::tone::TONE_RATE_HZ), duration_ms)
}

/// A RIFF/WAVE file of mono signed 16-bit PCM samples.
fn wav(samples: &[i16], rate: u32) -> Vec<u8> {
    let block = WAV_CHANNELS * WAV_BITS / 8;
    let data_len = (samples.len() * usize::from(block)) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&WAV_CHANNELS.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * u32::from(block)).to_le_bytes());
    out.extend_from_slice(&block.to_le_bytes());
    out.extend_from_slice(&WAV_BITS.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

/// Whether a test clip may play now: only with a device chosen and never while Betty is listening
/// to a call (the test sound would go into that meeting without its "Let Betty speak" tick, and
/// could overlap her own clips). The error is the line the window shows.
pub fn test_gate(device: &str, in_call: bool) -> Result<(), String> {
    if device.trim().is_empty() {
        return Err("Choose a device in Speak through first.".into());
    }
    if in_call {
        return Err("Betty is listening to a call. Stop it before you play the test sound.".into());
    }
    Ok(())
}

/// Standard base64 (RFC 4648, with or without padding; whitespace ignored).
pub fn decode_base64(s: &str) -> Option<Vec<u8>> {
    fn value(c: u8) -> Option<u32> {
        match c {
            b'A'..=b'Z' => Some(u32::from(c - b'A')),
            b'a'..=b'z' => Some(u32::from(c - b'a') + 26),
            b'0'..=b'9' => Some(u32::from(c - b'0') + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let clean: Vec<u8> = s.bytes().filter(|c| !c.is_ascii_whitespace()).collect();
    let body = clean
        .strip_suffix(b"==")
        .or_else(|| clean.strip_suffix(b"="))
        .unwrap_or(&clean[..]);
    if body.len() % 4 == 1 || (clean.len() != body.len() && !clean.len().is_multiple_of(4)) {
        return None;
    }
    let mut out = Vec::with_capacity(body.len() * 3 / 4);
    for group in body.chunks(4) {
        let mut acc = 0u32;
        for (i, c) in group.iter().enumerate() {
            acc |= value(*c)? << (18 - 6 * i);
        }
        let bytes = acc.to_be_bytes();
        out.extend_from_slice(&bytes[1..group.len()]);
    }
    Some(out)
}

/// Runs the helper's `play` command (already given its arguments), feeds it the WAV on stdin and
/// waits until it exits, at most the clip's length plus a grace period. The WAV is written on its
/// own thread so a helper that never reads stdin cannot hold the speaker past that deadline, and
/// the helper is killed as soon as `stop` is set so no audio goes into the call after Stop. A
/// non-zero exit is the first line the helper wrote on stderr.
#[cfg(test)]
pub fn play(
    command: Command,
    wav: &[u8],
    duration_ms: u64,
    stop: &AtomicBool,
) -> Result<(), String> {
    play_cancellable(command, wav, duration_ms, stop, &AtomicBool::new(false))
}

/// Like `play`, and `cancel` (the hive's `cancel_speech` for this clip) also kills the helper at
/// once and answers `CANCELLED`.
pub fn play_cancellable(
    command: Command,
    wav: &[u8],
    duration_ms: u64,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> Result<(), String> {
    play_with_grace(command, wav, duration_ms, PLAY_GRACE, stop, cancel)
}

/// `play_cancellable` with the grace past the clip's length as a parameter, so a test can
/// exercise the give-up path without waiting out the production grace.
fn play_with_grace(
    mut command: Command,
    wav: &[u8],
    duration_ms: u64,
    grace: Duration,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> Result<(), String> {
    if stop.load(Ordering::SeqCst) {
        return Err(STOPPED.into());
    }
    // `duration_ms` comes from the hive; `Instant + Duration` panics on overflow, which would end
    // the speaker thread, so an out-of-range length is reported failed before anything starts.
    let deadline = Some(Duration::from_millis(duration_ms))
        .filter(|clip| *clip <= MAX_CLIP)
        .and_then(|clip| clip.checked_add(grace))
        .and_then(|wait| Instant::now().checked_add(wait))
        .ok_or_else(|| String::from(BAD_DURATION))?;
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| clip_reason(&format!("cannot start the capture helper: {e}")))?;
    let stderr = child.stderr.take().map(|mut err| {
        thread::spawn(move || {
            let mut text = String::new();
            let _ = err.read_to_string(&mut text);
            text
        })
    });
    if let Some(mut stdin) = child.stdin.take() {
        let wav = wav.to_vec();
        // A helper that refuses the device may exit before reading; its stderr says why. Killing
        // the helper closes the pipe, so this write ends with it.
        thread::spawn(move || {
            let _ = stdin.write_all(&wav);
        });
    }
    let status = loop {
        if stop.load(Ordering::SeqCst) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(STOPPED.into());
        }
        if cancel.load(Ordering::SeqCst) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(CANCELLED.into());
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => thread::sleep(PLAY_POLL),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(TIMED_OUT.into());
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(clip_reason(&e.to_string()));
            }
        }
    };
    if status.success() {
        return Ok(());
    }
    let said = stderr.and_then(|h| h.join().ok()).unwrap_or_default();
    let reason = clip_reason(&said);
    Err(if reason.is_empty() {
        format!("the capture helper exited with {status}")
    } else {
        reason
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outputs_list_virtual_devices_first_and_tolerate_an_older_helper() {
        let json = br#"[{"id":"spk","name":"MacBook Speakers","virtual":false},
            {"id":"bh","name":"BlackHole 2ch","virtual":true},
            {"id":"","name":"no id"},
            {"id":"hd","name":"aHDMI"}]"#;
        let got = parse_outputs(json);
        let ids: Vec<&str> = got.iter().map(|o| o.id.as_str()).collect();
        assert_eq!(ids, ["bh", "hd", "spk"]);
        assert!(got[0].is_virtual);
        assert!(parse_outputs(b"").is_empty());
        assert!(parse_outputs(b"usage: quorum-capture detect|list|capture").is_empty());
        assert!(parse_outputs(br#"{"error":"unknown mode"}"#).is_empty());
    }

    #[test]
    fn the_test_clip_is_three_chimes_in_the_format_play_accepts() {
        let (wav, duration_ms) = test_clip();
        let samples = quorum_capture_common::parse_play_wav(&wav).expect("a playable WAV");
        let chime = crate::tone::render();
        let gap = 7200; // 300 ms at 24 kHz
        assert_eq!(samples.len(), 3 * chime.len() + 2 * gap);
        assert_eq!(duration_ms, 3 * 200 + 2 * 300);
        assert_eq!(&samples[..chime.len()], &chime[..]);
        assert!(samples[chime.len()..chime.len() + gap]
            .iter()
            .all(|s| *s == 0));
        assert_eq!(&samples[samples.len() - chime.len()..], &chime[..]);
        assert_eq!(wav.len(), 44 + 2 * samples.len());
    }

    #[test]
    fn the_test_clip_needs_a_device_and_no_call_in_progress() {
        assert!(test_gate("bh", false).is_ok());
        assert!(test_gate(" ", false).is_err());
        assert!(test_gate("bh", true).is_err());
    }

    #[test]
    fn the_start_asks_for_speech_only_with_the_tick_and_a_device() {
        assert_eq!(allowed_field(true, "bh"), Some(true));
        assert_eq!(allowed_field(true, " "), None);
        assert_eq!(allowed_field(false, "bh"), None);
        assert_eq!(allowed_field(false, ""), None);
    }

    #[test]
    fn a_clip_plays_only_when_allowed_with_a_device_and_readable_audio() {
        assert_eq!(gate(true, "bh", "UklGRg=="), Ok(b"RIFF".to_vec()));
        assert_eq!(gate(false, "bh", "UklGRg=="), Err(NOT_ALLOWED.into()));
        assert_eq!(gate(true, "", "UklGRg=="), Err(NO_DEVICE.into()));
        assert_eq!(gate(true, "bh", "not base64!"), Err(BAD_AUDIO.into()));
        assert_eq!(gate(true, "bh", ""), Err(BAD_AUDIO.into()));
    }

    #[test]
    fn base64_decodes_with_and_without_padding() {
        assert_eq!(decode_base64("").unwrap(), b"");
        assert_eq!(decode_base64("Zg==").unwrap(), b"f");
        assert_eq!(decode_base64("Zm8=").unwrap(), b"fo");
        assert_eq!(decode_base64("Zm9v").unwrap(), b"foo");
        assert_eq!(decode_base64("Zm9vYg").unwrap(), b"foob");
        assert_eq!(decode_base64("Zm9v\nYmFy").unwrap(), b"foobar");
        assert_eq!(decode_base64("/+8=").unwrap(), [0xff, 0xef]);
        assert!(decode_base64("Zm9vY").is_none());
        assert!(decode_base64("Zg=").is_none());
        assert!(decode_base64("Zm-v").is_none());
    }

    #[test]
    fn reasons_are_one_line_and_at_most_200_characters() {
        assert_eq!(
            clip_reason("  no such device: bh \nmore"),
            "no such device: bh"
        );
        assert_eq!(
            clip_reason(&"é".repeat(300)).chars().count(),
            MAX_REASON_CHARS
        );
    }

    #[test]
    fn a_clip_with_an_out_of_range_duration_fails_without_starting_the_helper() {
        let go = AtomicBool::new(false);
        let never_run = || Command::new("quorum-capture-must-not-start");
        let past_max = MAX_CLIP.as_secs() * 1000 + 1;
        for duration_ms in [u64::MAX, past_max] {
            let got = play(never_run(), b"RIFF", duration_ms, &go);
            assert_eq!(got, Err(BAD_DURATION.into()), "{duration_ms}");
        }
    }

    #[cfg(unix)]
    fn sh(script: &str) -> Command {
        let mut c = Command::new("sh");
        c.args(["-c", script]);
        c
    }

    #[cfg(unix)]
    #[test]
    fn play_feeds_the_clip_and_reports_the_helpers_reason() {
        // The helper reads the whole WAV and exits 0 only when it got every byte.
        let go = AtomicBool::new(false);
        assert_eq!(play(sh("[ $(wc -c) -eq 4 ]"), b"RIFF", 0, &go), Ok(()));
        let refused = sh("cat >/dev/null; echo 'no such device: bh' >&2; exit 3");
        assert_eq!(
            play(refused, b"RIFF", 0, &go),
            Err("no such device: bh".into())
        );
        let silent = play(sh("cat >/dev/null; exit 2"), b"RIFF", 0, &go).unwrap_err();
        assert!(silent.contains("exited"), "{silent}");
    }

    #[cfg(unix)]
    #[test]
    fn a_helper_that_never_reads_stdin_still_times_out() {
        // Far more than a pipe buffer, so a blocking write would never return.
        let wav = vec![0u8; 8 * 1024 * 1024];
        let go = AtomicBool::new(false);
        let started = Instant::now();
        let grace = Duration::from_secs(1);
        let got = play_with_grace(
            sh("exec sleep 30"),
            &wav,
            0,
            grace,
            &go,
            &AtomicBool::new(false),
        );
        assert_eq!(got, Err(TIMED_OUT.into()));
        assert!(started.elapsed() < grace + Duration::from_secs(5));
    }

    #[cfg(unix)]
    #[test]
    fn stop_kills_a_clip_in_flight() {
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let presser = thread::spawn(move || {
            thread::sleep(Duration::from_millis(200));
            flag.store(true, Ordering::SeqCst);
        });
        let started = Instant::now();
        let got = play(sh("cat >/dev/null; exec sleep 30"), b"RIFF", 60_000, &stop);
        presser.join().unwrap();
        assert_eq!(got, Err(STOPPED.into()));
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(play(sh("exit 0"), b"RIFF", 0, &stop), Err(STOPPED.into()));
    }

    #[test]
    fn cancel_hits_a_queued_or_playing_clip_and_ignores_the_rest() {
        let barge = Barge::new(true);
        assert!(!barge.cancel(9), "unknown id");
        barge.queued(1);
        barge.queued(2);
        let abort = barge.begin(1).expect("clip 1 plays");
        assert!(barge.cancel(1));
        assert!(abort.load(Ordering::SeqCst));
        assert!(barge.finish(1));
        assert!(barge.cancel(2));
        assert!(barge.begin(2).is_none(), "queued clip is dropped");
        assert!(!barge.cancel(1), "finished id is ignored");
    }

    #[test]
    fn a_cancellation_leaves_a_different_clip_playing() {
        let barge = Barge::new(true);
        barge.queued(1);
        barge.queued(2);
        let abort = barge.begin(1).unwrap();
        assert!(barge.cancel(2), "clip 2 is queued");
        assert!(!abort.load(Ordering::SeqCst), "clip 1 must keep playing");
        assert!(!barge.finish(1));
        assert!(barge.begin(2).is_none());
    }

    #[test]
    fn nothing_happens_when_barge_in_is_off() {
        let barge = Barge::new(false);
        barge.queued(1);
        let abort = barge.begin(1).unwrap();
        assert!(!barge.cancel(1), "the field is ignored with the flag off");
        assert!(!abort.load(Ordering::SeqCst));
        assert!(!barge.finish(1));
    }

    #[test]
    fn the_setting_matches_quorums_values_and_defaults_off() {
        for on in ["1", "true", "TRUE", " yes ", "on"] {
            assert!(parse_barge_in(Some(on)), "{on}");
        }
        for off in ["0", "false", "no", "off", "", "banana"] {
            assert!(!parse_barge_in(Some(off)), "{off}");
        }
        assert!(!parse_barge_in(None));
        assert!(!Barge::default().enabled());
    }

    #[test]
    fn an_uncancelled_clip_plays_as_before() {
        let barge = Barge::new(true);
        barge.queued(1);
        let abort = barge.begin(1).unwrap();
        assert!(!abort.load(Ordering::SeqCst));
        assert!(!barge.finish(1));
    }

    #[test]
    fn the_companions_own_trigger_stops_the_playing_clip_and_marks_it() {
        let barge = Barge::new(true);
        assert!(!barge.speaking());
        barge.queued(1);
        let abort = barge.begin(1).unwrap();
        assert!(barge.speaking());
        assert!(barge.interrupt(), "the playing clip is stopped");
        assert!(abort.load(Ordering::SeqCst));
        assert!(
            barge.take_interrupted(1),
            "the speaker owes a failed report"
        );
        assert!(!barge.take_interrupted(1), "the mark is taken once");
        assert!(barge.finish(1));
        assert!(!barge.speaking());
    }

    #[test]
    fn the_trigger_marks_nothing_with_no_clip_playing_or_the_flag_off() {
        let barge = Barge::new(true);
        assert!(!barge.interrupt());
        barge.queued(1);
        assert!(
            !barge.interrupt(),
            "a queued clip is not stopped by the trigger"
        );
        let off = Barge::new(false);
        off.queued(2);
        let abort = off.begin(2).unwrap();
        assert!(!off.interrupt());
        assert!(!abort.load(Ordering::SeqCst));
        assert!(!off.take_interrupted(2));
    }

    #[test]
    fn the_first_cause_wins_when_both_sides_cancel_the_same_clip() {
        // The hive cancelled first: the clip stays unreported (quorum settled it), and the
        // companion's later trigger does not re-mark it.
        let barge = Barge::new(true);
        barge.queued(1);
        let abort = barge.begin(1).unwrap();
        assert!(barge.cancel(1));
        assert!(barge.interrupt());
        assert!(!barge.take_interrupted(1));
        assert!(abort.load(Ordering::SeqCst));
        assert!(barge.finish(1));

        // The companion's trigger fired first: the failed report is owed even if the hive
        // cancels the same clip a moment later.
        let barge = Barge::new(true);
        barge.queued(1);
        barge.begin(1).unwrap();
        assert!(barge.interrupt());
        assert!(barge.cancel(1));
        assert!(barge.take_interrupted(1));
        assert!(barge.finish(1));
    }

    #[test]
    fn finish_clears_a_mark_the_speaker_never_took() {
        // The trigger fired in the last instant of a clip that finished anyway: the mark must
        // not outlive the clip.
        let barge = Barge::new(true);
        barge.queued(1);
        barge.begin(1).unwrap();
        assert!(barge.interrupt());
        assert!(barge.finish(1), "aborted while playing");
        assert!(!barge.take_interrupted(1));
    }

    #[test]
    fn clip_report_covers_the_trigger_and_hive_cancel_races() {
        let cut = Err(CANCELLED.to_string());
        let trig = Settled {
            cancelled: true,
            interrupted: true,
        };
        let hive = Settled {
            cancelled: true,
            interrupted: false,
        };
        let none = Settled::default();
        // Cut off by the trigger: reported barged in.
        assert_eq!(clip_report(&cut, trig), ClipReport::BargedIn);
        // Cut off by the hive: quorum settled it.
        assert_eq!(clip_report(&cut, hive), ClipReport::None);
        // The trigger fired but the clip finished, was stopped or failed anyway: reported as is.
        assert_eq!(clip_report(&Ok(()), trig), ClipReport::Outcome);
        assert_eq!(clip_report(&Err(STOPPED.into()), trig), ClipReport::Outcome);
        assert_eq!(clip_report(&Err("boom".into()), trig), ClipReport::Outcome);
        // The hive cancelled after the clip finished: nothing owed.
        assert_eq!(clip_report(&Ok(()), hive), ClipReport::None);
        // A plain clip is reported.
        assert_eq!(clip_report(&Ok(()), none), ClipReport::Outcome);
    }

    #[test]
    fn settle_reports_cancel_and_mark_together() {
        let barge = Barge::new(true);
        barge.queued(1);
        barge.begin(1).unwrap();
        assert!(barge.interrupt());
        let both = Settled {
            cancelled: true,
            interrupted: true,
        };
        assert_eq!(barge.settle(1), both);
        assert_eq!(barge.settle(1), Settled::default());
    }

    #[cfg(unix)]
    #[test]
    fn cancel_kills_a_clip_in_flight() {
        let stop = AtomicBool::new(false);
        let cancel = std::sync::Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let presser = thread::spawn(move || {
            thread::sleep(Duration::from_millis(200));
            flag.store(true, Ordering::SeqCst);
        });
        let started = Instant::now();
        let got = play_cancellable(
            sh("cat >/dev/null; exec sleep 30"),
            b"RIFF",
            60_000,
            &stop,
            &cancel,
        );
        presser.join().unwrap();
        assert_eq!(got, Err(CANCELLED.into()));
        assert!(started.elapsed() < Duration::from_secs(5));
        // No cancel: a normal clip still plays to the end.
        let idle = AtomicBool::new(false);
        let ok = play_cancellable(sh("[ $(wc -c) -eq 4 ]"), b"RIFF", 0, &stop, &idle);
        assert_eq!(ok, Ok(()));
    }
}
