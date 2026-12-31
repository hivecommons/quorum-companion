//! The capture session: everything that runs between the person's consent and Stop. A start
//! opens the companion meeting on the hive and runs the helper's `capture` mode; the reader,
//! sender, smart-turn, speaker and replies threads share state only through [`Session`] and the
//! session's stop flag. Stopping (or the hive ending the meeting, or the helper stopping on its
//! own) ends the helper and, when asked, the meeting on the hive — through the client that
//! started it (#451), with an end request that cannot reach the hive retried in the background
//! for the outage hold (#368). The Tauri commands that drive it live in main.rs.

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter, Manager};

use crate::app::{
    client, config_dir, fault, helper_command, hive_fault, record_fault, record_fault_of_capture,
    resource_dir, spawn_helper, AppState, SessionView,
};
use crate::audio::{self, Channel, Chunker};
use crate::barge::Gate;
use crate::diagnostics::{self, Component, Kind};
use crate::hive::{Hive, HiveError, Speech, StartRequest};
use crate::parakeet::{self, TextSegment};
use crate::{denoise, echo, menubar, settings, smart_turn, speech, tone, turn};

/// What to check when the helper stops on its own.
#[cfg(target_os = "macos")]
pub(crate) const CAPTURE_STOPPED: &str =
    "the capture stopped (check Screen & System Audio Recording in System Settings)";
#[cfg(windows)]
pub(crate) const CAPTURE_STOPPED: &str =
    "the capture stopped (the meeting app quit, or Windows refused process loopback)";
#[cfg(not(any(target_os = "macos", windows)))]
pub(crate) const CAPTURE_STOPPED: &str = "the capture stopped";
/// Chunks waiting to be sent; at one second each this is two minutes of audio per channel.
const SEND_QUEUE: usize = 240;
const RETRY_DELAY: Duration = Duration::from_millis(750);
/// How long the sender holds the oldest unsent chunk through a network outage, retrying it every
/// [`RETRY_DELAY`], before the outage's audio is given up (#266). The capture keeps queueing
/// behind it meanwhile ([`SEND_QUEUE`]), and once the hive is back the backlog is sent in order,
/// so a dropout shorter than this loses nothing.
const OUTAGE_HOLD: Duration = Duration::from_secs(120);
/// Shown once per network outage, when the first send cannot reach the hive (#266).
const NETWORK_HELD: &str = "cannot reach the hive; audio is held and sent in order when it is back";
const REPLIES_POLL: Duration = Duration::from_secs(2);
/// The prefix the capture helpers put on their stderr log lines; other stderr lines (such as the
/// `capturing` JSON event) are not meant for the person.
const HELPER_LOG_PREFIX: &str = "quorum-capture: ";
/// How long the reader waits for the helper's last log line once its stdout has closed.
const LAST_LOG_WAIT: Duration = Duration::from_secs(1);
const VAD_UNAVAILABLE: &str =
    "speech detection is unavailable; audio is sent without the speech filter";
/// Shown once when the barge-in trigger's Silero model cannot load, so the person knows a person
/// talking over Betty will not stop her clip (#154).
const BARGE_IN_UNAVAILABLE: &str =
    "barge-in is unavailable; a person talking over Betty does not stop her clip";
const QUEUE_FULL: &str = "the hive is not keeping up; some audio was dropped";
/// Shown once per session when an utterance could not be transcribed on this computer.
const UTTERANCE_DROPPED: &str =
    "local transcription failed; some speech is missing from the record";
/// Shown once when smart-turn cannot load, so the person knows turns end at the usual pause.
const SMART_TURN_UNAVAILABLE: &str = "smart-turn is unavailable; turns end at the usual pause";
/// Recorded once per session when the hive predates the turn signal, so support can tell an old
/// hive from smart-turn simply being off (#168); the window stays quiet either way (#101).
const TURN_SIGNAL_UNSUPPORTED: &str =
    "the hive predates the turn signal; it is not sent again this meeting";
/// Recorded after any other failed turn report, which ends the turn worker: the failure's own line
/// names the error, this one the stop, which the runbooks decode (#616).
const TURN_SIGNAL_STOPPED: &str =
    "the turn signal stopped for this meeting after a failed report; turns end at the usual pause";
/// Recorded once per session when, with local transcription on, the hive takes no text segments:
/// it predates them or its quorum runs them off (`QUORUM_COMPANION_TEXT_SEGMENTS`), which answer
/// the same 404 (#168). The per-segment warning the window already shows is unchanged.
const TEXT_SEGMENTS_UNSUPPORTED: &str =
    "the hive takes no text segments (it predates them, or its quorum has QUORUM_COMPANION_TEXT_SEGMENTS off); it cannot take local transcription";

pub(crate) struct Session {
    pub(crate) meeting_id: String,
    pub(crate) app: String,
    /// The client that started the meeting, so the end request goes to the hive that holds it
    /// with the token the start already read (#451): rebuilding one at the end would read the
    /// settings and the credential store as they are then, and a keyring that locked during a
    /// long meeting made the end a silent no-op while a hive URL changed in Settings sent it to
    /// a hive that never held the meeting.
    hive: Arc<Hive>,
    stop: Arc<AtomicBool>,
    helper: Child,
    /// Held open while capturing; the helper exits when it closes.
    helper_stdin: Option<ChildStdin>,
    /// This capture's diagnostics ordinal, so its stop clears only its own (#518) and its
    /// end-meeting lines stay attributed to it past the stop (#588).
    capture: u32,
}

/// Holds the start slot; releases it when dropped, on every exit from a start.
pub(crate) struct StartGuard(Arc<AtomicBool>);

impl Drop for StartGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// Claims the start slot, or `None` when another start is already in flight.
pub(crate) fn reserve_start(starting: &Arc<AtomicBool>) -> Option<StartGuard> {
    starting
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .ok()
        .map(|_| StartGuard(starting.clone()))
}

/// What leaves the computer for one captured frame: an audio chunk (today's pipeline) or, with
/// local transcription on, a text segment the companion transcribed itself.
#[derive(Debug, PartialEq)]
enum Outbound {
    Audio(Channel, Vec<u8>),
    Text(TextSegment),
}

/// How a local-transcription model failure at start is recorded (#425): the same capture
/// component and internal kind as the mid-capture pipeline failure below (operation
/// `local transcription`), under its own operation, so support can tell a model that could not
/// be fetched or loaded before the meeting from a pipeline that could not start after it. The
/// window keeps the raw error; the record sanitizes it, so a download URL in it cannot reach
/// the log.
fn local_model_fault() -> (Component, Kind, &'static str) {
    (Component::Capture, Kind::Internal, "local model")
}

pub(crate) fn start_blocking(
    app: AppHandle,
    bundle_id: String,
    app_name: String,
    title: String,
    consent_version: String,
    speech_tick: bool,
) -> Result<SessionView, String> {
    let hive = Arc::new(client(&app)?);
    let saved = settings::load(&config_dir(&app)?).settings;
    let speech_allowed = speech::allowed_field(speech_tick, &saved.speech_device);
    // Local transcription (spike B, off by default): the model is fetched and loaded before the
    // meeting starts, so a person who cannot use it knows at once and no meeting is left open.
    // Nothing is captured yet, so this cannot send anything anywhere.
    let local = saved.transcribe_locally.then(|| {
        let data = app.path().app_data_dir().map_err(|e| e.to_string())?;
        let resource = resource_dir(&app)?;
        let paths = parakeet::Paths::new(&data, &resource);
        let progress_app = app.clone();
        let engine = parakeet::prepare(&paths, |p| {
            let _ = progress_app.emit("parakeet-download", p.percent);
        })?;
        Ok::<parakeet::Engine, String>(engine)
    });
    let local = match local {
        Some(Ok(engine)) => Some(engine),
        // #425: the window shows the raw error and the start ends here, but the log is the only
        // after-the-fact trail, so the failure is recorded like every other start fault.
        Some(Err(e)) => {
            let (component, kind, operation) = local_model_fault();
            fault(&app, component, kind, operation, &e);
            return Err(e);
        }
        None => None,
    };
    let meeting = match hive.start(&StartRequest {
        title: &title,
        app: &app_name,
        host_name: &saved.host_name,
        consent_version: &consent_version,
        consent_attested: true,
        speech_allowed,
    }) {
        Ok(meeting) => meeting,
        Err(e) => {
            let (kind, status, error) = hive_fault(&e);
            record_fault(
                &app,
                Component::Send,
                kind,
                "start meeting",
                &error,
                0,
                status,
            );
            return Err(e.to_string());
        }
    };
    let mut helper = match spawn_helper(&["capture", &bundle_id], Stdio::piped()) {
        Ok(h) => h,
        Err(e) => {
            fault(&app, Component::Capture, Kind::Capture, "start helper", &e);
            // The meeting is already open on the hive: an end that fails is recorded and
            // retried like any other, never discarded. The start client ends it (#451). No
            // capture ever began, so the trail carries no ordinal however late it is written.
            end_meeting(&app, hive, &meeting.id, None);
            return Err(e);
        }
    };
    let stdout = helper.stdout.take().ok_or("capture helper has no stdout")?;
    let stdin = helper.stdin.take();
    let stderr = helper.stderr.take();
    let stop = Arc::new(AtomicBool::new(false));

    // The session is stored before any worker thread starts: stop_session does nothing without
    // a stored session, so a thread that ends the capture at once would otherwise be ignored
    // (#444). Nothing below may return early, which would leave the stored session behind.
    let view = SessionView {
        meeting_id: meeting.id.clone(),
        app: app_name.clone(),
    };
    let state = app.state::<AppState>();
    let mut slot = state.session.lock().map_err(|e| e.to_string())?;
    let capture = diagnostics::begin_capture();
    *slot = Some(Session {
        meeting_id: meeting.id.clone(),
        app: app_name,
        hive: hive.clone(),
        stop: stop.clone(),
        helper,
        helper_stdin: stdin,
        capture,
    });
    drop(slot);
    let _pin = diagnostics::pin_capture(capture); // every worker below inherits it (#612)
    let last_log = stderr.map(|e| spawn_helper_log(app.clone(), e));
    // #270: the menu-bar dot is the "Betty is listening" indicator when the menu-bar-only mode
    // is on, so it goes red here, for the whole capture, on every path that stores a session.
    menubar::set_listening(&app, true);
    let _ = app.emit("session-started", view.clone());

    // The early end-of-turn hook (turn.rs), only when the person turned smart-turn on and the
    // session uploads audio: with local transcription on, the hint's seq would name audio
    // chunks never sent (#540). The consented scorecard on quorum-companion#148 governs
    // enabling it; the worker loads the model on its own thread, so a slow or failed load
    // never delays the capture, and the audio path is the same either way.
    let (turn_tx, turn_rx) = mpsc::sync_channel(turn::QUEUE);
    let early_turn = turn::hook(saved.smart_turn, saved.transcribe_locally, turn_tx);
    if early_turn.is_some() {
        spawn_turn(
            app.clone(),
            hive.clone(),
            meeting.id.clone(),
            app.path().resource_dir().map_err(|e| e.to_string()),
            turn_rx,
            stop.clone(),
        );
    }
    // The clip ledger both barge-in paths share: the hive's `cancel_speech` (the replies poll
    // below) and the companion's own trigger (barge.rs, #154's decided option A), which scores
    // the call channel for a person talking over Betty while a clip plays.
    let barge = Arc::new(speech::Barge::new(speech::barge_in_enabled()));
    let (tx, rx) = mpsc::sync_channel::<Outbound>(SEND_QUEUE);
    spawn_reader(
        app.clone(),
        stdout,
        last_log,
        tx,
        stop.clone(),
        denoise::FilterConfig::from_settings(saved.noise_suppression, saved.vad_threshold),
        early_turn,
        local,
        barge.enabled().then(|| barge.clone()),
    );
    spawn_sender(
        app.clone(),
        hive.clone(),
        meeting.id.clone(),
        rx,
        stop.clone(),
    );
    let speaker = spawn_speaker(
        app.clone(),
        hive.clone(),
        meeting.id.clone(),
        SpeechPlan {
            allowed: speech_allowed == Some(true),
            device: saved.speech_device,
        },
        stop.clone(),
        barge.clone(),
    );
    spawn_replies(
        app.clone(),
        hive,
        meeting.id.clone(),
        stop.clone(),
        speaker,
        barge,
    );

    Ok(view)
}

/// The person-facing text of one helper stderr line, or `None` for a line that is not a log line.
pub(crate) fn helper_log_line(line: &str) -> Option<&str> {
    let text = line.trim_end().strip_prefix(HELPER_LOG_PREFIX)?.trim();
    (!text.is_empty()).then_some(text)
}

/// Why the capture stopped: the generic hint, plus the helper's own last log line when it gave
/// one (for example a refused permission or a meeting app that quit).
fn capture_stopped(last_log: Option<&str>) -> String {
    match last_log {
        Some(reason) => format!("{CAPTURE_STOPPED}: {reason}"),
        None => CAPTURE_STOPPED.to_string(),
    }
}

/// Shows the capture helper's log lines in the window as warnings. A packaged app has no
/// terminal, so without this they would be lost. The last one is sent once stderr closes.
fn spawn_helper_log(app: AppHandle, stderr: std::process::ChildStderr) -> Receiver<String> {
    let (tx, rx) = mpsc::channel();
    diagnostics::spawn(move || {
        let mut last = None;
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            if let Some(text) = helper_log_line(&line) {
                let _ = app.emit("capture-warning", text);
                fault(&app, Component::Capture, Kind::Capture, "helper log", text);
                last = Some(text.to_string());
            }
        }
        if let Some(text) = last {
            let _ = tx.send(text);
        }
    });
    rx
}

