//! Quorum Companion: lets hive's Betty listen to a call through the person's own meeting app.
//!
//! Flow (macOS and Windows): the capture helper's `detect` mode reports a meeting app starting to use the
//! microphone; the window comes forward with the hive's consent notice; only after the person
//! confirms the participants were told does the companion start a companion meeting on the hive
//! and run the helper's `capture` mode, streaming the app's audio and the microphone as one-second
//! PCM chunks. Betty's replies are polled into the window, and when a poll says `tone` the window
//! plays her listening chime (tone.rs) on this computer. When the person ticked "Let Betty speak"
//! for this meeting and chose an output device, her spoken replies are played into that device
//! (speech.rs) and reported back; anything not played falls back to chat. Stopping (or the hive
//! ending the meeting, e.g. "betty leave") stops the helper. A helper that stops on its own (the
//! meeting app quit, capture was refused, the helper crashed) ends the session like Stop, so the
//! meeting is ended on the hive too. Nothing is captured without that confirmation.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod denoise;
mod hive;
mod settings;
mod speech;
mod tone;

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
    let meeting = hive
        .start(&StartRequest {
            title: &title,
            app: &app_name,
            host_name: &saved.host_name,
            consent_version: &consent_version,
            consent_attested: true,
            speech_allowed,
        })
        .map_err(|e| e.to_string())?;
    let mut helper = match spawn_helper(&["capture", &bundle_id], Stdio::piped()) {
        Ok(h) => h,
        Err(e) => {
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
    spawn_reader(
        app.clone(),
        stdout,
        last_log,
        tx,
        stop.clone(),
        denoise::FilterConfig::from_settings(saved.noise_suppression, saved.vad_threshold),
    );
    spawn_sender(app.clone(), hive.clone(), meeting.id.clone(), rx);
    let speaker = spawn_speaker(
        app.clone(),
        hive.clone(),
        meeting.id.clone(),
        SpeechPlan {
            allowed: speech_allowed == Some(true),
            device: saved.speech_device,
        },
        stop.clone(),
    );
    spawn_replies(app.clone(), hive, meeting.id.clone(), stop.clone(), speaker);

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
            let _ = app.emit(
                "capture-warning",
                "speech detection is unavailable; audio is sent without the speech filter",
            );
        }
        loop {
            match audio::read_frame(&mut reader) {
                Ok(Some((channel, pcm))) => {
                    let filtered = match filters.get_mut(&channel) {
                        Some(f) => f.process(&pcm),
                        None => pcm,
                    };
                    for chunk in chunkers.entry(channel).or_default().push(&filtered) {
                        if tx.try_send((channel, chunk)).is_err() {
                            let _ = app.emit(
                                "capture-warning",
                                "the hive is not keeping up; some audio was dropped",
                            );
                        }
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    let _ = app.emit("capture-error", format!("capture helper: {e}"));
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
            let _ = app.emit("capture-error", message);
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
                        *seq = expected;
                    }
                    Err(HiveError::Network(_)) if attempt < SEND_RETRIES => {
                        attempt += 1;
                        thread::sleep(RETRY_DELAY);
                    }
                    Err(e) => {
                        let _ = app.emit("capture-warning", e.to_string());
                        *seq += 1;
                        break;
                    }
                }
            }
        }
    });
}

/// Whether this meeting may speak, and into which device; fixed when the meeting starts.
struct SpeechPlan {
    allowed: bool,
    device: String,
}

/// Plays one clip into the chosen device through the helper's `play` mode, or says why not.
fn play_clip(plan: &SpeechPlan, clip: &Speech, stop: &AtomicBool) -> Result<(), String> {
    let wav = speech::gate(plan.allowed, &plan.device, &clip.audio)?;
    let mut command = helper_command()?;
    command.args(["play", &plan.device]);
    speech::play(command, &wav, clip.duration_ms, stop)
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
) -> mpsc::Sender<Speech> {
    let (tx, rx) = mpsc::channel::<Speech>();
    thread::spawn(move || {
        for clip in rx {
            // Stop is checked again while the clip plays, so Stop cuts it off mid-sentence.
            let outcome = if stop.load(Ordering::SeqCst) {
                Err(speech::STOPPED.to_string())
            } else {
                play_clip(&plan, &clip, &stop)
            };
            let reason = match &outcome {
                Ok(()) => None,
                Err(r) => Some(speech::clip_reason(r)),
            };
            if let Err(e) = api.speech(&meeting_id, clip.id, outcome.is_ok(), reason.as_deref()) {
                let _ = app.emit("capture-warning", e.to_string());
            }
            match outcome {
                Ok(()) => {
                    let _ = app.emit("speech", clip.text);
                }
                // Not worth a warning when the person never opted in: the reply arrives as chat.
                Err(r) if plan.allowed && r != speech::STOPPED => {
                    let _ = app.emit("capture-warning", format!("Betty could not speak: {r}"));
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
                    if let Some(clip) = r.speech {
                        let _ = speaker.send(clip);
                    }
                    if r.state != "live" {
                        let _ = app.emit("meeting-ended", r.state);
                        stop_session(&app, false);
                        return;
                    }
                }
                Err(e) => {
                    let _ = app.emit("capture-warning", e.to_string());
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
        if let Ok(hive) = client(app) {
            let _ = hive.end(&session.meeting_id);
        }
    }
    let _ = app.emit("session-stopped", session.meeting_id);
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
            stop_capture
        ])
        .setup(|app| {
            start_detector(app.handle());
            Ok(())
        })
        .build(tauri::generate_context!())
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
        capture_stopped, helper_log_line, poll_applies, reserve_start, should_emit,
        stopped_on_its_own, CAPTURE_STOPPED,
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
}
