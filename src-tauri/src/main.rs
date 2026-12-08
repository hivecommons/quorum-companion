//! Quorum Companion: lets hive's Betty listen to a call through the person's own meeting app.
//!
//! Flow (macOS and Windows): the capture helper's `detect` mode reports a meeting app starting to use the
//! microphone; the window comes forward with the hive's consent notice; only after the person
//! confirms the participants were told does the companion start a companion meeting on the hive
//! and run the helper's `capture` mode, streaming the app's audio and the microphone as one-second
//! PCM chunks. Betty's replies are polled into the window, and when a poll says `tone` the window
//! plays her listening chime (tone.rs) on this computer. When the person ticked "Let Betty speak"
//! for this meeting and chose an output device, her spoken replies are played into that device
//! (speech.rs) and reported back; anything not played falls back to chat. When the person turned
//! smart-turn on in Settings (off by default), each speaker pause is also scored on this computer
//! (turn.rs) and a confident end of turn is reported to the hive as an additive hint; whenever the
//! model cannot load or a score fails, the turn ends at the usual pause, as with it off. Stopping
//! (or the hive ending the meeting, e.g. "betty leave") stops the helper. A helper that stops on
//! its own (the meeting app quit, capture was refused, the helper crashed) ends the session like
//! Stop, so the meeting is ended on the hive too. Nothing is captured without that confirmation.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod denoise;
mod diagnostics;
mod hive;
mod settings;
mod smart_turn;
mod speech;
mod tone;
mod turn;

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use audio::{Channel, Chunker};
use diagnostics::{Component, Kind};
use hive::{Hive, HiveError, Speech, StartRequest};

const HELPER: &str = "quorum-capture";
/// What to check when the helper stops on its own.
#[cfg(target_os = "macos")]
const CAPTURE_STOPPED: &str =
    "the capture stopped (check Screen & System Audio Recording in System Settings)";
#[cfg(windows)]
const CAPTURE_STOPPED: &str =
    "the capture stopped (the meeting app quit, or Windows refused process loopback)";
#[cfg(not(any(target_os = "macos", windows)))]
const CAPTURE_STOPPED: &str = "the capture stopped";
/// Chunks waiting to be sent; at one second each this is two minutes of audio per channel.
const SEND_QUEUE: usize = 240;
const SEND_RETRIES: u32 = 3;
const RETRY_DELAY: Duration = Duration::from_millis(750);
const REPLIES_POLL: Duration = Duration::from_secs(2);
/// The prefix the capture helpers put on their stderr log lines; other stderr lines (such as the
/// `capturing` JSON event) are not meant for the person.
const HELPER_LOG_PREFIX: &str = "quorum-capture: ";
/// How long the reader waits for the helper's last log line once its stdout has closed.
const LAST_LOG_WAIT: Duration = Duration::from_secs(1);
const VAD_UNAVAILABLE: &str =
    "speech detection is unavailable; audio is sent without the speech filter";
const QUEUE_FULL: &str = "the hive is not keeping up; some audio was dropped";
/// Shown once when smart-turn cannot load, so the person knows turns end at the usual pause.
const SMART_TURN_UNAVAILABLE: &str = "smart-turn is unavailable; turns end at the usual pause";

struct Session {
    meeting_id: String,
    app: String,
    stop: Arc<AtomicBool>,
    helper: Child,
    /// Held open while capturing; the helper exits when it closes.
    helper_stdin: Option<ChildStdin>,
}

#[derive(Default)]
struct AppState {
    session: Mutex<Option<Session>>,
    /// Set while a start is in flight, from `start_capture` until `start_blocking` returns, so
    /// overlapping starts cannot each spawn a helper and orphan one of them.
    starting: Arc<AtomicBool>,
    detector: Mutex<Option<(Child, Option<ChildStdin>)>>,
}

/// Holds the start slot; releases it when dropped, on every exit from a start.
struct StartGuard(Arc<AtomicBool>);