/// The reader's local pipeline: `Ok(None)` when the person did not ask for local transcription,
/// so audio is uploaded, and `Err` when they did and it cannot be built. The two are kept apart
/// so that a failure can never be taken for the upload choice (#444).
fn local_pipeline<E, P>(
    engine: Option<E>,
    build: impl FnOnce(E) -> Result<P, String>,
) -> Result<Option<P>, String> {
    engine.map(build).transpose()
}

/// Reads helper frames into per-channel chunks for the sender; at the end of the stream (the
/// helper stopped) the remaining audio is flushed. A chunk the send queue cannot take is
/// dropped and owed to the record as digital silence (#285), paid ahead of newer audio on the
/// channel once there is room, so the timeline the hive rebuilds stays true. With local
/// transcription on, the filtered PCM goes to the local pipeline instead of the chunker:
/// utterances are transcribed on this computer and only their text is queued for the sender.
/// The companion's own barge-in trigger (barge.rs), when `QUORUM_BARGE_IN` is set, scores the
/// raw call frames here too, before the speech filter, so it also runs with the filter off.
#[allow(clippy::too_many_arguments)]
fn spawn_reader(
    app: AppHandle,
    stdout: std::process::ChildStdout,
    last_log: Option<Receiver<String>>,
    tx: SyncSender<Outbound>,
    stop: Arc<AtomicBool>,
    filter: denoise::FilterConfig,
    mut early_turn: Option<turn::EarlyTurn>,
    local: Option<parakeet::Engine>,
    barge: Option<Arc<speech::Barge>>,
) {
    diagnostics::spawn(move || {
        let _end_on_panic = crate::panics::EndOnPanic::new(&app, &stop);
        let mut reader = BufReader::new(stdout);
        let mut chunkers: HashMap<Channel, Chunker> = HashMap::new();
        // One filter per channel: Silero keeps streaming state, and only the mic is denoised.
        let mut filters: HashMap<Channel, denoise::CaptureFilter> = HashMap::from([
            (Channel::Mic, denoise::CaptureFilter::new(true, filter)),
            (Channel::Call, denoise::CaptureFilter::new(false, filter)),
        ]);
        if filter.enabled && filters.values().any(|f| !f.vad_active()) {
            let _ = app.emit("capture-warning", VAD_UNAVAILABLE);
            fault(
                &app,
                Component::Capture,
                Kind::Capture,
                "speech filter",
                VAD_UNAVAILABLE,
            );
        }
        // Built here like the filters, because Silero keeps state that must not cross threads.
        // A model that cannot load leaves the trigger silent for the whole meeting: a clip is
        // never cut short on a guess.
        let mut barge_gate = barge.map(|barge| Gate::reporting(barge, &app));
        if barge_gate.as_ref().is_some_and(|gate| !gate.vad_active()) {
            let _ = app.emit("capture-warning", BARGE_IN_UNAVAILABLE);
            fault(
                &app,
                Component::Capture,
                Kind::Internal,
                "load barge-in",
                BARGE_IN_UNAVAILABLE,
            );
        }
        // The segmenters are built here, on the capture thread (Silero keeps raw pointers that
        // must not cross threads); the engine was loaded before the meeting started. The
        // pipeline lives only on this thread, so it needs no Arc.
        let threshold = filter.vad_threshold;
        let local = local_pipeline(local, |engine| {
            parakeet::LocalTranscription::new(engine, threshold).map(Mutex::new)
        });
        let local = match local {
            Ok(local) => local,
            Err(e) => {
                // The person asked for local transcription and it cannot run: end the
                // session and read no further, so no audio is uploaded instead (#444).
                let message = format!("local transcription stopped: {e}");
                let _ = app.emit("capture-error", &message);
                fault(
                    &app,
                    Component::Capture,
                    Kind::Internal,
                    "local transcription",
                    &message,
                );
                stop_session(&app, true);
                return;
            }
        };
        // Cross-channel duplicate suppression (echo.rs, #201) runs on the raw frames, before the
        // speech filter, and is switched with it: with the filter off every byte passes through.
        let mut suppressor = echo::EchoSuppressor::new(filter.enabled);
        // Audio a full send queue made the reader drop, owed to the record as digital silence
        // (#285) and paid ahead of newer audio on the channel once the queue has room.
        let mut dropped = LostAudio::default();
        // The reader's queue-full drops are coalesced like the sender's losses (#345): under a
        // slow-failing outage the sender drains the queue at one outbound per request timeout
        // while capture produces about two chunks a second, so one line per drop would flood
        // the bounded log and evict the outage's onset just as the sender's losses did.
        let mut queue_losses = LossLog::default();
        loop {
            let (frames, ended) = match audio::read_frame(&mut reader) {
                Ok(Some((channel, pcm))) => {
                    // The barge-in trigger watches the raw call frames (before the echo
                    // suppressor and the filter), so it works with both off too; it never blocks
                    // and never changes the audio the rest of this loop sees.
                    if let Some(gate) = barge_gate.as_mut() {
                        gate.push(channel, &pcm);
                    }
                    (suppressor.push(channel, &pcm), false)
                }
                Ok(None) => (suppressor.flush(), true),
                Err(e) => {
                    let message = format!("capture helper: {e}");
                    let _ = app.emit("capture-error", &message);
                    fault(
                        &app,
                        Component::Capture,
                        Kind::Capture,
                        "read frame",
                        &message,
                    );
                    (suppressor.flush(), true)
                }
            };
            for (channel, pcm) in frames {
                let filtered = match filters.get_mut(&channel) {
                    Some(f) => f.process(&pcm),
                    None => pcm,
                };
                // The early-turn gate watches the same bytes the chunker sends, so it sees
                // exactly what the hive's own segmenter sees. It never blocks.
                if let Some(early) = early_turn.as_mut() {
                    early.push(channel, &filtered);
                }
                match &local {
                    Some(pipeline) => {
                        let segments = pipeline
                            .lock()
                            .ok()
                            .map(|mut p| p.push(channel, &filtered))
                            .unwrap_or_default();
                        report_dropped_utterance(&app, pipeline);
                        for segment in segments {
                            let channel = segment.channel;
                            if tx.try_send(Outbound::Text(segment)).is_err() {
                                let _ = app.emit("capture-warning", QUEUE_FULL);
                                queue_lost(&app, &mut queue_losses, channel, "queue text segment");
                            } else {
                                write_losses(&app, queue_losses.reached(channel));
                            }
                        }
                    }
                    None => {
                        for chunk in chunkers.entry(channel).or_default().push(&filtered) {
                            if !queue_audio(&tx, channel, chunk, &mut dropped) {
                                let _ = app.emit("capture-warning", QUEUE_FULL);
                                queue_lost(&app, &mut queue_losses, channel, "queue audio");
                            } else {
                                write_losses(&app, queue_losses.reached(channel));
                            }
                        }
                    }
                }
            }
            if ended {
                break;
            }
        }
        // Capture ended: a run of queue-full drops still counting is summarized now.
        write_losses(&app, queue_losses.finish());
        // Filters buffer up to one 32 ms window; flush their tails before the chunks' last part.
        for (channel, mut f) in filters {
            let rest = f.flush();
            if rest.is_empty() {
                continue;
            }
            match &local {
                Some(pipeline) => {
                    let segments = pipeline
                        .lock()
                        .ok()
                        .map(|mut p| p.push(channel, &rest))
                        .unwrap_or_default();
                    for segment in segments {
                        // A flush-tail drop goes through the in-loop handling (#580): the queue
                        // is full exactly when a capture ends during a slow-failing outage, so a
                        // final utterance dropped here must warn and log like any other loss.
                        let channel = segment.channel;
                        if tx.try_send(Outbound::Text(segment)).is_err() {
                            let _ = app.emit("capture-warning", QUEUE_FULL);
                            queue_lost(&app, &mut queue_losses, channel, "queue text segment");
                        } else {
                            write_losses(&app, queue_losses.reached(channel));
                        }
                    }
                }
                None => {
                    for chunk in chunkers.entry(channel).or_default().push(&rest) {
                        // Same as in the loop: a dropped tail chunk is owed as digital silence
                        // (#285) and its loss warned and logged (#580), not dropped silently.
                        if !queue_audio(&tx, channel, chunk, &mut dropped) {
                            let _ = app.emit("capture-warning", QUEUE_FULL);
                            queue_lost(&app, &mut queue_losses, channel, "queue audio");
                        } else {
                            write_losses(&app, queue_losses.reached(channel));
                        }
                    }
                }
            }
        }
        // A run of queue-full drops the flush tails started is summarized now too, before the
        // last parts below block on a queue the outage may still hold full.
        write_losses(&app, queue_losses.finish());
        match &local {
            Some(pipeline) => {
                // The capture stopped, so the open utterances are transcribed and sent whole.
                let segments = pipeline
                    .lock()
                    .ok()
                    .map(|mut p| p.flush())
                    .unwrap_or_default();
                // Also picks up a failure from the filter tails pushed just above.
                report_dropped_utterance(&app, pipeline);
                for segment in segments {
                    let _ = tx.send(Outbound::Text(segment));
                }
            }
            None => {
                for (channel, mut c) in chunkers {
                    pay_dropped(&tx, channel, &mut dropped);
                    if let Some(rest) = c.flush() {
                        let _ = tx.send(Outbound::Audio(channel, rest));
                    }
                }
            }
        }
        let reason = || last_log.and_then(|rx| rx.recv_timeout(LAST_LOG_WAIT).ok());
        if let Some(message) = stopped_on_its_own(stop.load(Ordering::SeqCst), reason) {
            let _ = app.emit("capture-error", &message);
            fault(
                &app,
                Component::Capture,
                Kind::Capture,
                "capture stopped",
                &message,
            );
            stop_session(&app, true);
        }
    });
}

/// What to do once the helper's stdout ends. `None` when the stop was asked for (Stop, quit or
/// the hive ending the meeting), which ends the session itself. Otherwise the helper stopped on
/// its own: the reason to show, after which the session is ended like Stop, so the meeting is
/// ended on the hive and the window returns to idle. The helper's last log line is only read then.
fn stopped_on_its_own(
    stop_requested: bool,
    last_log: impl FnOnce() -> Option<String>,
) -> Option<String> {
    if stop_requested {
        return None;
    }
    Some(capture_stopped(last_log().as_deref()))
}

/// Posts chunks and text segments in order per channel. A gap answer moves the channel to the
/// seq the hive wants (the audio in between is lost, not resent), waits one [`RETRY_DELAY`]
/// before the resend, and is logged coalesced — one `gap` line for the first resync of a run, a
/// counted summary for the rest (#595) — like the losses below. A network error holds the chunk
/// and retries it, while the capture queues behind it, for up to [`OUTAGE_HOLD`] from the start
/// of the outage (#266): the window is told once, the diagnostics log gets one `network` line, and
/// the backlog is sent in order when the hive is back. Past the hold, or once the person stopped,
/// a chunk that cannot reach the hive is lost (one window warning per outage; in the log, one
/// line for the first loss and a counted summary per channel for the rest, #345) — and its span
/// is owed to the record as digital silence, paid at the hive's next gap answer ahead of anything
/// newer on the channel, so the timeline the hive rebuilds stays true and the segmenter sees the
/// lost span as silence instead of a contiguous-looking hole (#285).
/// With local transcription on, the first "no such route" answer on a text segment
/// also writes one capability line to the diagnostics log (#168), naming a hive that takes no
/// text segments so support can tell it from a refused segment.
fn spawn_sender(
    app: AppHandle,
    hive: Arc<Hive>,
    meeting_id: String,
    rx: Receiver<Outbound>,
    stop: Arc<AtomicBool>,
) {
    diagnostics::spawn(move || {
        let mut seqs: HashMap<Channel, u64> = HashMap::new();
        let mut segments_unsupported_noted = false;
        let mut outage = Outage::default();
        let mut lost = LostAudio::default();
        let mut losses = LossLog::default();
        let mut gaps = GapLog::default();
        for outbound in rx {
            let (channel, operation) = match &outbound {
                Outbound::Audio(channel, _) => (*channel, "audio send"),
                Outbound::Text(segment) => (segment.channel, "text segment"),
            };
            // Audio an earlier outage lost is sent as digital silence before anything newer on
            // the channel (#285), so the record's timeline stays true.
            let paid = send_owed_silence(
                &app,
                &hive,
                &meeting_id,
                channel,
                &mut seqs,
                &mut lost,
                &mut outage,
                &mut losses,
                &mut gaps,
                &stop,
            );
            // Silence that could not be paid still sits ahead of this audio on the channel: the
            // audio waits behind it as owed silence too, instead of reaching the hive first and
            // landing in the gap (#285).
            if !paid && defer_behind_debt(&mut lost, &outbound) {
                continue;
            }
            let seq = seqs.entry(channel).or_insert(0);
            let mut attempt = 0;
            loop {
                let result = match &outbound {
                    Outbound::Audio(channel, pcm) => {
                        hive.audio(&meeting_id, channel.as_str(), *seq, pcm.clone())
                    }
                    Outbound::Text(segment) => hive.segment(
                        &meeting_id,
                        segment.channel.as_str(),
                        *seq,
                        segment.start_ms,
                        segment.end_ms,
                        Some(segment.speech_end_ms),
                        &segment.text,
                    ),
                };
                match result {
                    Ok(()) => {
                        outage.reached();
                        write_losses(&app, losses.reached(channel));
                        write_gaps(&app, gaps.reached(channel));
                        *seq += 1;
                        break;
                    }
                    Err(HiveError::Gap { expected }) if expected != *seq => {
                        outage.reached();
                        write_losses(&app, losses.reached(channel));
                        // One line for the first resync of a run, a counted summary for the
                        // rest (#595): the hive answers once per round trip and the immediate
                        // resend made that one line per round trip, unbounded by the chunk
                        // cadence. The sequence the hive expects names the first line only — a
                        // persistent disagreement changes it on every answer.
                        let first = format!(
                            "{} out of order; the hive expects {expected}",
                            if matches!(outbound, Outbound::Text(_)) {
                                "segment"
                            } else {
                                "chunk"
                            }
                        );
                        let now = diagnostics::now();
                        write_gaps(&app, gaps.resync(channel, operation, first, &now));
                        *seq = expected;
                        // The resend waits like a network retry, so a hive that keeps
                        // disagreeing cannot spin the sender at round-trip speed (#595).
                        thread::sleep(RETRY_DELAY);
                    }
                    Err(HiveError::Network(_))
                        if outage.holds(Instant::now(), stop.load(Ordering::SeqCst)) =>
                    {
                        attempt += 1;
                        if outage.failed(Instant::now()) {
                            let _ = app.emit("capture-warning", NETWORK_HELD);
                            record_fault(
                                &app,
                                Component::Send,
                                Kind::Network,
                                operation,
                                "cannot reach the hive",
                                attempt,
                                None,
                            );
                        }
                        thread::sleep(RETRY_DELAY);
                    }
                    Err(e) => {
                        let lost_to_outage = matches!(e, HiveError::Network(_));
                        if lost_to_outage {
                            outage.failed(Instant::now());
                            // The chunk never left the computer: its span is owed to the record
                            // as digital silence (#285), paid once the hive answers again.
                            if let Outbound::Audio(channel, pcm) = &outbound {
                                lost.owe(*channel, pcm.len());
                            }
                        } else {
                            outage.reached();
                        }
                        if segments_unsupported_note(segments_unsupported_noted, &outbound, &e) {
                            segments_unsupported_noted = true;
                            let (_, status, _) = hive_fault(&e);
                            record_fault(
                                &app,
                                Component::Send,
                                Kind::Capability,
                                "text segment",
                                TEXT_SEGMENTS_UNSUPPORTED,
                                0,
                                status,
                            );
                        }
                        let (kind, status, error) = hive_fault(&e);
                        if !lost_to_outage || outage.first_loss() {
                            let _ = app.emit("capture-warning", e.to_string());
                        }
                        // One line for the first loss of a run, a counted summary for the rest
                        // (#345), so a long outage cannot evict its own onset from the log.
                        let key = LossKey {
                            kind,
                            status,
                            error,
                        };
                        let now = diagnostics::now();
                        write_losses(&app, losses.lost(channel, operation, key, attempt, &now));
                        *seq += 1;
                        break;
                    }
                }
            }
        }
        // The sender stopped (Stop, quit or the end of the meeting): a run still counting is
        // summarized now, so a person who gives up mid-outage still leaves its count in the log.
        write_losses(&app, losses.finish());
        write_gaps(&app, gaps.finish());
    });
}

/// A network outage as the sender sees it: from the first send that could not reach the hive to
/// the next one the hive answered (#266). The replies poll borrows the same state for its
/// streak of failed polls (#375), which counts a refused or untrusted answer as inside the
/// streak too: what ends either one is the hive answering again.
#[derive(Debug, Default)]
struct Outage {
    since: Option<Instant>,
    loss_warned: bool,
}

impl Outage {
    /// Notes a request that failed at `now`; true when it starts the outage.
    fn failed(&mut self, now: Instant) -> bool {
        if self.since.is_some() {
            return false;
        }
        self.since = Some(now);
        true
    }

    /// Whether a send that could not reach the hive is held and retried rather than lost: while
    /// the outage is younger than [`OUTAGE_HOLD`] and the person has not stopped (after Stop the
    /// capture is over — the meeting's end is asked for on its own retried request, #368 — and
    /// the sender sends no held audio, so a backlog has nowhere to go).
    fn holds(&self, now: Instant, stopped: bool) -> bool {
        if stopped {
            return false;
        }
        match self.since {
            Some(since) => now.duration_since(since) < OUTAGE_HOLD,
            None => true,
        }
    }

    /// True for the first chunk this outage loses, so the window is told once, not per chunk.
    fn first_loss(&mut self) -> bool {
        !std::mem::replace(&mut self.loss_warned, true)
    }

    /// The hive answered: the outage, if any, is over.
    fn reached(&mut self) {
        *self = Self::default();
    }
}

/// How many repeats of one loss a run of losses counts before it writes a checkpoint summary:
/// five minutes of one channel's audio, so a run cut short by a crash or a killed app still
/// leaves its count in the log (#345).
const LOSS_SUMMARY_EVERY: u64 = 300;

/// One loss as the diagnostics log knows it: the fields that make two losses "the same fault".
#[derive(Clone, Debug, PartialEq, Eq)]
struct LossKey {
    kind: Kind,
    status: Option<u16>,
    error: String,
}

/// A run of identical losses on one channel and operation: the first is logged as it happens,
/// the rest are counted.
#[derive(Debug)]
struct LossRun {
    key: LossKey,
    /// Losses counted since the run's first line (or its last checkpoint).
    repeats: u64,
    /// When the first counted repeat was lost.
    from: String,
    /// When the last counted repeat was lost.
    to: String,
}

/// A diagnostics line the loss log asks the sender to write.
#[derive(Debug, PartialEq, Eq)]
struct LossLine {
    kind: Kind,
    operation: &'static str,
    error: String,
    attempt: u32,
    status: Option<u16>,
}