impl Drop for StartGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// Claims the start slot, or `None` when another start is already in flight.
fn reserve_start(starting: &Arc<AtomicBool>) -> Option<StartGuard> {
    starting
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .ok()
        .map(|_| StartGuard(starting.clone()))
}

#[derive(Clone, Serialize)]
struct SettingsView {
    hive_url: String,
    host_name: String,
    offer_on_call: bool,
    listening_chime: bool,
    speech_device: String,
    noise_suppression: bool,
    vad_threshold: f32,
    smart_turn: bool,
    has_token: bool,
}

/// The listening chime for the window to play (tone.rs): mono signed 16-bit samples.
#[derive(Clone, Serialize)]
struct ToneView {
    sample_rate: u32,
    samples: Vec<i16>,
}

#[derive(Clone, Serialize)]
struct SessionView {
    meeting_id: String,
    app: String,
}

fn config_dir(app: &AppHandle) -> Result<PathBuf, String> {
    app.path().app_config_dir().map_err(|e| e.to_string())
}

fn helper_path() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    Ok(exe.with_file_name(format!("{HELPER}{}", std::env::consts::EXE_SUFFIX)))
}

/// The capture helper as a command; on Windows it runs without a console window.
fn helper_command() -> Result<Command, String> {
    #[allow(unused_mut)]
    let mut command = Command::new(helper_path()?);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    Ok(command)
}

fn spawn_helper(args: &[&str], stderr: Stdio) -> Result<Child, String> {
    helper_command()?
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(stderr)
        .spawn()
        .map_err(|e| format!("cannot start the capture helper: {e}"))
}

fn client(app: &AppHandle) -> Result<Hive, String> {
    let s = settings::load(&config_dir(app)?);
    if s.hive_url.is_empty() {
        return Err("set your hive URL first".into());
    }
    let token = settings::token(&s.hive_url).unwrap_or_default();
    Hive::new(&s.hive_url, &token).map_err(|e| e.to_string())
}

/// Appends one fault to the durable local log (diagnostics.rs); a diagnostics failure is ignored.
fn record_fault(
    app: &AppHandle,
    component: Component,
    kind: Kind,
    operation: &str,
    error: &str,
    attempt: u32,
    status: Option<u16>,
) {
    let Ok(dir) = app.path().app_data_dir() else {
        return;
    };
    let mut entry = diagnostics::Record::new(
        component,
        kind,
        operation,
        error,
        &app.package_info().version.to_string(),
    );
    entry.attempt = attempt;
    entry.status = status;
    let _ = diagnostics::record(&dir, &entry);
}

/// [`record_fault`] for a fault that is neither a retry nor an HTTP answer.
fn fault(app: &AppHandle, component: Component, kind: Kind, operation: &str, error: &str) {
    record_fault(app, component, kind, operation, error, 0, None);
}

/// How a hive error is recorded: the kind, the HTTP status when there is one, and a message that
/// carries no hive reply text, URL or token (the window still shows the full error).
fn hive_fault(e: &HiveError) -> (Kind, Option<u16>, String) {
    match e {
        HiveError::Gap { expected } => (
            Kind::Gap,
            None,
            format!("chunk out of order; the hive expects {expected}"),
        ),
        HiveError::Status { status, .. } => (
            Kind::Status,
            Some(*status),
            format!("hive answered {status}"),
        ),
        HiveError::Network(_) => (Kind::Network, None, "cannot reach the hive".to_string()),
        HiveError::Config(message) => (Kind::Config, None, message.clone()),
    }
}

/// The most recent faults recorded on this computer (diagnostics.rs), for support.
#[tauri::command]
fn recent_diagnostics(app: AppHandle) -> Result<Vec<diagnostics::Record>, String> {
    let dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
    Ok(diagnostics::recent(&dir, diagnostics::RECENT_LIMIT))
}