/// Coalesces the sender's per-chunk loss lines (#345). Past the outage hold, or under a
/// certificate failure, every chunk or segment that cannot be sent is lost — about two a second
/// with both channels — and one log line each let a long outage fill the bounded log and evict
/// its own onset and every earlier fault. Now the first loss of a run (per channel and
/// operation, with the same kind, status and message) is logged exactly as before, the repeats
/// are counted, and one summary line per channel and operation names the count and the span
/// when the run ends: when the hive takes that channel's audio again, when the fault changes,
/// when the sender stops, and as a checkpoint every [`LOSS_SUMMARY_EVERY`] repeats.
#[derive(Debug, Default)]
struct LossLog(Vec<((Channel, &'static str), LossRun)>);

impl LossLog {
    /// Notes a lost chunk or segment at `at`; returns the lines to write now.
    fn lost(
        &mut self,
        channel: Channel,
        operation: &'static str,
        key: LossKey,
        attempt: u32,
        at: &str,
    ) -> Vec<LossLine> {
        let mut lines = Vec::new();
        if let Some(i) = self.0.iter().position(|(k, _)| *k == (channel, operation)) {
            if self.0[i].1.key == key {
                let run = &mut self.0[i].1;
                if run.repeats == 0 {
                    run.from = at.to_string();
                }
                run.repeats += 1;
                run.to = at.to_string();
                if run.repeats >= LOSS_SUMMARY_EVERY {
                    lines.extend(summary(channel, operation, run));
                    run.repeats = 0;
                }
                return lines;
            }
            let ((_, _), run) = self.0.remove(i);
            lines.extend(summary(channel, operation, &run));
        }
        lines.push(LossLine {
            kind: key.kind,
            operation,
            error: key.error.clone(),
            attempt,
            status: key.status,
        });
        self.0.push((
            (channel, operation),
            LossRun {
                key,
                repeats: 0,
                from: String::new(),
                to: String::new(),
            },
        ));
        lines
    }

    /// Ends the runs on `channel` (the hive took its audio or segment again).
    fn reached(&mut self, channel: Channel) -> Vec<LossLine> {
        let mut lines = Vec::new();
        self.0.retain(|((c, operation), run)| {
            if *c != channel {
                return true;
            }
            lines.extend(summary(*c, operation, run));
            false
        });
        lines
    }

    /// Ends every run (the sender stopped).
    fn finish(&mut self) -> Vec<LossLine> {
        std::mem::take(&mut self.0)
            .into_iter()
            .filter_map(|((channel, operation), run)| summary(channel, operation, &run))
            .collect()
    }
}

/// The summary line of a run's counted repeats; `None` when the run lost only its first item.
fn summary(channel: Channel, operation: &'static str, run: &LossRun) -> Option<LossLine> {
    if run.repeats == 0 {
        return None;
    }
    let unit = match (operation, run.repeats) {
        (op, 1) if op.ends_with("text segment") => "segment",
        (op, _) if op.ends_with("text segment") => "segments",
        (_, 1) => "chunk",
        _ => "chunks",
    };
    Some(LossLine {
        kind: run.key.kind,
        operation,
        error: format!(
            "{}: {} more {unit} lost from {} to {}: {}",
            channel.as_str(),
            run.repeats,
            run.from,
            run.to,
            run.key.error
        ),
        attempt: 0,
        status: run.key.status,
    })
}

/// A diagnostics line the gap log asks the sender to write.
#[derive(Debug, PartialEq, Eq)]
struct GapLine {
    operation: &'static str,
    error: String,
}

/// Coalesces the sender's per-answer gap lines (#595), the way it coalesces its per-chunk
/// losses (#345) and the Linux helper its microphone restarts (#530): a hive that keeps
/// disagreeing about a channel's sequence — a second writer on the same meeting, a hive-side
/// sequence that resets in a loop — answers one 409 per round trip, and the resync's immediate
/// resend made that one diagnostics line per round trip, bounded only by network latency:
/// faster than the two a second #345 fixed, enough to evict the bounded log's earlier faults
/// within minutes. Now the first resync of a run (per channel and operation) is logged exactly
/// as before, the repeats are counted whatever sequence they name — a persistent disagreement
/// changes it on every answer — and one summary line per channel and operation names the count
/// and the span when the run ends: when the hive takes that channel's audio again, when the
/// sender stops, and as a checkpoint every [`LOSS_SUMMARY_EVERY`] repeats.
#[derive(Debug, Default)]
struct GapLog(HashMap<(Channel, &'static str), GapRun>);

/// A run of gap answers on one channel and operation: the repeats counted since the run's first
/// line (or its last checkpoint), and the span they covered.
#[derive(Debug)]
struct GapRun {
    /// Gap answers counted since the run's first line (or its last checkpoint).
    repeats: u64,
    /// When the first counted repeat was answered.
    from: String,
    /// When the last counted repeat was answered.
    to: String,
}

impl GapLog {
    /// Notes a gap answer at `at`, whose run's first line would be `first`; the lines to write
    /// now.
    fn resync(
        &mut self,
        channel: Channel,
        operation: &'static str,
        first: String,
        at: &str,
    ) -> Vec<GapLine> {
        let mut lines = Vec::new();
        if let Some(run) = self.0.get_mut(&(channel, operation)) {
            if run.repeats == 0 {
                run.from = at.to_string();
            }
            run.repeats += 1;
            run.to = at.to_string();
            if run.repeats >= LOSS_SUMMARY_EVERY {
                lines.extend(gap_summary(channel, operation, run));
                run.repeats = 0;
            }
            return lines;
        }
        lines.push(GapLine {
            operation,
            error: first,
        });
        self.0.insert(
            (channel, operation),
            GapRun {
                repeats: 0,
                from: String::new(),
                to: String::new(),
            },
        );
        lines
    }

    /// Ends the runs on `channel` (the hive took its audio or segment again).
    fn reached(&mut self, channel: Channel) -> Vec<GapLine> {
        let mut lines = Vec::new();
        self.0.retain(|(c, operation), run| {
            if *c != channel {
                return true;
            }
            lines.extend(gap_summary(*c, operation, run));
            false
        });
        lines
    }

    /// Ends every run (the sender stopped).
    fn finish(&mut self) -> Vec<GapLine> {
        std::mem::take(&mut self.0)
            .into_iter()
            .filter_map(|((channel, operation), run)| gap_summary(channel, operation, &run))
            .collect()
    }
}

/// The summary line of a run's counted gap answers; `None` when the run answered only once.
fn gap_summary(channel: Channel, operation: &'static str, run: &GapRun) -> Option<GapLine> {
    if run.repeats == 0 {
        return None;
    }
    let unit = match (operation, run.repeats) {
        (op, 1) if op.ends_with("text segment") => "segment",
        (op, _) if op.ends_with("text segment") => "segments",
        (_, 1) => "chunk",
        _ => "chunks",
    };
    Some(GapLine {
        operation,
        error: format!(
            "{}: {} more {unit} out of order from {} to {}",
            channel.as_str(),
            run.repeats,
            run.from,
            run.to,
        ),
    })
}

/// Warns and records when the local pipeline has a transcription failure to report.
fn report_dropped_utterance(app: &AppHandle, pipeline: &Mutex<parakeet::LocalTranscription>) {
    let Some(error) = pipeline.lock().ok().and_then(|mut p| p.take_fault()) else {
        return;
    };
    let _ = app.emit("capture-warning", UTTERANCE_DROPPED);
    fault(
        app,
        Component::Capture,
        Kind::Internal,
        "transcribe utterance",
        &error,
    );
}

/// Notes one chunk or segment the reader dropped because the send queue was full, through
/// `log` so a long run of drops writes its first line and a counted summary instead of one line
/// per drop (#345).
fn queue_lost(app: &AppHandle, log: &mut LossLog, channel: Channel, operation: &'static str) {
    let key = LossKey {
        kind: Kind::Internal,
        status: None,
        error: QUEUE_FULL.to_string(),
    };
    let now = diagnostics::now();
    write_losses(app, log.lost(channel, operation, key, 0, &now));
}

/// Writes the lines a [`LossLog`] asked for.
fn write_losses(app: &AppHandle, lines: Vec<LossLine>) {
    for line in lines {
        record_fault(
            app,
            Component::Send,
            line.kind,
            line.operation,
            &line.error,
            line.attempt,
            line.status,
        );
    }
}

/// Writes the lines a [`GapLog`] asked for (#595): the first resync of a run and its counted
/// summaries, as one `gap`-kind line each, like a loss.
fn write_gaps(app: &AppHandle, lines: Vec<GapLine>) {
    for line in lines {
        record_fault(
            app,
            Component::Send,
            Kind::Gap,
            line.operation,
            &line.error,
            0,
            None,
        );
    }
}

/// Audio a network outage lost before it reached the hive, per channel, in bytes (#285): the
/// record is owed that span as digital silence — the same "nothing" the speech filter and echo
/// suppression already send, so the frame protocol, the sample count and the upload contract
/// do not change — because the alternative is a stream that looks contiguous and has a hole in
/// it. The reader owes what a full send queue made it drop (paid by queueing silence ahead of
/// newer audio on the channel); the sender owes what could not reach the hive past the
/// two-minute hold (paid at the hive's next gap answer).
#[derive(Debug, Default)]
struct LostAudio(HashMap<Channel, u64>);

impl LostAudio {
    /// Records `bytes` of `channel` audio as lost.
    fn owe(&mut self, channel: Channel, bytes: usize) {
        *self.0.entry(channel).or_insert(0) += bytes as u64;
    }

    /// The next silence chunk owed on `channel` (`None` when nothing is): a full one-second
    /// chunk while more than that is owed, the remainder when less is.
    fn next_chunk(&mut self, channel: Channel) -> Option<Vec<u8>> {
        let owed = self.0.get_mut(&channel).filter(|bytes| **bytes > 0)?;
        let len = (*owed).min(audio::CHUNK_BYTES as u64) as usize;
        *owed -= len as u64;
        Some(vec![0u8; len])
    }

    /// Gives an undelivered silence chunk back: still owed, like the audio it stands for.
    fn reowe(&mut self, channel: Channel, bytes: usize) {
        self.owe(channel, bytes);
    }

    /// The bytes still owed on `channel`.
    fn owed(&self, channel: Channel) -> u64 {
        self.0.get(&channel).copied().unwrap_or(0)
    }
}

/// Sends the audio a network outage lost as digital silence, ahead of anything newer on the
/// channel (#285, decided there as its option A): the hive's gap answer (409 with the seq it
/// expects) names where the hole starts, and the silence fills it from there, one chunk per
/// owed second, through the same hold/retry/lose state machine as the audio itself — a
/// recovered outage pays its debt; a still-ongoing one defers it, because silence that cannot
/// reach the hive is owed again and the audio behind it fails the same way and is owed in its
/// own turn. What was paid is told to the window (the record's gap notice) and the diagnostics
/// log, once per channel and payment.
#[allow(clippy::too_many_arguments)]
fn send_owed_silence(
    app: &AppHandle,
    hive: &Hive,
    meeting_id: &str,
    channel: Channel,
    seqs: &mut HashMap<Channel, u64>,
    lost: &mut LostAudio,
    outage: &mut Outage,
    losses: &mut LossLog,
    gaps: &mut GapLog,
    stop: &AtomicBool,
) -> bool {
    if stop.load(Ordering::SeqCst) {
        // After Stop (or the hive ending the meeting) the sender is done — the capture is over,
        // and the meeting's end is asked for on its own retried request (#368) — so a held
        // backlog, silence included, has nowhere to go.
        return true;
    }
    let mut paid_bytes = 0usize;
    let mut paid_all = true;
    'pay: while lost.owed(channel) > 0 {
        let silence = lost.next_chunk(channel).expect("owed silence");
        let seq = seqs.entry(channel).or_insert(0);
        let mut attempt = 0;
        loop {
            match hive.audio(meeting_id, channel.as_str(), *seq, silence.clone()) {
                Ok(()) => {
                    outage.reached();
                    write_losses(app, losses.reached(channel));
                    write_gaps(app, gaps.reached(channel));
                    *seq += 1;
                    paid_bytes += silence.len();
                    continue 'pay;
                }
                Err(HiveError::Gap { expected }) if expected != *seq => {
                    outage.reached();
                    write_losses(app, losses.reached(channel));
                    // Coalesced like the send loop's own resyncs (#595): the first line of the
                    // run names the sequence the hive expects, the rest are counted.
                    let first = format!("silence out of order; the hive expects {expected}");
                    let now = diagnostics::now();
                    write_gaps(app, gaps.resync(channel, "audio send", first, &now));
                    *seq = expected;
                    // The resend waits like a network retry (#595).
                    thread::sleep(RETRY_DELAY);
                }
                Err(HiveError::Network(_))
                    if outage.holds(Instant::now(), stop.load(Ordering::SeqCst)) =>
                {
                    attempt += 1;
                    if outage.failed(Instant::now()) {
                        let _ = app.emit("capture-warning", NETWORK_HELD);
                        record_fault(
                            app,
                            Component::Send,
                            Kind::Network,
                            "audio send",
                            "cannot reach the hive",
                            attempt,
                            None,
                        );
                    }
                    thread::sleep(RETRY_DELAY);
                }
                Err(e) => {
                    // The silence could not reach the hive either: it is owed again, and the
                    // rest of the debt waits with it for the next outbound.
                    lost.reowe(channel, silence.len());
                    let lost_to_outage = matches!(e, HiveError::Network(_));
                    if lost_to_outage {
                        outage.failed(Instant::now());
                    } else {
                        outage.reached();
                    }
                    let (kind, status, error) = hive_fault(&e);
                    if !lost_to_outage || outage.first_loss() {
                        let _ = app.emit("capture-warning", e.to_string());
                    }
                    let key = LossKey {
                        kind,
                        status,
                        error,
                    };
                    let now = diagnostics::now();
                    write_losses(app, losses.lost(channel, "audio send", key, attempt, &now));
                    // The hive never took this silence, so its seq stays free: nothing newer
                    // is sent behind it (the caller defers audio), and a gap answer re-syncs
                    // the rest.
                    paid_all = false;
                    break 'pay;
                }
            }
        }
    }
    if paid_bytes > 0 {
        gap_paid(app, channel, span_seconds(paid_bytes));
    }
    paid_all
}

/// Owes an audio outbound to the record instead of sending it, because silence ahead of it on
/// the channel is still unpaid (#285): sent now it would reach the hive first and fill the gap
/// with newer speech. Returns `true` when the outbound was deferred (audio); text segments carry
/// their own timestamps and are sent as usual.
fn defer_behind_debt(lost: &mut LostAudio, outbound: &Outbound) -> bool {
    match outbound {
        Outbound::Audio(channel, pcm) => {
            lost.owe(*channel, pcm.len());
            true
        }
        Outbound::Text(_) => false,
    }
}

/// Seconds of audio `bytes` stand for, to the nearest second (at least one for any span).
fn span_seconds(bytes: usize) -> u64 {
    ((bytes + audio::CHUNK_BYTES / 2) / audio::CHUNK_BYTES).max(1) as u64
}

/// Tells the window and the diagnostics log that a network outage's lost span was paid into the
/// record as digital silence (#285): the window's gap notice accumulates it for the rest of the
/// call (`record-gap`), and the log gets one summary line per channel and payment, so a hole in
/// a transcript is readable from the log as a filled gap rather than an unexplained one.
fn gap_paid(app: &AppHandle, channel: Channel, seconds: u64) {
    let _ = app.emit("record-gap", seconds);
    record_fault(
        app,
        Component::Send,
        Kind::Gap,
        "audio send",
        &format!(
            "{}: {seconds} s of audio lost to a network outage sent as digital silence",
            channel.as_str()
        ),
        0,
        None,
    );
}

/// Queues one chunk of captured audio for the sender, paying the silence the record is owed on
/// that channel first (#285): a chunk the queue cannot take is dropped and its span owed, so
/// once there is room the lost span is queued as digital silence ahead of any newer audio on
/// the channel and the timeline the hive rebuilds stays true instead of silently shrinking.
/// Returns `false` when the chunk was dropped; the caller warns as before.
fn queue_audio(
    tx: &SyncSender<Outbound>,
    channel: Channel,
    chunk: Vec<u8>,
    dropped: &mut LostAudio,
) -> bool {
    pay_dropped(tx, channel, dropped);
    let len = chunk.len();
    if tx.try_send(Outbound::Audio(channel, chunk)).is_err() {
        dropped.owe(channel, len);
        return false;
    }
    true
}

/// Queues as much of the owed silence as fits (`try_send`, so the reader never blocks on it).
fn pay_dropped(tx: &SyncSender<Outbound>, channel: Channel, dropped: &mut LostAudio) {
    while dropped.owed(channel) > 0 {
        let silence = dropped.next_chunk(channel).expect("owed silence");
        let len = silence.len();
        if tx.try_send(Outbound::Audio(channel, silence)).is_err() {
            dropped.reowe(channel, len);
            return;
        }
    }
}

/// Scores each pause the early-turn hook hands over (turn.rs) and reports the ones the model
/// calls complete, as the additive turn signal (hive.rs `turn`). The model loads on this thread:
/// when the ONNX Runtime or the model cannot load, the person is told once and every hint is
/// dropped, so turns end at the usual pause, exactly as with smart-turn off (the fallback; the
/// reader keeps running regardless). A scoring error holds that one pause the same way; the
/// session's first one is also recorded in the diagnostics log, so a model that never scores is
/// visible there. One failed report ends the signaling for the session: a hint is only worth
/// anything inside the pause it names, so there is nothing to retry, and a hive that predates the
/// signal (404 or 405, `route_missing`) is simply never asked again, without a warning but with
/// one capability line in the diagnostics log (#168). Nothing else about the session changes. The
/// worker stops with the session, so a hint still in flight when the person pressed Stop is never
/// sent.
fn spawn_turn(
    app: AppHandle,
    api: Arc<Hive>,
    meeting_id: String,
    resource_dir: Result<PathBuf, String>,
    rx: Receiver<turn::TurnHint>,
    stop: Arc<AtomicBool>,
) {
    diagnostics::spawn(move || {
        let paths = resource_dir.map(|dir| smart_turn::ModelPaths::bundled(&dir));
        let mut model = match paths.and_then(|paths| smart_turn::SmartTurn::load(&paths)) {
            Ok(model) => model,
            Err(error) => {
                let _ = app.emit("capture-warning", SMART_TURN_UNAVAILABLE);
                fault(
                    &app,
                    Component::Capture,
                    Kind::Internal,
                    "load smart-turn",
                    &error,
                );
                return;
            }
        };
        let threshold = turn::reported_threshold(&app);
        let mut scoring_faults = turn::ScoringFaults::default();
        for hint in rx {
            if stop.load(Ordering::SeqCst) {
                return;
            }
            let probability = model.probability(&hint.audio);
            if let Some(error) = scoring_faults.first(&probability) {
                fault(
                    &app,
                    Component::Capture,
                    Kind::Internal,
                    "score smart-turn",
                    error,
                );
            }
            match turn::report(probability, threshold) {
                turn::Report::Hold => {}
                turn::Report::Complete(probability) => {
                    if let Err(e) =
                        api.turn(&meeting_id, hint.channel.as_str(), hint.seq, probability)
                    {
                        if route_missing(&e) {
                            // A hive that predates the signal: not a fault, and nothing to
                            // show in the window. One capability line goes to the diagnostics
                            // log (#168), so support can tell an old hive from smart-turn
                            // being off; returning ends signaling for this meeting, so it is
                            // written once per session.
                            let (_, status, _) = hive_fault(&e);
                            record_fault(
                                &app,
                                Component::Send,
                                Kind::Capability,
                                "report turn",
                                TURN_SIGNAL_UNSUPPORTED,
                                0,
                                status,
                            );
                            return;
                        }
                        let (kind, status, error) = hive_fault(&e);
                        let _ = app.emit("capture-warning", e.to_string());
                        record_fault(
                            &app,
                            Component::Send,
                            kind,
                            "report turn",
                            &error,
                            0,
                            status,
                        );
                        record_fault(
                            &app,
                            Component::Send,
                            Kind::Internal,
                            "report turn",
                            TURN_SIGNAL_STOPPED,
                            0,
                            None,
                        );
                        return;
                    }
                }
            }
        }
    });
}

/// Whether a failed request means this hive has no such route (404, or 405 when the path exists
/// for another method): the additive-feature shape — the turn signal (#92) and text segments are
/// optional routes a hive may predate, and such an answer is taken as "not supported", not a
/// refusal, exactly as the turn signal already is (#102). The hive also answers 404 for a meeting
/// it no longer knows, which reads the same here; the handling around each probe is unchanged.
fn route_missing(err: &HiveError) -> bool {
    matches!(
        err,
        HiveError::Status {
            status: 404 | 405,
            ..
        }
    )
}

/// Whether this failed send should write the one-per-session capability line naming a hive that
/// predates text segments (#168): the first "no such route" answer on a text segment. Audio
/// chunks never qualify — their route is the contract's oldest one.
fn segments_unsupported_note(noted: bool, outbound: &Outbound, err: &HiveError) -> bool {
    !noted && matches!(outbound, Outbound::Text(_)) && route_missing(err)
}

/// Whether this meeting may speak, and into which device; fixed when the meeting starts.
struct SpeechPlan {
    allowed: bool,
    device: String,
}

/// Plays one clip into the chosen device through the helper's `play` mode, or says why not.
fn play_clip(
    plan: &SpeechPlan,
    clip: &Speech,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> Result<(), String> {
    let wav = speech::gate(plan.allowed, &plan.device, &clip.audio)?;
    let mut command = helper_command()?;
    command.args(["play", &plan.device]);
    speech::play_cancellable(command, &wav, clip.duration_ms, stop, cancel)
}

/// Plays spoken replies strictly one at a time in arrival order (the hive's spoken AI disclosure
/// comes first, so it is always played first) and reports each one played or failed. A clip
/// that may not be played (no tick, no device, unreadable audio, a failed playback, or the
/// person pressed Stop before or while it played) is reported failed with the reason, so the
/// hive falls back to chat. A played clip's text is shown in the window's reply list. A clip
/// the companion's own barge-in trigger (barge.rs) cut short is reported failed with
/// `speech::BARGED_IN`, the same shape, so the hive settles that line too; only a clip the hive
/// itself cancelled goes unreported, as quorum settled it already.
fn spawn_speaker(
    app: AppHandle,
    api: Arc<Hive>,
    meeting_id: String,
    plan: SpeechPlan,
    stop: Arc<AtomicBool>,
    barge: Arc<speech::Barge>,
) -> mpsc::Sender<Speech> {
    let (tx, rx) = mpsc::channel::<Speech>();
    diagnostics::spawn(move || {
        for clip in rx {
            // Stop is checked again while the clip plays, so Stop cuts it off mid-sentence.
            // A clip the hive cancelled while queued is dropped, and one cancelled while
            // playing is cut off; neither is reported, quorum settled it as cancelled already.
            let Some(abort) = barge.begin(clip.id) else {
                continue;
            };
            let outcome = if stop.load(Ordering::SeqCst) {
                Err(speech::STOPPED.to_string())
            } else {
                play_clip(&plan, &clip, &stop, &abort)
            };
            // A clip this companion's own trigger stopped is different: the hive did not
            // settle it, so it is reported failed with BARGED_IN — the same shape as the person
            // pressing Stop — and the hive falls back to chat for the line. That is the report
            // route every clip already uses, so no contract changes.
            let settled = barge.settle(clip.id);
            match speech::clip_report(&outcome, settled) {
                speech::ClipReport::None => continue,
                speech::ClipReport::BargedIn => {
                    let reason = speech::clip_reason(speech::BARGED_IN);
                    if let Err(e) = api.speech(&meeting_id, clip.id, false, Some(reason.as_str())) {
                        let (kind, status, error) = hive_fault(&e);
                        let _ = app.emit("capture-warning", e.to_string());
                        record_fault(
                            &app,
                            Component::Send,
                            kind,
                            "report speech",
                            &error,
                            0,
                            status,
                        );
                    }
                    continue;
                }
                speech::ClipReport::Outcome => {}
            }
            let reason = match &outcome {
                Ok(()) => None,
                Err(r) => Some(speech::clip_reason(r)),
            };
            if let Err(e) = api.speech(&meeting_id, clip.id, outcome.is_ok(), reason.as_deref()) {
                let (kind, status, error) = hive_fault(&e);
                let _ = app.emit("capture-warning", e.to_string());
                record_fault(
                    &app,
                    Component::Send,
                    kind,
                    "report speech",
                    &error,
                    0,
                    status,
                );
            }
            match outcome {
                Ok(()) => {
                    let _ = app.emit("speech", clip.text);
                }
                // Not worth a warning when the person never opted in: the reply arrives as chat.
                Err(r) if plan.allowed && r != speech::STOPPED => {
                    let message = format!("Betty could not speak: {r}");
                    let _ = app.emit("capture-warning", &message);
                    fault(
                        &app,
                        Component::Speech,
                        Kind::Speech,
                        "play reply",
                        &message,
                    );
                }
                Err(_) => {}
            }
        }
    });
    tx
}

/// Polls Betty's lines into the window until the session stops or the hive ends the meeting,
/// asks the window to play the listening chime when a poll says `tone` (unless the person
/// turned it off, or a chime is still playing), and queues each spoken reply for the speaker.
/// A failed poll is announced once per streak of failures ([`announces_poll_failure`], #375),
/// not once per 2-second poll.
fn spawn_replies(
    app: AppHandle,
    api: Arc<Hive>,
    meeting_id: String,
    stop: Arc<AtomicBool>,
    speaker: mpsc::Sender<Speech>,
    barge: Arc<speech::Barge>,
) {
    diagnostics::spawn(move || {
        let mut after = 0;
        let mut chime = tone::ToneGate::default();
        // The poll's view of an outage (#375): a streak of failed polls, ended by the next
        // poll the hive answers.
        let mut outage = Outage::default();
        while !stop.load(Ordering::SeqCst) {
            let answer = api.replies(&meeting_id, after);
            // A poll still in flight at Stop answers late: this session is already over, so
            // nothing from it may reach the window or end the next session.
            if !poll_applies(stop.load(Ordering::SeqCst)) {
                // The speaker still reports a late clip as not played, so the hive uses chat.
                if let Some(clip) = answer.ok().and_then(|r| r.speech) {
                    barge.queued(clip.id);
                    let _ = speaker.send(clip);
                }
                return;
            }
            match answer {
                Ok(r) => {
                    outage.reached();
                    after = r.next_seq;
                    if r.tone {
                        let enabled = config_dir(&app)
                            .map(|d| settings::load(&d).settings.listening_chime)
                            .unwrap_or(true);
                        chime.offer(enabled, Instant::now(), || {
                            let _ = app.emit("listening-tone", ());
                        });
                    }
                    if !r.lines.is_empty() {
                        let _ = app.emit("replies", r.lines);
                    }
                    // Stop the named clip first, then queue the newer one.
                    if let Some(id) = r.cancel_speech {
                        barge.cancel(id);
                    }
                    if let Some(clip) = r.speech {
                        barge.queued(clip.id);
                        let _ = speaker.send(clip);
                    }
                    if r.state != "live" {
                        let _ = app.emit("meeting-ended", r.state);
                        stop_session(&app, false);
                        return;
                    }
                }
                Err(e) => {
                    // One window warning and one diagnostics line per streak of failed polls
                    // (#375), so the log keeps the lines the runbook sends an operator to read.
                    if announces_poll_failure(&mut outage, Instant::now()) {
                        let (kind, status, error) = hive_fault(&e);
                        let _ = app.emit("capture-warning", e.to_string());
                        record_fault(
                            &app,
                            Component::Poll,
                            kind,
                            "poll replies",
                            &error,
                            0,
                            status,
                        );
                    }
                }
            }
            thread::sleep(REPLIES_POLL);
        }
    });
}

/// Whether a poll answer or error still concerns a running session.
fn poll_applies(stop_requested: bool) -> bool {
    !stop_requested
}

/// Whether a failed replies poll is announced — one window warning, one diagnostics line — or
/// belongs to a streak already announced (#375): the poll runs every 2 seconds for as long as
/// the capture lasts, so a hive that stays unreachable (a network outage, a wedged hive, a
/// certificate the companion cannot trust) is announced on the streak's first failure only —
/// the once-per-outage shape the sender's hold already has (`NETWORK_HELD`) — instead of
/// re-warning every 2 seconds through the two-minute hold (#266) and past it without end,
/// filling the bounded diagnostics log with `poll replies` lines that name no new fact. A poll
/// the hive answers ends the streak, so a later failure warns again.
fn announces_poll_failure(outage: &mut Outage, now: Instant) -> bool {
    outage.failed(now)
}

/// Ends the capture; with `tell_hive` the companion meeting is ended on the hive too.
pub(crate) fn stop_session(app: &AppHandle, tell_hive: bool) {
    let state = app.state::<AppState>();
    let session = match state.session.lock() {
        Ok(mut s) => s.take(),
        Err(_) => None,
    };
    let Some(mut session) = session else { return };
    // #270: the capture is over, so the menu-bar indicator leaves its listening red — the one
    // stop path every ending funnels through (Stop, the hive ending the meeting, a helper that
    // stopped on its own, quitting the app).
    menubar::set_listening(app, false);
    session.stop.store(true, Ordering::SeqCst);
    drop(session.helper_stdin.take());
    let _ = session.helper.kill();
    let _ = session.helper.wait();
    if tell_hive {
        end_meeting(
            app,
            session.hive.clone(),
            &session.meeting_id,
            Some(session.capture),
        );
    }
    diagnostics::end_capture(session.capture);
    let _ = app.emit("session-stopped", session.meeting_id);
}

/// Ends the companion meeting on the hive, through the client that started it (#451): a client
/// rebuilt here would read the settings and the credential store as they are when the meeting
/// ends, so a keyring that locked during a long meeting made the end a silent no-op — no
/// request, no diagnostics line, nothing retried — and a hive URL changed in Settings during the
/// meeting sent the end to the new hive while the meeting stayed live on the one that held it.
/// The first attempt is made here, as before — Stop and quit cannot wait on more than the
/// request itself, so each attempt carries the short `END_TIMEOUT` deadline (hive.rs, #376)
/// rather than the client's full 30-second timeout — and a failure is recorded but never shown.
/// A network failure, or a gateway status from a proxy in front of a hive that did not process
/// the request, is retried in the background for up to [`OUTAGE_HOLD`] from that first attempt
/// (#368, #460), the same bounded-retry shape the sender gives audio: the window has already
/// returned to idle, and the meeting still ends on the hive once it is reachable again or the
/// proxy in front of it lets the request through. The diagnostics log gets one line at the
/// retry's start and one at its final failure, not one per
/// attempt. Both carry the capture ordinal the meeting was captured under (`capture`), pinned
/// by the caller rather than read from whichever call is live when the line is written: the
/// retry outlives `stop_session`'s `end_capture`, and a new call can begin inside its window
/// (#588). Quitting the app during the retry ends it with the process, and an outage that
/// outlasts the hold still strands the meeting — both are decoded in the capture runbook's
/// "A meeting left live on the hive" section.
fn end_meeting(app: &AppHandle, hive: Arc<Hive>, meeting_id: &str, capture: Option<u32>) {
    if let Err(e) = hive.end(meeting_id) {
        let (kind, status, error) = hive_fault(&e);
        record_fault_of_capture(
            app,
            Component::Send,
            kind,
            "end meeting",
            &error,
            0,
            status,
            capture,
        );
        if !end_retries(&e) {
            return;
        }
        let app = app.clone();
        let id = meeting_id.to_string();
        thread::spawn(move || {
            let retry = retry_end(Instant::now(), OUTAGE_HOLD, RETRY_DELAY, || hive.end(&id));
            if let Some((e, attempt)) = retry {
                let (kind, status, error) = hive_fault(&e);
                record_fault_of_capture(
                    &app,
                    Component::Send,
                    kind,
                    "end meeting",
                    &error,
                    attempt,
                    status,
                    capture,
                );
            }
        });
    }
}

/// Whether a failed end request is retried: a network error, and a gateway status — `502`, `503`
/// or `504`, which comes from a proxy in front of a hive that did not process the request (#460)
/// — can be recovered from by trying again. The hive answering anything itself (a refusal,
/// `ended`, a meeting it no longer knows) settles the meeting's fate, and a trust failure is the
/// certificate, which no retry changes (#282).
fn end_retries(e: &HiveError) -> bool {
    matches!(
        e,
        HiveError::Network(_)
            | HiveError::Status {
                status: 502..=504,
                ..
            }
    )
}

/// Retries a failed end request every `delay` until `hold` runs out from `started` (#368).
/// Returns `None` when a retry reached the hive, or the error that ended the retrying — the
/// hive's answer, or the last retried failure once the hold ran out — with the number of the
/// attempt that failed, for one final diagnostics line.
fn retry_end(
    started: Instant,
    hold: Duration,
    delay: Duration,
    mut end: impl FnMut() -> Result<(), HiveError>,
) -> Option<(HiveError, u32)> {
    let mut attempt = 0;
    loop {
        thread::sleep(delay);
        attempt += 1;
        match end() {
            Ok(()) => return None,
            Err(e) => {
                if !end_retries(&e) || started.elapsed() >= hold {
                    return Some((e, attempt));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        announces_poll_failure, capture_stopped, defer_behind_debt, end_retries, helper_log_line,
        local_model_fault, local_pipeline, poll_applies, queue_audio, reserve_start, retry_end,
        route_missing, segments_unsupported_note, span_seconds, stopped_on_its_own, GapLine,
        GapLog, HiveError, LossKey, LossLine, LossLog, LostAudio, Outage, Outbound,
        CAPTURE_STOPPED, LOSS_SUMMARY_EVERY, OUTAGE_HOLD, QUEUE_FULL, TEXT_SEGMENTS_UNSUPPORTED,
        TURN_SIGNAL_STOPPED, TURN_SIGNAL_UNSUPPORTED,
    };
    use crate::audio::{Channel, CHUNK_BYTES};
    use crate::diagnostics::{Component, Kind, Record};
    use crate::parakeet::TextSegment;
    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    /// `start_blocking` needs a running app, so this reads the source: every end request goes
    /// through `end_meeting`, which records a failure; a discarded result leaves a meeting
    /// live on the hive with nothing in the diagnostics log.
    #[test]
    fn no_meeting_end_result_is_discarded() {
        let source = include_str!("session.rs");
        let code = source.split("mod tests {").next().unwrap();
        assert!(!code.contains("let _ = hive.end("));
    }

    /// `stop_session` does nothing without a stored session, so a thread that ends the capture
    /// before the store is ignored (#444). `start_blocking` needs a running app, so this reads
    /// the source. `"\n}"` ends the function with either line ending.
    #[test]
    fn the_session_is_stored_before_any_worker_thread_starts() {
        let source = include_str!("session.rs");
        let body = source.split("fn start_blocking(").nth(1).unwrap();
        let body = body.split("\n}").next().unwrap();
        let stored = body.find("Some(Session {").unwrap();
        for worker in [
            "spawn_turn(",
            "spawn_reader(",
            "spawn_sender(",
            "spawn_speaker(",
            "spawn_replies(",
        ] {
            assert!(body.find(worker).unwrap() > stored, "{worker}");
        }
        // An early return past the store would leave a session nothing ever stops.
        let after = &body[stored..];
        assert!(!after.contains('?') && !after.contains("return "));
    }

    /// The person asked for local transcription and it cannot run: the reader must end the
    /// session and read no further, so no audio is uploaded instead (#444). The reader needs
    /// a running app and a real engine, so this reads the source, like the tests above.
    #[test]
    fn a_local_transcription_failure_ends_the_session_before_any_audio_is_read() {
        let source = include_str!("session.rs");
        let code = source.split("mod tests {").next().unwrap();
        let arm = code
            .split("Err(e) => {")
            .find(|arm| arm.contains("local transcription stopped"))
            .unwrap();
        let arm = arm.split("\n            }\n").next().unwrap();
        let emitted = arm.find("app.emit(\"capture-error\"").unwrap();
        let recorded = arm.find("\"local transcription\"").unwrap();
        let stopped = arm.find("stop_session(&app, true)").unwrap();
        let returned = arm.find("return;").unwrap();
        assert!(emitted < stopped && recorded < stopped && stopped < returned);
        let reads = code.find("audio::read_frame").unwrap();
        assert!(code.find("local transcription stopped").unwrap() < reads);
    }

    /// The hive ended the meeting — the host closed it, or the hive expired it — and the replies
    /// poller is the only thing that stops the capture on the companion side (#618): the branch
    /// answers the runbook's "The meeting ended on your hive. Capture stopped." promise, and a
    /// regressed one would leave a meeting the hive ended capturing indefinitely — the helper
    /// still recording, the microphone hot, the "Betty is listening" indicator on for a meeting
    /// that no longer exists. The poller needs a running app, so this reads the source, like the
    /// tests above.
    #[test]
    fn a_poll_that_says_the_meeting_is_no_longer_live_stops_the_capture() {
        let source = include_str!("session.rs");
        let code = source.split("mod tests {").next().unwrap();
        let poller = code
            .split("fn spawn_replies(")
            .nth(1)
            .unwrap()
            .split("\nfn ")
            .next()
            .unwrap();
        // The marker's own `!=` pins the condition's direction: a poll the hive answers `live`
        // must not end the meeting.
        let ended = poller
            .split("if r.state != \"live\" {")
            .nth(1)
            .unwrap()
            .split("Err(e) => {")
            .next()
            .unwrap();
        let emitted = ended.find("app.emit(\"meeting-ended\", r.state)").unwrap();
        // `false`: the hive already ended this meeting, so the stop must not tell it to again.
        let stopped = ended.find("stop_session(&app, false)").unwrap();
        let returned = ended.find("return;").unwrap();
        assert!(emitted < stopped && stopped < returned);
    }

    /// Same reason, same method (#451): the end must go through the client that started the
    /// meeting. `end_meeting` rebuilding one reads the settings and the credential store as they
    /// are when the meeting ends, so a keyring that locked during a long meeting made the end a
    /// silent no-op — no request, no `end meeting` line, nothing retried — and a hive URL changed
    /// in Settings sent the end to the new hive, leaving the meeting live on the one that held
    /// it. The function takes the start client as its argument, so this only has to keep it from
    /// rebuilding one.
    #[test]
    fn the_end_goes_through_the_client_that_started_the_meeting() {
        let source = include_str!("session.rs");
        let code = source.split("mod tests {").next().unwrap();
        let end = code
            .split("fn end_meeting")
            .nth(1)
            .unwrap()
            .split("\nfn ")
            .next()
            .unwrap();
        assert!(
            !end.contains("client("),
            "end_meeting uses the client that started the meeting, not one rebuilt at the end"
        );
    }

    /// The end-meeting retry (#368) outlives the capture it belongs to: `stop_session` ends the
    /// meeting before it clears the capture ordinal, and the retry thread can still be writing
    /// its final-failure line up to `OUTAGE_HOLD` later, after the ordinal was cleared or a
    /// newer call took it (#518). Both `end meeting` lines must therefore carry the ordinal the
    /// meeting was captured under — pinned when `end_meeting` is called, not read from whichever
    /// capture is live when the line is written — or the runbook's one trail splits across two
    /// calls, exactly the confusion the ordinal exists to end (#588). Needs a running app, so
    /// this reads the source, like the tests above.
    #[test]
    fn the_end_meeting_trail_keeps_its_capture_ordinal() {
        let source = include_str!("session.rs");
        let code = source.split("mod tests {").next().unwrap();
        let end = code
            .split("fn end_meeting")
            .nth(1)
            .unwrap()
            .split("\nfn ")
            .next()
            .unwrap();
        assert!(
            end.contains("capture: Option<u32>"),
            "end_meeting takes the capture ordinal the meeting belongs to"
        );
        assert_eq!(
            end.matches("record_fault_of_capture").count(),
            2,
            "both end-meeting lines pin their capture ordinal instead of reading the live one"
        );
        assert!(
            !end.contains("record_fault("),
            "a plain record_fault would attribute the line to whichever call is live"
        );
        let stop = code
            .split("fn stop_session")
            .nth(1)
            .unwrap()
            .split("\nfn ")
            .next()
            .unwrap();
        assert!(
            stop.contains("Some(session.capture)"),
            "stop_session hands end_meeting the session's own ordinal"
        );
        // The helper-spawn-failure path: no capture ever began, so its trail stays unattributed.
        assert!(
            code.contains("end_meeting(&app, hive, &meeting.id, None)"),
            "the start-failure end is pinned to no capture"
        );
    }

    /// The session's worker threads outlive the capture they belong to (#612): `stop_session`
    /// clears the live ordinal without joining them and frees the slot before its teardown, so
    /// the sender's post-Stop drain through an outage — its per-item losses and the counted
    /// `losses.finish()` / `gaps.finish()` summaries — the speaker's not-played report, the turn
    /// reporter's in-flight hint and the helper-log reader all write after `end_capture`, or
    /// while a newer call is live. The start therefore pins its thread to the new ordinal before
    /// it starts any worker, and every worker starts through `diagnostics::spawn`, which carries
    /// that pin onto the new thread; the only plain `thread::spawn` left is the end-meeting retry,
    /// which pins its lines explicitly (#588, the test above). Needs a running app, so this reads
    /// the source, like the tests above.
    #[test]
    fn the_session_workers_keep_their_capture_ordinal() {
        let source = include_str!("session.rs");
        let code = source.split("mod tests {").next().unwrap();
        let body = |name: &str| {
            let after = code.split(&format!("fn {name}(")).nth(1).expect("defined");
            after.split("\nfn ").next().unwrap()
        };
        for worker in [
            "spawn_helper_log",
            "spawn_reader",
            "spawn_sender",
            "spawn_turn",
            "spawn_speaker",
            "spawn_replies",
        ] {
            assert!(
                body(worker).contains("diagnostics::spawn(move ||"),
                "{worker} starts its thread with the start's capture pin"
            );
        }
        assert_eq!(code.matches("diagnostics::spawn(").count(), 6);
        assert_eq!(
            code.matches("thread::spawn(").count(),
            1,
            "a new thread here starts through diagnostics::spawn (and this test learns its name)"
        );
        assert!(body("end_meeting").contains("thread::spawn(move ||"));
        // The start pins the session's own ordinal before it starts any worker.
        let start = body("start_blocking");
        let pin = start
            .find("let _pin = diagnostics::pin_capture(capture);")
            .expect("the start pins the capture it began");
        assert!(
            start
                .find("let capture = diagnostics::begin_capture();")
                .unwrap()
                < pin
        );
        for spawn in [
            "spawn_helper_log(",
            "spawn_turn(",
            "spawn_reader(",
            "spawn_sender(",
            "spawn_speaker(",
            "spawn_replies(",
        ] {
            assert!(
                start.find(spawn).unwrap() > pin,
                "{spawn} starts under the pin"
            );
        }
    }

    /// The filter-tail flush drops through the same handling as the in-loop path (#580): its
    /// `try_send` errors used to be discarded with `let _ =`, so a capture that ended while the
    /// send queue was full — exactly the slow-failing outage the queue stays full through — lost
    /// its last audio, or a final utterance's text, with no warning, no diagnostics line and no
    /// owed silence, the one drop path that broke #285's and #345's invariant. The reader needs
    /// a running app, so this reads the source, like the tests above.
    #[test]
    fn the_flush_tails_drop_through_the_in_loop_handling() {
        let source = include_str!("session.rs");
        let code = source.split("mod tests {").next().unwrap();
        let flush = code
            .split("Filters buffer up to one 32 ms window")
            .nth(1)
            .unwrap()
            .split("let reason = ||")
            .next()
            .unwrap();
        assert!(
            !flush.contains("let _ = tx.try_send("),
            "a queue-full drop in the flush tails must not be discarded silently (#580)"
        );
        assert!(
            flush.contains("queue_audio(&tx, channel, chunk, &mut dropped)"),
            "a dropped flush-tail chunk is owed as digital silence like the in-loop ones (#285)"
        );
        assert!(
            flush.contains("\"queue text segment\"") && flush.contains("\"queue audio\""),
            "flush-tail drops warn the window and log through the coalesced LossLog (#345)"
        );
        assert_eq!(
            flush.matches("queue_losses.finish()").count(),
            1,
            "a run of flush drops is summarized before the last parts block on a full queue"
        );
    }

    #[test]
    fn a_local_pipeline_that_fails_to_build_is_not_the_upload_route() {
        let failed = local_pipeline(Some(()), |()| Err::<(), _>("no segmenter".to_string()));
        assert_eq!(failed, Err("no segmenter".to_string()));
        let off = local_pipeline(None::<()>, |()| Ok::<(), String>(()));
        assert_eq!(off, Ok(None));
    }

    #[test]
    fn a_second_start_is_refused_while_one_is_in_flight() {
        let starting = Arc::new(AtomicBool::new(false));
        let first = reserve_start(&starting).expect("first start reserves the slot");
        assert!(reserve_start(&starting).is_none());
        drop(first);
        assert!(reserve_start(&starting).is_some());
    }

    #[test]
    fn only_helper_log_lines_reach_the_window() {
        assert_eq!(
            helper_log_line(
                "quorum-capture: microphone access denied: capturing the call audio only\r\n"
            ),
            Some("microphone access denied: capturing the call audio only")
        );
        assert_eq!(
            helper_log_line(r#"{"event":"capturing","bundle_id":"us.zoom.xos"}"#),
            None
        );
        assert_eq!(helper_log_line("quorum-capture:   "), None);
        assert_eq!(helper_log_line("thread panicked"), None);
    }

    #[test]
    fn a_helper_panic_line_reaches_the_window() {
        // The helpers' panic hook (#346, capture/common/src/stdio.rs) logs a crash as one
        // prefixed line, so it passes this filter and becomes the reason appended to
        // `the capture stopped` instead of being dropped like Rust's default panic output.
        let line = "quorum-capture: panic in thread 'call' at pipewire.rs:212:9: recorder died";
        assert_eq!(
            helper_log_line(line),
            Some("panic in thread 'call' at pipewire.rs:212:9: recorder died")
        );
    }

    #[test]
    fn a_stopped_capture_names_the_helpers_last_reason() {
        assert_eq!(capture_stopped(None), CAPTURE_STOPPED);
        assert_eq!(
            capture_stopped(Some("call audio stopped: device removed")),
            format!("{CAPTURE_STOPPED}: call audio stopped: device removed")
        );
    }
    #[test]
    fn a_helper_that_stops_on_its_own_ends_the_session() {
        assert_eq!(
            stopped_on_its_own(false, || Some("the meeting app quit".to_string())),
            Some(format!("{CAPTURE_STOPPED}: the meeting app quit"))
        );
        assert_eq!(
            stopped_on_its_own(false, || None),
            Some(CAPTURE_STOPPED.to_string())
        );
    }

    #[test]
    fn a_late_poll_answer_after_stop_is_ignored() {
        assert!(!poll_applies(true));
        assert!(poll_applies(false));
    }

    #[test]
    fn a_streak_of_failed_polls_warns_once_until_the_hive_answers() {
        let start = Instant::now();
        let mut outage = Outage::default();
        assert!(
            announces_poll_failure(&mut outage, start),
            "the streak's first failed poll warns"
        );
        // The hive stays unreachable through the two-minute hold (#266) and past it without
        // end: one warning and one diagnostics line, not one per 2-second poll (#375).
        for poll in 1..=90 {
            assert!(!announces_poll_failure(
                &mut outage,
                start + Duration::from_secs(2 * poll)
            ));
        }
        outage.reached();
        let later = start + Duration::from_secs(300);
        assert!(
            announces_poll_failure(&mut outage, later),
            "a failure after the hive answered is a new streak and warns again"
        );
    }

    #[test]
    fn a_requested_stop_is_left_alone() {
        assert_eq!(
            stopped_on_its_own(true, || panic!("the last log is not read")),
            None
        );
    }

    #[test]
    fn a_local_model_failure_at_start_records_one_sanitized_line() {
        // #425: the model's download or load is the most likely start failure for a person who
        // turned local transcription on; the window shows the raw error, and this is the log's
        // line for it — the same component and kind as the mid-capture failure, its own
        // operation so the two are told apart.
        let (component, kind, operation) = local_model_fault();
        assert_eq!(component, Component::Capture);
        assert_eq!(kind, Kind::Internal);
        assert_eq!(operation, "local model");
        // A download error can carry the model's URL; the record must not.
        let record = Record::new(
            component,
            kind,
            operation,
            "model.onnx: error sending request for url (https://huggingface.co/parakeet)",
            "0.3.0",
        );
        assert_eq!(record.component, "capture");
        assert_eq!(record.kind, "internal");
        assert_eq!(record.operation, "local model");
        assert!(!record.error.contains("huggingface.co"));
        assert!(record.error.contains("[url]"));
    }

    #[test]
    fn a_hive_without_the_turn_route_is_not_a_fault() {
        let status = |status| HiveError::Status {
            status,
            message: "not found".into(),
        };
        assert!(route_missing(&status(404)));
        assert!(route_missing(&status(405)));
        assert!(!route_missing(&status(500)));
        assert!(!route_missing(&status(403)));
        assert!(!route_missing(&HiveError::Network("timed out".into())));
        assert!(!route_missing(&HiveError::Gap { expected: 3 }));
    }

    fn segment() -> Outbound {
        Outbound::Text(TextSegment {
            channel: Channel::Mic,
            seq: 0,
            start_ms: 0,
            end_ms: 99,
            speech_end_ms: 90,
            text: String::new(),
        })
    }

    #[test]
    fn the_first_missing_route_on_a_text_segment_writes_one_capability_line() {
        let no_such_route = |status| HiveError::Status {
            status,
            message: "no such route".into(),
        };
        let audio = || Outbound::Audio(Channel::Mic, Vec::new());
        // The first "no such route" on a text segment names the missing capability...
        assert!(segments_unsupported_note(
            false,
            &segment(),
            &no_such_route(404)
        ));
        // ...once per session...
        assert!(!segments_unsupported_note(
            true,
            &segment(),
            &no_such_route(404)
        ));
        // ...never for an audio chunk: that route is the contract's oldest one.
        assert!(!segments_unsupported_note(
            false,
            &audio(),
            &no_such_route(404)
        ));
        // Any other answer is an ordinary fault, not a missing capability.
        let refused = |status| HiveError::Status {
            status,
            message: "nope".into(),
        };
        assert!(!segments_unsupported_note(false, &segment(), &refused(403)));
        assert!(!segments_unsupported_note(false, &segment(), &refused(500)));
        assert!(!segments_unsupported_note(
            false,
            &segment(),
            &HiveError::Network("timed out".into())
        ));
    }

    #[test]
    fn the_capability_lines_name_their_feature() {
        // The runbook sends support to the diagnostics log for these lines, so each has to name
        // the feature it disables: a message that only restates the status answers nothing.
        for line in [TURN_SIGNAL_UNSUPPORTED, TEXT_SEGMENTS_UNSUPPORTED] {
            assert!(line.starts_with("the hive"), "{line}");
        }
        assert!(TURN_SIGNAL_UNSUPPORTED.contains("turn signal"));
        assert!(TEXT_SEGMENTS_UNSUPPORTED.contains("text segments"));
        assert_ne!(TURN_SIGNAL_UNSUPPORTED, TEXT_SEGMENTS_UNSUPPORTED);
    }

    #[test]
    fn the_turn_worker_records_its_stop() {
        // The turn worker is the one network worker with no retry: a failed report ends it for
        // the meeting. The runbooks send support to a line naming that stop (#616), so the line
        // must name the signal and the stop, differ from the old-hive capability line, and be
        // written in the branch that returns after the failure's own line.
        assert!(TURN_SIGNAL_STOPPED.contains("turn signal"));
        assert!(TURN_SIGNAL_STOPPED.contains("stopped for this meeting"));
        assert_ne!(TURN_SIGNAL_STOPPED, TURN_SIGNAL_UNSUPPORTED);
        let source = include_str!("session.rs");
        let code = source.split("mod tests {").next().unwrap();
        let worker = code
            .split("fn spawn_turn(")
            .nth(1)
            .and_then(|rest| rest.split("\nfn ").next())
            .expect("spawn_turn is in session.rs");
        let failure = worker
            .split("let (kind, status, error) = hive_fault(&e);")
            .nth(1)
            .expect("the non-route-missing branch");
        let stop = failure
            .find("TURN_SIGNAL_STOPPED")
            .expect("the stop is recorded");
        let end = failure.find("return;").expect("the branch returns");
        assert!(
            stop < end,
            "the stop line is written before the worker returns"
        );
    }

    fn unreachable() -> LossKey {
        LossKey {
            kind: Kind::Network,
            status: None,
            error: "cannot reach the hive".into(),
        }
    }

    fn untrusted() -> LossKey {
        LossKey {
            kind: Kind::Network,
            status: None,
            error: "cannot trust the hive's certificate".into(),
        }
    }

    #[test]
    fn a_long_outage_logs_its_first_loss_and_one_counted_summary_per_channel() {
        // #345: two lines a second for a sustained loss filled the bounded log and evicted the
        // outage's onset; now the first loss is logged as before and the rest are counted.
        let mut log = LossLog::default();
        let mut lines = Vec::new();
        for second in 0..100u32 {
            let at = format!("t{second}");
            for channel in [Channel::Call, Channel::Mic] {
                lines.extend(log.lost(channel, "audio send", unreachable(), 0, &at));
            }
        }
        assert_eq!(lines.len(), 2, "one first-loss line per channel: {lines:?}");
        assert!(lines.iter().all(|l| l.error == "cannot reach the hive"));
        assert!(lines.iter().all(|l| l.kind == Kind::Network));
        // The hive answers the call channel: its run is summarized, the mic's goes on.
        let call = log.reached(Channel::Call);
        assert_eq!(
            call,
            vec![LossLine {
                kind: Kind::Network,
                operation: "audio send",
                error: "call: 99 more chunks lost from t1 to t99: cannot reach the hive".into(),
                attempt: 0,
                status: None,
            }]
        );
        assert!(log.reached(Channel::Call).is_empty(), "summarized once");
        // The person gives up before the hive answers the mic: Stop still writes its count.
        let mic = log.finish();
        assert_eq!(mic.len(), 1);
        assert_eq!(
            mic[0].error,
            "mic: 99 more chunks lost from t1 to t99: cannot reach the hive"
        );
        assert!(log.finish().is_empty());
    }

    #[test]
    fn a_single_loss_writes_no_summary() {
        let mut log = LossLog::default();
        let first = log.lost(Channel::Mic, "text segment", unreachable(), 3, "t0");
        assert_eq!(first.len(), 1);
        assert_eq!(
            first[0].attempt, 3,
            "the first loss keeps its fields as before"
        );
        assert_eq!(first[0].operation, "text segment");
        assert!(log.reached(Channel::Mic).is_empty());
        // After the run ended, the next loss starts a new run with its own first line.
        assert_eq!(
            log.lost(Channel::Mic, "text segment", unreachable(), 0, "t9")
                .len(),
            1
        );
    }

    #[test]
    fn queue_full_drops_log_their_first_line_and_one_counted_summary() {
        // A slow-failing outage keeps the send queue full, so the reader drops about two
        // chunks a second; those lines coalesce like the sender's losses (#345).
        let full = || LossKey {
            kind: Kind::Internal,
            status: None,
            error: QUEUE_FULL.to_string(),
        };
        let mut log = LossLog::default();
        let first = log.lost(Channel::Mic, "queue audio", full(), 0, "t0");
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].error, QUEUE_FULL);
        for i in 1..=5 {
            assert!(log
                .lost(Channel::Mic, "queue audio", full(), 0, &format!("t{i}"))
                .is_empty());
        }
        let text = log.lost(Channel::Mic, "queue text segment", full(), 0, "t6");
        assert_eq!(text.len(), 1, "text drops are their own run");
        log.lost(Channel::Mic, "queue text segment", full(), 0, "t7");
        let lines = log.reached(Channel::Mic);
        assert_eq!(lines.len(), 2);
        assert_eq!(
            lines[0].error,
            format!("mic: 5 more chunks lost from t1 to t5: {QUEUE_FULL}")
        );
        assert_eq!(
            lines[1].error,
            format!("mic: 1 more segment lost from t7 to t7: {QUEUE_FULL}")
        );
    }

    #[test]
    fn a_changed_fault_ends_the_run_and_logs_its_own_first_line() {
        let mut log = LossLog::default();
        log.lost(Channel::Call, "audio send", unreachable(), 0, "t0");
        log.lost(Channel::Call, "audio send", unreachable(), 0, "t1");
        let lines = log.lost(Channel::Call, "audio send", untrusted(), 0, "t2");
        assert_eq!(lines.len(), 2);
        assert_eq!(
            lines[0].error,
            "call: 1 more chunk lost from t1 to t1: cannot reach the hive"
        );
        assert_eq!(lines[1].error, "cannot trust the hive's certificate");
        // Audio and text segments on one channel are separate runs, so interleaving them does
        // not end either run.
        assert_eq!(
            log.lost(Channel::Call, "text segment", untrusted(), 0, "t3")
                .len(),
            1
        );
        assert!(log
            .lost(Channel::Call, "audio send", untrusted(), 0, "t4")
            .is_empty());
        let rest = log.finish();
        assert_eq!(rest.len(), 1, "the text run lost only its first: {rest:?}");
        assert_eq!(
            rest[0].error,
            "call: 1 more chunk lost from t4 to t4: cannot trust the hive's certificate"
        );
    }

    #[test]
    fn a_run_writes_a_checkpoint_summary_so_a_crash_keeps_its_count() {
        let mut log = LossLog::default();
        let mut lines = Vec::new();
        for i in 0..=(2 * LOSS_SUMMARY_EVERY) {
            lines.extend(log.lost(
                Channel::Mic,
                "audio send",
                unreachable(),
                0,
                &format!("t{i}"),
            ));
        }
        assert_eq!(lines.len(), 3, "first line and two checkpoints: {lines:?}");
        assert_eq!(
            lines[1].error,
            format!(
                "mic: {LOSS_SUMMARY_EVERY} more chunks lost from t1 to t{LOSS_SUMMARY_EVERY}: \
                 cannot reach the hive"
            )
        );
        assert!(
            log.finish().is_empty(),
            "nothing counted since the checkpoint"
        );
    }

    #[test]
    fn gap_answers_log_their_first_line_and_one_counted_summary_per_channel() {
        // #595: a hive that keeps disagreeing answers one 409 per round trip, and the resync's
        // immediate resend made that one diagnostics line per round trip; now the first is
        // logged as before and the rest are counted.
        let mut log = GapLog::default();
        let mut lines = Vec::new();
        for second in 0..100u32 {
            let at = format!("t{second}");
            // A persistent disagreement names a different expected sequence on every answer;
            // the run counts the answers anyway.
            let expected = 57 + second;
            lines.extend(log.resync(
                Channel::Call,
                "audio send",
                format!("chunk out of order; the hive expects {expected}"),
                &at,
            ));
        }
        assert_eq!(
            lines.len(),
            1,
            "one first line for the whole run: {lines:?}"
        );
        assert_eq!(
            lines[0],
            GapLine {
                operation: "audio send",
                error: "chunk out of order; the hive expects 57".into(),
            }
        );
        // The hive takes the call channel's audio again: the run is summarized, once.
        let call = log.reached(Channel::Call);
        assert_eq!(
            call,
            vec![GapLine {
                operation: "audio send",
                error: "call: 99 more chunks out of order from t1 to t99".into(),
            }]
        );
        assert!(log.reached(Channel::Call).is_empty(), "summarized once");
    }

    #[test]
    fn a_run_answered_once_writes_no_summary_and_stop_keeps_the_count() {
        let mut log = GapLog::default();
        let first = log.resync(
            Channel::Mic,
            "text segment",
            "segment out of order; the hive expects 4".into(),
            "t0",
        );
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].operation, "text segment");
        // The hive takes the mic's segments again: a run answered once has no count to name.
        assert!(log.reached(Channel::Mic).is_empty());
        // The next disagreement starts a run of its own, and the person stops before the hive
        // agrees again: Stop still writes the pending count.
        let again = log.resync(
            Channel::Mic,
            "text segment",
            "segment out of order; the hive expects 9".into(),
            "t1",
        );
        assert_eq!(again.len(), 1, "the new run's own first line");
        log.resync(
            Channel::Mic,
            "text segment",
            "segment out of order; the hive expects 15".into(),
            "t2",
        );
        assert_eq!(
            log.finish(),
            vec![GapLine {
                operation: "text segment",
                error: "mic: 1 more segment out of order from t2 to t2".into(),
            }]
        );
        assert!(log.finish().is_empty());
    }

    #[test]
    fn a_persistent_disagreement_writes_a_checkpoint_summary() {
        // Like a loss run (#345), a gap run still going writes its count every
        // LOSS_SUMMARY_EVERY answers, so a crash or a killed app keeps the evidence.
        let mut log = GapLog::default();
        let mut lines = Vec::new();
        for i in 0..=(2 * LOSS_SUMMARY_EVERY) {
            lines.extend(log.resync(
                Channel::Call,
                "audio send",
                format!("chunk out of order; the hive expects {i}"),
                &format!("t{i}"),
            ));
        }
        assert_eq!(lines.len(), 3, "first line and two checkpoints: {lines:?}");
        let every = LOSS_SUMMARY_EVERY;
        assert_eq!(
            lines[1].error,
            format!("call: {every} more chunks out of order from t1 to t{every}")
        );
        assert!(
            log.finish().is_empty(),
            "nothing counted since the checkpoint"
        );
    }

    /// Both gap-resync branches need a running app and a disagreeing hive to drive, so this
    /// reads the source, like the tests above: each resync must go through the `GapLog`
    /// coalescer rather than `record_fault` directly, and must wait `RETRY_DELAY` before the
    /// resend — without the delay, a persistently disagreeing sequence spun the sender at
    /// round-trip speed, one uncoalesced line per answer (#595).
    #[test]
    fn the_gap_resyncs_coalesce_and_wait_before_the_resend() {
        let source = include_str!("session.rs");
        let code = source.split("mod tests {").next().unwrap();
        let branches = code
            .split("Err(HiveError::Gap { expected }) if expected != *seq => {")
            .skip(1)
            .collect::<Vec<_>>();
        assert_eq!(
            branches.len(),
            2,
            "the send loop and the owed-silence payment each resync once per gap answer"
        );
        for branch in branches {
            // The gap arm ends where the network arm begins.
            let arm = branch.split("Err(HiveError::Network(_))").next().unwrap();
            assert!(
                arm.contains("gaps.resync("),
                "the resync goes through the GapLog coalescer (#595)"
            );
            assert!(
                arm.contains("thread::sleep(RETRY_DELAY)"),
                "the resend waits, so a persistent disagreement cannot spin the sender (#595)"
            );
            assert!(
                !arm.contains("record_fault("),
                "an uncoalesced line per answer is the flood #595 fixes"
            );
        }
    }

    #[test]
    fn a_network_outage_is_held_until_the_hold_runs_out() {
        let start = Instant::now();
        let mut outage = Outage::default();
        assert!(outage.holds(start, false), "a first failure is held");
        assert!(outage.failed(start), "the first failure starts the outage");
        assert!(!outage.failed(start + Duration::from_secs(5)));
        // Well past the old three retries (about 2 s), the chunk is still held.
        assert!(outage.holds(start + Duration::from_secs(60), false));
        assert!(outage.holds(start + OUTAGE_HOLD - Duration::from_millis(1), false));
        assert!(!outage.holds(start + OUTAGE_HOLD, false));
    }

    #[test]
    fn nothing_is_held_once_the_person_stopped() {
        let start = Instant::now();
        let mut outage = Outage::default();
        assert!(!outage.holds(start, true));
        outage.failed(start);
        assert!(!outage.holds(start + Duration::from_secs(1), true));
    }

    #[test]
    fn only_a_network_failure_or_a_gateway_status_retries_the_end() {
        // The hive answering anything itself settles the meeting's fate, and a trust failure is
        // the certificate (#282): neither is retried. A gateway status comes from a proxy in
        // front of a hive that did not process the request (#460), so like an unreachable hive
        // it is retried: a hive restart or redeploy looks like connection errors followed by
        // gateway statuses.
        assert!(end_retries(&HiveError::Network("timed out".into())));
        for status in [502, 503, 504] {
            assert!(
                end_retries(&HiveError::Status {
                    status,
                    message: "bad gateway".into(),
                }),
                "a {status} from a proxy is retried"
            );
        }
        let ended = HiveError::Status {
            status: 409,
            message: "ended".into(),
        };
        assert!(!end_retries(&ended));
        // A status the hive itself answered is its verdict, gateway or not.
        for status in [401, 403, 404, 500] {
            assert!(
                !end_retries(&HiveError::Status {
                    status,
                    message: "refused".into(),
                }),
                "a {status} from the hive settles the meeting"
            );
        }
        assert!(!end_retries(&HiveError::Trust("unknown issuer".into())));
        assert!(!end_retries(&HiveError::Gap { expected: 3 }));
        assert!(!end_retries(&HiveError::Config("no token".into())));
    }

    #[test]
    fn the_end_is_retried_until_a_retry_reaches_the_hive() {
        let mut calls = 0;
        let end = || {
            calls += 1;
            if calls < 3 {
                Err(HiveError::Network("timed out".into()))
            } else {
                Ok(())
            }
        };
        let outcome = retry_end(
            Instant::now(),
            Duration::from_secs(10),
            Duration::from_millis(1),
            end,
        );
        assert!(outcome.is_none(), "the third retry ends the meeting");
        assert_eq!(calls, 3);
    }

    #[test]
    fn a_hive_answer_ends_the_end_retrying() {
        let mut calls = 0;
        let end = || {
            calls += 1;
            Err(HiveError::Status {
                status: 409,
                message: "ended".into(),
            })
        };
        let outcome = retry_end(
            Instant::now(),
            Duration::from_secs(10),
            Duration::from_millis(1),
            end,
        );
        assert!(
            matches!(outcome, Some((HiveError::Status { status: 409, .. }, 1))),
            "the hive's answer ends the retrying, got {outcome:?}"
        );
        assert_eq!(calls, 1, "a settled meeting is not asked again");
    }

    #[test]
    fn a_gateway_status_does_not_end_the_end_retrying() {
        // A hive restart or redeploy looks like connection errors followed by gateway statuses
        // (#460): a retry that started on a connection error must ride out the `502`s too.
        let mut calls = 0;
        let end = || {
            calls += 1;
            match calls {
                1 => Err(HiveError::Network("timed out".into())),
                2 => Err(HiveError::Status {
                    status: 502,
                    message: "bad gateway".into(),
                }),
                _ => Ok(()),
            }
        };
        let outcome = retry_end(
            Instant::now(),
            Duration::from_secs(10),
            Duration::from_millis(1),
            end,
        );
        assert!(outcome.is_none(), "the retry rides out the gateway status");
        assert_eq!(calls, 3);
    }

    #[test]
    fn the_end_retrying_stops_at_the_hold() {
        let end = || Err(HiveError::Network("timed out".into()));
        let outcome = retry_end(
            Instant::now(),
            Duration::from_millis(25),
            Duration::from_millis(1),
            end,
        );
        match outcome {
            Some((HiveError::Network(_), attempt)) => assert!(attempt >= 1),
            other => panic!("the hold ends the retrying with the last failure, got {other:?}"),
        }
    }

    #[test]
    fn an_outage_warns_its_loss_once_and_a_reply_ends_it() {
        let start = Instant::now();
        let mut outage = Outage::default();
        outage.failed(start);
        assert!(outage.first_loss());
        assert!(
            !outage.first_loss(),
            "one window warning per outage, not per chunk"
        );
        outage.reached();
        // The next outage is held again from its own start and warns again.
        let later = start + OUTAGE_HOLD * 2;
        assert!(outage.holds(later, false));
        assert!(outage.failed(later));
        assert!(outage.holds(later + Duration::from_secs(60), false));
        assert!(outage.first_loss());
    }

    #[test]
    fn audio_behind_unpaid_silence_is_owed_not_sent() {
        let mut lost = LostAudio::default();
        let audio = Outbound::Audio(Channel::Mic, vec![1u8; 100]);
        assert!(
            defer_behind_debt(&mut lost, &audio),
            "audio waits behind the debt"
        );
        assert_eq!(
            lost.owed(Channel::Mic),
            100,
            "and is owed as silence in its turn"
        );
        assert_eq!(lost.owed(Channel::Call), 0, "per channel");
    }

    #[test]
    fn gap_seconds_follow_the_bytes_paid() {
        assert_eq!(span_seconds(3 * CHUNK_BYTES), 3);
        assert_eq!(
            span_seconds(2 * CHUNK_BYTES + 9),
            2,
            "a sliver is not a second"
        );
        assert_eq!(span_seconds(9), 1, "any span shows at least a second");
    }

    #[test]
    fn lost_audio_is_paid_in_full_seconds_then_the_remainder() {
        let mut lost = LostAudio::default();
        assert_eq!(lost.owed(Channel::Mic), 0);
        assert!(lost.next_chunk(Channel::Mic).is_none(), "nothing owed");
        // Two seconds and a short tail (a flush chunk): full one-second chunks, then the rest.
        lost.owe(Channel::Mic, 2 * CHUNK_BYTES + 9);
        assert_eq!(
            lost.next_chunk(Channel::Mic),
            Some(vec![0u8; CHUNK_BYTES]),
            "a full one-second chunk while more is owed"
        );
        assert_eq!(lost.next_chunk(Channel::Mic), Some(vec![0u8; CHUNK_BYTES]));
        assert_eq!(
            lost.next_chunk(Channel::Mic),
            Some(vec![0u8; 9]),
            "the tail"
        );
        assert_eq!(lost.owed(Channel::Mic), 0);
        // Each channel is owed on its own clock.
        assert_eq!(lost.owed(Channel::Call), 0);
    }

    #[test]
    fn undelivered_silence_is_owed_again() {
        let mut lost = LostAudio::default();
        lost.owe(Channel::Call, CHUNK_BYTES);
        let silence = lost.next_chunk(Channel::Call).expect("owed");
        assert_eq!(lost.owed(Channel::Call), 0);
        lost.reowe(Channel::Call, silence.len());
        assert_eq!(lost.owed(Channel::Call), CHUNK_BYTES as u64);
    }

    #[test]
    fn a_dropped_chunk_is_paid_as_silence_ahead_of_newer_audio() {
        let (tx, rx) = mpsc::sync_channel::<Outbound>(2);
        let mut dropped = LostAudio::default();
        // The queue takes two chunks...
        assert!(queue_audio(
            &tx,
            Channel::Mic,
            vec![1u8; CHUNK_BYTES],
            &mut dropped
        ));
        assert!(queue_audio(
            &tx,
            Channel::Mic,
            vec![2u8; CHUNK_BYTES],
            &mut dropped
        ));
        // ...but not the third: it is dropped and its span owed to the record (#285).
        assert!(!queue_audio(
            &tx,
            Channel::Mic,
            vec![3u8; CHUNK_BYTES],
            &mut dropped
        ));
        assert_eq!(dropped.owed(Channel::Mic), CHUNK_BYTES as u64);
        // Once the queue has room again, the owed silence is queued ahead of the newer audio.
        assert_eq!(
            rx.try_recv(),
            Ok(Outbound::Audio(Channel::Mic, vec![1u8; CHUNK_BYTES]))
        );
        assert_eq!(
            rx.try_recv(),
            Ok(Outbound::Audio(Channel::Mic, vec![2u8; CHUNK_BYTES]))
        );
        assert!(queue_audio(
            &tx,
            Channel::Mic,
            vec![4u8; CHUNK_BYTES],
            &mut dropped
        ));
        assert_eq!(
            rx.try_recv(),
            Ok(Outbound::Audio(Channel::Mic, vec![0u8; CHUNK_BYTES])),
            "the lost span is paid as digital silence first"
        );
        assert_eq!(
            rx.try_recv(),
            Ok(Outbound::Audio(Channel::Mic, vec![4u8; CHUNK_BYTES]))
        );
        assert_eq!(dropped.owed(Channel::Mic), 0);
    }

    #[test]
    fn owed_silence_waits_when_the_queue_is_still_full() {
        let (tx, rx) = mpsc::sync_channel::<Outbound>(1);
        let mut dropped = LostAudio::default();
        assert!(queue_audio(
            &tx,
            Channel::Call,
            vec![1u8; CHUNK_BYTES],
            &mut dropped
        ));
        // The queue fills: the next chunk is dropped and owed...
        assert!(!queue_audio(
            &tx,
            Channel::Call,
            vec![2u8; CHUNK_BYTES],
            &mut dropped
        ));
        // ...and when exactly one slot frees (the sender takes the first chunk), the silence takes it — the older loss is paid
        // first, so the newer audio is dropped and owed in its turn rather than jumping the
        // gap (#285: the timeline the hive rebuilds stays true).
        assert_eq!(
            rx.try_recv(),
            Ok(Outbound::Audio(Channel::Call, vec![1u8; CHUNK_BYTES])),
            "the sender takes the first chunk"
        );
        assert!(!queue_audio(
            &tx,
            Channel::Call,
            vec![3u8; CHUNK_BYTES],
            &mut dropped
        ));
        assert_eq!(
            rx.try_recv(),
            Ok(Outbound::Audio(Channel::Call, vec![0u8; CHUNK_BYTES])),
            "the freed slot pays the owed silence"
        );
        assert_eq!(
            dropped.owed(Channel::Call),
            CHUNK_BYTES as u64,
            "the newest audio is owed in its turn"
        );
        assert!(rx.try_recv().is_err(), "nothing else was queued");
    }
}