#[tauri::command]
fn get_settings(app: AppHandle) -> Result<SettingsView, String> {
    let s = settings::load(&config_dir(&app)?);
    let has_token = !s.hive_url.is_empty() && settings::token(&s.hive_url).is_some();
    Ok(SettingsView {
        hive_url: s.hive_url,
        host_name: s.host_name,
        offer_on_call: s.offer_on_call,
        listening_chime: s.listening_chime,
        speech_device: s.speech_device,
        noise_suppression: s.noise_suppression,
        vad_threshold: s.vad_threshold,
        smart_turn: s.smart_turn,
        has_token,
    })
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
fn save_settings(
    app: AppHandle,
    hive_url: String,
    host_name: String,
    offer_on_call: bool,
    listening_chime: bool,
    speech_device: String,
    noise_suppression: bool,
    vad_threshold: f32,
    smart_turn: bool,
    token: Option<String>,
) -> Result<SettingsView, String> {
    let url = hive::validate_base(&hive_url).map_err(|e| e.to_string())?;
    let dir = config_dir(&app)?;
    settings::save(
        &dir,
        &settings::Settings {
            hive_url: url.clone(),
            host_name: host_name.trim().to_string(),
            offer_on_call,
            listening_chime,
            speech_device: speech_device.trim().to_string(),
            noise_suppression,
            vad_threshold: vad_threshold.clamp(0.0, 1.0),
            smart_turn,
        },
    )?;
    if let Some(t) = token {
        settings::set_token(&url, &t)?;
    }
    get_settings(app)
}

#[tauri::command]
fn listening_tone() -> ToneView {
    ToneView {
        sample_rate: tone::TONE_RATE_HZ,
        samples: tone::render(),
    }
}

#[tauri::command]
async fn companion_info(app: AppHandle) -> Result<hive::Info, String> {
    tauri::async_runtime::spawn_blocking(move || client(&app)?.info().map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn list_apps() -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let out = helper_command()?
            .arg("list")
            .output()
            .map_err(|e| e.to_string())?;
        serde_json::from_slice(&out.stdout).map_err(|e| format!("capture helper: {e}"))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The output devices spoken replies can be played into, virtual devices first. A helper without
/// the `outputs` mode (or one that fails) lists none, so the picker simply stays empty.
#[tauri::command]
async fn list_outputs() -> Result<Vec<speech::Output>, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let out = helper_command()?
            .arg("outputs")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Ok(Vec::new());
        }
        Ok(speech::parse_outputs(&out.stdout))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn current_session(state: State<'_, AppState>) -> Option<SessionView> {
    state.session.lock().ok()?.as_ref().map(|s| SessionView {
        meeting_id: s.meeting_id.clone(),
        app: s.app.clone(),
    })
}

/// Starts a companion meeting and the capture. `consent_attested` is the person's confirmation
/// that the participants were told; the hive refuses a start without it. `speech` is this
/// meeting's "Let Betty speak in this call" tick (never stored).
#[tauri::command]
async fn start_capture(
    app: AppHandle,
    bundle_id: String,
    app_name: String,
    title: String,
    consent_version: String,
    consent_attested: bool,
    speech: Option<bool>,
) -> Result<SessionView, String> {
    if !consent_attested {
        return Err("confirm that everyone in the call was told and agreed".into());
    }
    let guard = {
        let state = app.state::<AppState>();
        let Some(guard) = reserve_start(&state.starting) else {
            return Err("Betty is already listening to a call".into());
        };
        if state.session.lock().map_err(|e| e.to_string())?.is_some() {
            return Err("Betty is already listening to a call".into());
        }
        guard
    };
    let handle = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        // Held until the session is stored or the start fails.
        let _guard = guard;
        let speech = speech.unwrap_or(false);
        start_blocking(handle, bundle_id, app_name, title, consent_version, speech)
    })
    .await
    .map_err(|e| e.to_string())?
}

fn start_blocking(
    app: AppHandle,
    bundle_id: String,
    app_name: String,
    title: String,
    consent_version: String,
    speech_tick: bool,
) -> Result<SessionView, String> {
    let hive = Arc::new(client(&app)?);
    let saved = settings::load(&config_dir(&app)?);
    let speech_allowed = speech::allowed_field(speech_tick, &saved.speech_device);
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
            let _ = hive.end(&meeting.id);
            return Err(e);
        }
    };
    let stdout = helper.stdout.take().ok_or("capture helper has no stdout")?;
    let stdin = helper.stdin.take();
    let last_log = helper
        .stderr
        .take()
        .map(|e| spawn_helper_log(app.clone(), e));
    let stop = Arc::new(AtomicBool::new(false));

    let (tx, rx) = mpsc::sync_channel::<(Channel, Vec<u8>)>(SEND_QUEUE);
    // The early end-of-turn hook (turn.rs), only when the person turned smart-turn on. The
    // default is off and the consented scorecard on hivecommons/hive#21472 governs enabling
    // it; the worker loads the model on its own thread, so a slow or failed load never delays
    // the capture, and the audio path is the same either way.
    let (turn_tx, turn_rx) = mpsc::sync_channel(turn::QUEUE);
    let early_turn = turn::hook(saved.smart_turn, turn_tx);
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
    spawn_reader(
        app.clone(),
        stdout,
        last_log,
        tx,
        stop.clone(),
        denoise::FilterConfig::from_settings(saved.noise_suppression, saved.vad_threshold),
        early_turn,
    );
    spawn_sender(app.clone(), hive.clone(), meeting.id.clone(), rx);
    let barge = Arc::new(speech::Barge::new(speech::barge_in_enabled()));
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

    let view = SessionView {
        meeting_id: meeting.id.clone(),
        app: app_name.clone(),
    };
    let state = app.state::<AppState>();
    *state.session.lock().map_err(|e| e.to_string())? = Some(Session {
        meeting_id: meeting.id,
        app: app_name,
        stop,
        helper,
        helper_stdin: stdin,
    });
    let _ = app.emit("session-started", view.clone());
    Ok(view)
}

/// The person-facing text of one helper stderr line, or `None` for a line that is not a log line.
fn helper_log_line(line: &str) -> Option<&str> {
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
    thread::spawn(move || {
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

/// Reads helper frames into per-channel chunks for the sender; at the end of the stream (the
/// helper stopped) the remaining audio is flushed.
fn spawn_reader(
    app: AppHandle,
    stdout: std::process::ChildStdout,
    last_log: Option<Receiver<String>>,
    tx: SyncSender<(Channel, Vec<u8>)>,
    stop: Arc<AtomicBool>,
    filter: denoise::FilterConfig,
    mut early_turn: Option<turn::EarlyTurn>,
) {
    thread::spawn(move || {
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
        loop {
            match audio::read_frame(&mut reader) {
                Ok(Some((channel, pcm))) => {
                    let filtered = match filters.get_mut(&channel) {
                        Some(f) => f.process(&pcm),
                        None => pcm,
                    };
                    // The early-turn gate watches the same bytes the chunker sends, so it sees
                    // exactly what the hive's own segmenter sees. It never blocks.
                    if let Some(early) = early_turn.as_mut() {
                        early.push(channel, &filtered);
                    }
                    for chunk in chunkers.entry(channel).or_default().push(&filtered) {
                        if tx.try_send((channel, chunk)).is_err() {
                            let _ = app.emit("capture-warning", QUEUE_FULL);
                            fault(
                                &app,
                                Component::Send,
                                Kind::Internal,
                                "queue audio",
                                QUEUE_FULL,
                            );
                        }
                    }
                }
                Ok(None) => break,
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
                    break;
                }
            }
        }
        // Filters buffer up to one 32 ms window; flush their tails before the chunks' last part.
        for (channel, mut f) in filters {
            let rest = f.flush();
            if !rest.is_empty() {
                for chunk in chunkers.entry(channel).or_default().push(&rest) {
                    let _ = tx.try_send((channel, chunk));
                }
            }
        }
        for (channel, mut c) in chunkers {
            if let Some(rest) = c.flush() {
                let _ = tx.send((channel, rest));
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

/// Posts chunks in order per channel. A gap answer moves the channel to the seq the hive wants
/// (the audio in between is lost, not resent); network errors are retried a few times.
fn spawn_sender(
    app: AppHandle,
    hive: Arc<Hive>,
    meeting_id: String,
    rx: Receiver<(Channel, Vec<u8>)>,
) {
    thread::spawn(move || {
        let mut seqs: HashMap<Channel, u64> = HashMap::new();
        for (channel, pcm) in rx {
            let seq = seqs.entry(channel).or_insert(0);
            let mut attempt = 0;
            loop {
                match hive.audio(&meeting_id, channel.as_str(), *seq, pcm.clone()) {
                    Ok(()) => {
                        *seq += 1;
                        break;
                    }
                    Err(HiveError::Gap { expected }) if expected != *seq => {
                        record_fault(
                            &app,
                            Component::Send,
                            Kind::Gap,
                            "audio send",
                            &format!("chunk out of order; the hive expects {expected}"),
                            0,
                            None,
                        );
                        *seq = expected;
                    }
                    Err(HiveError::Network(_)) if attempt < SEND_RETRIES => {
                        attempt += 1;
                        record_fault(
                            &app,
                            Component::Send,
                            Kind::Network,
                            "audio send",
                            "cannot reach the hive",
                            attempt,
                            None,
                        );
                        thread::sleep(RETRY_DELAY);
                    }
                    Err(e) => {
                        let (kind, status, error) = hive_fault(&e);
                        let _ = app.emit("capture-warning", e.to_string());
                        record_fault(
                            &app,
                            Component::Send,
                            kind,
                            "audio send",
                            &error,
                            attempt,
                            status,
                        );
                        *seq += 1;
                        break;
                    }
                }
            }
        }
    });
}

/// Scores each pause the early-turn hook hands over (turn.rs) and reports the ones the model
/// calls complete, as the additive turn signal (hive.rs `turn`). The model loads on this thread:
/// when the ONNX Runtime or the model cannot load, the person is told once and every hint is
/// dropped, so turns end at the usual pause, exactly as with smart-turn off (the fallback; the
/// reader keeps running regardless). A scoring error holds that one pause the same way. One
/// failed report ends the signaling for the session: a hint is only worth anything inside the
/// pause it names, so there is nothing to retry, and a hive that predates the signal (404 or
/// 405, `turn_unsupported`) is simply never asked again, without a warning or a fault. Nothing
/// else about the session changes. The worker stops with the session, so a hint still in flight
/// when the person pressed Stop is never sent.
fn spawn_turn(
    app: AppHandle,
    api: Arc<Hive>,
    meeting_id: String,
    resource_dir: Result<PathBuf, String>,
    rx: Receiver<turn::TurnHint>,
    stop: Arc<AtomicBool>,
) {
    thread::spawn(move || {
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
        let threshold = turn::complete_threshold();
        for hint in rx {
            if stop.load(Ordering::SeqCst) {
                return;
            }
            match turn::report(model.probability(&hint.audio), threshold) {
                turn::Report::Hold => {}
                turn::Report::Complete(probability) => {
                    if let Err(e) =
                        api.turn(&meeting_id, hint.channel.as_str(), hint.seq, probability)
                    {
                        if turn_unsupported(&e) {
                            // A hive that predates the signal: not a fault, and nothing to
                            // show. Returning ends signaling for this meeting, so this is
                            // logged once per session.
                            if cfg!(debug_assertions) {
                                eprintln!(
                                    "smart-turn: the hive does not take the turn signal ({e}); \
                                     not sending it again this meeting"
                                );
                            }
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
                        return;
                    }
                }
            }
        }
    });
}

/// Whether a failed turn report means this hive has no turn route (404, or 405 when the path
/// exists for another method): the signal is additive (#92), so such a hive is simply not asked
/// again that meeting, with no warning and no fault.
fn turn_unsupported(err: &HiveError) -> bool {
    matches!(
        err,
        HiveError::Status {
            status: 404 | 405,
            ..
        }
    )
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
/// hive falls back to chat. A played clip's text is shown in the window's reply list.
fn spawn_speaker(
    app: AppHandle,
    api: Arc<Hive>,
    meeting_id: String,
    plan: SpeechPlan,
    stop: Arc<AtomicBool>,
    barge: Arc<speech::Barge>,
) -> mpsc::Sender<Speech> {
    let (tx, rx) = mpsc::channel::<Speech>();
    thread::spawn(move || {
        for clip in rx {
            // Stop is checked again while the clip plays, so Stop cuts it off mid-sentence.
            // A clip cancelled (barge-in) while queued is dropped, and one cancelled while
            // playing is cut off; neither is reported, quorum settled it as cancelled already.
            let Some(abort) = barge.begin(clip.id) else {
                continue;
            };
            let outcome = if stop.load(Ordering::SeqCst) {
                Err(speech::STOPPED.to_string())
            } else {
                play_clip(&plan, &clip, &stop, &abort)
            };
            if barge.finish(clip.id) || outcome == Err(speech::CANCELLED.to_string()) {
                continue;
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
fn spawn_replies(
    app: AppHandle,
    api: Arc<Hive>,
    meeting_id: String,
    stop: Arc<AtomicBool>,
    speaker: mpsc::Sender<Speech>,
    barge: Arc<speech::Barge>,
) {
    thread::spawn(move || {
        let mut after = 0;
        let mut chime = tone::ToneGate::default();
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
                    after = r.next_seq;
                    if r.tone {
                        let enabled = config_dir(&app)
                            .map(|d| settings::load(&d).listening_chime)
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
            thread::sleep(REPLIES_POLL);
        }
    });
}

/// Whether a poll answer or error still concerns a running session.
fn poll_applies(stop_requested: bool) -> bool {
    !stop_requested
}

/// Ends the capture; with `tell_hive` the companion meeting is ended on the hive too.
fn stop_session(app: &AppHandle, tell_hive: bool) {
    let state = app.state::<AppState>();
    let session = match state.session.lock() {
        Ok(mut s) => s.take(),
        Err(_) => None,
    };
    let Some(mut session) = session else { return };
    session.stop.store(true, Ordering::SeqCst);
    drop(session.helper_stdin.take());
    let _ = session.helper.kill();
    let _ = session.helper.wait();
    if tell_hive {
        end_meeting(app, &session.meeting_id);
    }
    let _ = app.emit("session-stopped", session.meeting_id);
}

/// Ends the companion meeting on the hive; a failure is recorded but never shown, as Stop and
/// quit cannot wait on it.
fn end_meeting(app: &AppHandle, meeting_id: &str) {
    let Ok(hive) = client(app) else { return };
    if let Err(e) = hive.end(meeting_id) {
        let (kind, status, error) = hive_fault(&e);
        record_fault(app, Component::Send, kind, "end meeting", &error, 0, status);
    }
}

#[tauri::command]
async fn stop_capture(app: AppHandle) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || stop_session(&app, true))
        .await
        .map_err(|e| e.to_string())
}

/// Whether a detector event reaches the UI. With "Offer to listen when a call
/// starts" off, a detected call is never offered, so `call_started` is dropped;
/// every other event (such as `call_ended`) still flows.
fn should_emit(kind: &str, offer_on_call: bool) -> bool {
    kind != "call_started" || offer_on_call
}

/// Runs the helper's `detect` mode and brings the window forward when a call starts.
fn start_detector(app: &AppHandle) {
    let mut child = match spawn_helper(&["detect"], Stdio::inherit()) {
        Ok(c) => c,
        Err(e) => {
            fault(app, Component::Detect, Kind::Internal, "start detector", &e);
            let _ = app.emit("capture-error", e);
            return;
        }
    };
    let Some(stdout) = child.stdout.take() else {
        return;
    };
    let stdin = child.stdin.take();
    if let Ok(mut d) = app.state::<AppState>().detector.lock() {
        *d = Some((child, stdin));
    }
    let app = app.clone();
    thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            let Ok(event) = serde_json::from_str::<serde_json::Value>(&line) else {
                continue;
            };
            let kind = event
                .get("event")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            let offer = config_dir(&app)
                .map(|d| settings::load(&d).offer_on_call)
                .unwrap_or(true);
            if !should_emit(&kind, offer) {
                continue;
            }
            if kind == "call_started" {
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.show();
                    let _ = w.unminimize();
                    let _ = w.set_focus();
                }
            }
            let _ = app.emit(&kind.replace('_', "-"), event);
        }
    });
}

fn main() {
    let context = tauri::generate_context!();
    // Bundle self-test for CI: load the bundled ONNX Runtime and smart-turn model and score one
    // input, then exit. Runs before any window, capture helper or network use.
    if std::env::args().nth(1).as_deref() == Some("--smart-turn-selftest") {
        let resource_dir = tauri::utils::platform::resource_dir(
            context.package_info(),
            &tauri::utils::Env::default(),
        )
        .map_err(|e| format!("locating the resource directory: {e}"));
        std::process::exit(smart_turn::selftest(resource_dir));
    }
    tauri::Builder::default()
        .manage(AppState::default())
        .invoke_handler(tauri::generate_handler![
            get_settings,
            save_settings,
            companion_info,
            listening_tone,
            list_apps,
            list_outputs,
            current_session,
            start_capture,
            stop_capture,
            recent_diagnostics
        ])
        .setup(|app| {
            start_detector(app.handle());
            Ok(())
        })
        .build(context)
        .expect("error while building the companion")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                stop_session(app, true);
                if let Ok(mut d) = app.state::<AppState>().detector.lock() {
                    if let Some((mut child, stdin)) = d.take() {
                        drop(stdin);
                        let _ = child.kill();
                    }
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::{
        capture_stopped, helper_log_line, hive_fault, poll_applies, reserve_start, should_emit,
        stopped_on_its_own, turn_unsupported, HiveError, CAPTURE_STOPPED,
    };
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    #[test]
    fn a_second_start_is_refused_while_one_is_in_flight() {
        let starting = Arc::new(AtomicBool::new(false));
        let first = reserve_start(&starting).expect("first start reserves the slot");
        assert!(reserve_start(&starting).is_none());
        drop(first);
        assert!(reserve_start(&starting).is_some());
    }

    #[test]
    fn call_started_is_dropped_when_offer_is_off() {
        assert!(!should_emit("call_started", false));
        assert!(should_emit("call_started", true));
    }

    #[test]
    fn other_events_flow_regardless_of_offer() {
        assert!(should_emit("call_ended", false));
        assert!(should_emit("call_ended", true));
        assert!(should_emit("error", false));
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
    fn a_requested_stop_is_left_alone() {
        assert_eq!(
            stopped_on_its_own(true, || panic!("the last log is not read")),
            None
        );
    }

    #[test]
    fn a_hive_status_fault_keeps_the_status_but_not_the_reply_text() {
        let e = HiveError::Status {
            status: 403,
            message: "meeting 4242: the transcript says hello (https://hive.example/x?token=abc)"
                .into(),
        };
        let (kind, status, error) = hive_fault(&e);
        assert_eq!(kind, crate::diagnostics::Kind::Status);
        assert_eq!(status, Some(403));
        assert!(!error.contains("4242"));
        assert!(!error.contains("hello"));
        assert!(!error.contains("https://"));
    }

    #[test]
    fn a_network_fault_does_not_record_the_hive_url() {
        let e = HiveError::Network(
            "error sending request for url (https://hive.example/api/companion)".into(),
        );
        let (kind, status, error) = hive_fault(&e);
        assert_eq!(kind, crate::diagnostics::Kind::Network);
        assert_eq!(status, None);
        assert!(!error.contains("https://"));
        assert!(!error.contains("hive.example"));
    }

    #[test]
    fn a_hive_without_the_turn_route_is_not_a_fault() {
        let status = |status| HiveError::Status {
            status,
            message: "not found".into(),
        };
        assert!(turn_unsupported(&status(404)));
        assert!(turn_unsupported(&status(405)));
        assert!(!turn_unsupported(&status(500)));
        assert!(!turn_unsupported(&status(403)));
        assert!(!turn_unsupported(&HiveError::Network("timed out".into())));
        assert!(!turn_unsupported(&HiveError::Gap { expected: 3 }));
    }
}
