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
//! (turn.rs) and a confident end of turn is reported to the hive as an additive hint, and only in
//! a session that uploads audio: with local transcription on, the companion cuts its own
//! utterances and posts no signal (#540). Whenever the model cannot load or a score fails, the
//! turn ends at the usual pause, as with it off. Stopping
//! (or the hive ending the meeting, e.g. "betty leave") stops the helper. A helper that stops on
//! its own (the meeting app quit, capture was refused, the helper crashed) ends the session like
//! Stop, so the meeting is ended on the hive too. Nothing is captured without that confirmation.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod autostart;
mod barge;
mod denoise;
mod diagnostics;
mod echo;
mod hive;
mod menubar;
mod ort_runtime;
mod panics;
mod parakeet;
#[cfg(test)]
mod resource_soak;
mod session;
mod settings;
mod smart_turn;
mod speech;
mod tone;
mod turn;
mod update;

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use quorum_capture_common::detect::{DetectLine, EventKind};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use diagnostics::{Component, Kind};
use hive::{Hive, HiveError};
use session::{helper_log_line, reserve_start, start_blocking, stop_session, Session};

const HELPER: &str = "quorum-capture";

#[derive(Default)]
struct AppState {
    session: Mutex<Option<Session>>,
    /// Set while a start is in flight, from `start_capture` until `start_blocking` returns, so
    /// overlapping starts cannot each spawn a helper and orphan one of them.
    starting: Arc<AtomicBool>,
    /// Set while the "test Betty's voice" clip plays, so two presses cannot overlap.
    testing: Arc<AtomicBool>,
    /// Set while the Settings transcription-model download runs, so two presses cannot overlap.
    downloading: Arc<AtomicBool>,
    detector: Mutex<Option<(Child, Option<ChildStdin>)>>,
}

#[derive(Clone, Default, Serialize)]
struct SettingsView {
    hive_url: String,
    host_name: String,
    offer_on_call: bool,
    listening_chime: bool,
    speech_device: String,
    noise_suppression: bool,
    vad_threshold: f32,
    smart_turn: bool,
    transcribe_locally: bool,
    check_for_updates: bool,
    /// The menu-bar-only mode (#270): off by default, macOS only for now, saved like every
    /// other preference (unlike start at login, which is the OS's own registration).
    menu_bar_only: bool,
    /// Whether this build offers the menu-bar-only mode; the window hides the setting where
    /// it does not, as it does for start at login on Windows.
    menu_bar_supported: bool,
    has_token: bool,
    /// Why the credential store could not be read, when it could not: a locked or unavailable
    /// keyring is its own answer, not "no token saved" (#338).
    token_error: Option<String>,
    /// Why the settings file could not be used, when it could not: a damaged file is its own
    /// answer, not a fresh install (#360) — the values shown are the defaults, the file itself
    /// was left in place, and the token saved under the old hive URL survives.
    settings_error: Option<String>,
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

/// The bundle's resource directory (where the ONNX Runtime library lives on this OS).
fn resource_dir(app: &AppHandle) -> Result<PathBuf, String> {
    app.path().resource_dir().map_err(|e| e.to_string())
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

/// A credential-store read failure as the window shows it: names the store, so a locked or
/// unavailable keyring cannot be mistaken for a missing or wrong token (#338) — the read path's
/// counterpart to the save path's clear error.
fn token_read_error(e: String) -> String {
    format!("cannot read the companion token from the OS credential store: {e}")
}

fn client(app: &AppHandle) -> Result<Hive, String> {
    let s = settings::load(&config_dir(app)?).settings;
    if s.hive_url.is_empty() {
        return Err("set your hive URL first".into());
    }
    // A store that cannot be read is its own error, never an empty token sent to the hive.
    let token = settings::token(&s.hive_url)
        .map_err(token_read_error)?
        .unwrap_or_default();
    Hive::new(&s.hive_url, &token).map_err(|e| e.to_string())
}

/// The window message for a diagnostics-log write that failed (#366).
const DIAGNOSTICS_WRITE_FAILED: &str = "faults could not be written to the diagnostics log";

/// A diagnostics-log write has failed in this app run (#366), so the window has already been
/// told: the log is the only after-the-fact support trail, and one message is all it gets.
static DIAGNOSTICS_WRITE_WARNED: AtomicBool = AtomicBool::new(false);

/// #366: the first failed diagnostics-log write in an app run warns the window once — an absent
/// log otherwise reads as "no faults recorded", the opposite of the truth. Later failures stay
/// silent (no retry loop), a success neither warns nor re-arms the message, and nothing else
/// about what is recorded or the log's bounds changes.
fn diagnostics_write_warning(
    warned: &AtomicBool,
    recorded: &Result<(), String>,
) -> Option<&'static str> {
    match recorded {
        Ok(()) => None,
        Err(_) if !warned.swap(true, Ordering::SeqCst) => Some(DIAGNOSTICS_WRITE_FAILED),
        Err(_) => None,
    }
}

/// Appends one fault to the durable local log (diagnostics.rs); a diagnostics failure never
/// fails the capture it was recording, but the first one in an app run says so in the window
/// (#366), so the log's absence is not mistaken for an empty log. The fault is attributed to
/// whichever capture is live when the line is written.
fn record_fault(
    app: &AppHandle,
    component: Component,
    kind: Kind,
    operation: &str,
    error: &str,
    attempt: u32,
    status: Option<u16>,
) {
    record_fault_of_capture(
        app,
        component,
        kind,
        operation,
        error,
        attempt,
        status,
        diagnostics::current_capture(),
    );
}

/// [`record_fault`] with the fault pinned to one capture's ordinal (`None` for a fault outside
/// any call) instead of attributed to whichever capture is live when the line is written: the
/// end-meeting retry (#368) writes its final-failure line up to `OUTAGE_HOLD` after
/// `stop_session` cleared that capture's ordinal — or after a newer call took it (#518) — so
/// reading the live one there would drop the ordinal or stamp the failure onto the healthy call
/// that followed, splitting one support trail across two calls (#588).
#[allow(clippy::too_many_arguments)]
fn record_fault_of_capture(
    app: &AppHandle,
    component: Component,
    kind: Kind,
    operation: &str,
    error: &str,
    attempt: u32,
    status: Option<u16>,
    capture: Option<u32>,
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
    entry.capture = capture;
    let recorded = diagnostics::record(&dir, &entry);
    if let Some(warning) = diagnostics_write_warning(&DIAGNOSTICS_WRITE_WARNED, &recorded) {
        let _ = app.emit("capture-warning", warning);
    }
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
        // A trust failure keeps the network kind but its own message (#282), so the log tells a
        // private-CA hive from an outage; the chain's text (which names the URL) is not recorded.
        HiveError::Trust(_) => (
            Kind::Network,
            None,
            "cannot trust the hive's certificate".to_string(),
        ),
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
    let loaded = settings::load(&config_dir(&app)?);
    // A settings file that exists but cannot be used is its own answer, not a fresh install
    // (#360): the values fall back to the defaults, but the reason reaches the window and,
    // once per launch, the diagnostics log — so support can tell "never configured" from
    // "configuration lost" after the window is closed.
    if let Some(e) = &loaded.error {
        if reserve_once(&SETTINGS_FAULT_LOGGED) {
            fault(
                &app,
                Component::Config,
                Kind::Config,
                "load settings",
                &settings_fault_message(e),
            );
        }
    }
    let s = loaded.settings;
    // A read failure is its own answer, not "no token saved": the status line names the store
    // (#338), so a locked keyring does not send the person to re-paste a token that is fine.
    let (has_token, token_error) = if s.hive_url.is_empty() {
        (false, None)
    } else {
        match settings::token(&s.hive_url) {
            Ok(t) => (t.is_some(), None),
            Err(e) => (false, Some(token_read_error(e))),
        }
    };
    Ok(SettingsView {
        hive_url: s.hive_url,
        host_name: s.host_name,
        offer_on_call: s.offer_on_call,
        listening_chime: s.listening_chime,
        speech_device: s.speech_device,
        noise_suppression: s.noise_suppression,
        vad_threshold: s.vad_threshold,
        smart_turn: s.smart_turn,
        transcribe_locally: s.transcribe_locally,
        check_for_updates: s.check_for_updates,
        menu_bar_only: s.menu_bar_only,
        menu_bar_supported: menubar::SUPPORTED,
        has_token,
        token_error,
        settings_error: loaded.error,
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
    transcribe_locally: bool,
    check_for_updates: bool,
    menu_bar_only: bool,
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
            transcribe_locally,
            check_for_updates,
            menu_bar_only,
        },
    )?;
    if let Some(t) = token {
        settings::set_token(&url, &t)?;
    }
    // The window model follows the setting at once: on, the app moves into the menu bar; off,
    // it returns to the ordinary windowed app. The preference is saved either way, so a mode
    // that cannot be applied is still retried at the next launch — but the person who pressed
    // Save is told it did not take, and the diagnostics log records why.
    if let Err(e) = menubar::apply(&app, menu_bar_only) {
        fault(&app, Component::Config, Kind::Config, "menu bar mode", &e);
        return Err(e);
    }
    get_settings(app)
}

/// The "Start at login" setting as the OS has it (autostart.rs, #270). The OS registration is
/// the setting, so this is read from the OS, never from settings.json.
#[tauri::command]
fn start_at_login() -> Result<autostart::Status, String> {
    autostart::status()
}

/// Turns start at login on or off at once (no Save needed): on adds the OS entry, off removes it.
#[tauri::command]
fn set_start_at_login(app: AppHandle, enabled: bool) -> Result<autostart::Status, String> {
    let status = autostart::set(enabled);
    if let Err(e) = &status {
        fault(&app, Component::Config, Kind::Config, "start at login", e);
    }
    status
}

/// Brings the window forward. A launch that is not a quiet login launch (#270), the macOS Dock
/// reopen, a detected call, a second launch and the menu-bar dot's open paths use it; the
/// window starts hidden (tauri.conf.json) until one of them shows it.
pub(crate) fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

/// The update check asks GitHub at most once per launch (#165): the first `check_update` that
/// gets past the setting claims it, so a window reload cannot ask a second time.
static UPDATE_CHECKED: AtomicBool = AtomicBool::new(false);

/// Set once a settings-load failure has been recorded this launch (#360), so window reloads —
/// each of which calls `get_settings` — do not repeat the diagnostics line.
static SETTINGS_FAULT_LOGGED: AtomicBool = AtomicBool::new(false);

/// Claims a once-per-launch action: true when this call is the first in the process.
fn reserve_once(claimed: &AtomicBool) -> bool {
    !claimed.swap(true, std::sync::atomic::Ordering::SeqCst)
}

/// The diagnostics line for a settings file that could not be used (#360): names what the app
/// is running on and that the file was kept, so the bounded log alone tells "never configured"
/// from "configuration lost". Carries no path, URL or token; [`diagnostics::sanitize`] bounds it.
fn settings_fault_message(error: &str) -> String {
    format!(
        "settings could not be read; defaults are in use and the file was left in place: {error}"
    )
}

/// The startup update check (#165, decided as its option A): asks GitHub's releases API for the
/// latest release at most once per launch and returns it when it is newer than this copy, for
/// the window to link. It downloads and installs nothing, and is silent when offline or the
/// request fails; the Settings toggle `check_for_updates` (on by default) turns it off.
#[tauri::command]
async fn check_update(app: AppHandle) -> Result<Option<update::Update>, String> {
    let current = app.package_info().version.to_string();
    let enabled = config_dir(&app)
        .map(|dir| settings::load(&dir).settings.check_for_updates)
        .unwrap_or(true);
    if !enabled || !reserve_once(&UPDATE_CHECKED) {
        return Ok(None);
    }
    let api = update::LATEST_RELEASE_API;
    tauri::async_runtime::spawn_blocking(move || update::check(api, &current))
        .await
        .map_err(|e| e.to_string())
}

/// Whether the local-transcription model is already on this computer, and how big it is, so the
/// setting can say what turning it on will download.
#[tauri::command]
fn parakeet_status(app: AppHandle) -> Result<serde_json::Value, String> {
    let data = app.path().app_data_dir().map_err(|e| e.to_string())?;
    let dir = parakeet::model_dir(&data);
    Ok(serde_json::json!({
        "downloaded": parakeet::is_downloaded(&dir),
        "total_bytes": parakeet::TOTAL_BYTES,
    }))
}

/// "Download the transcription model now" (#275, decided as its option A): fetches the
/// local-transcription model from Settings, ahead of any call, with the same SHA-256
/// verification and resume the capture-start path uses, so the first call with "Transcribe on
/// this computer and send text, not audio" on does not begin with minutes of downloading.
/// Progress reaches the window on the same `parakeet-download` event a capture start emits.
/// Refused while Betty is listening to a call (the call's audio must not compete with 671 MB)
/// and while another download runs; the capture-start download stays as the fallback for anyone
/// who skips this. A download that fails is recorded in the diagnostics log as well as shown next
/// to the button, under its own operation so it is told apart from the capture-start failure.
#[tauri::command]
async fn download_parakeet(app: AppHandle) -> Result<serde_json::Value, String> {
    let guard = {
        let state = app.state::<AppState>();
        // Reserve `downloading` so two presses cannot overlap; the guard drops on every early
        // return below. The in-call read is best effort: a capture that starts while the
        // download runs is still safe, because the downloads serialize on the engine's lock and
        // a capture with local transcription on waits for this one before loading the model.
        let Some(guard) = reserve_start(&state.downloading) else {
            return Err("The transcription model is already downloading.".into());
        };
        let in_call = state.starting.load(Ordering::SeqCst)
            || state.session.lock().map_err(|e| e.to_string())?.is_some();
        if in_call {
            return Err(
                "Betty is listening to a call. Download the model after the call, or let it download when the next capture starts."
                    .into(),
            );
        }
        guard
    };
    let handle = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        // Held until the download finishes, so a second press is refused above.
        let _guard = guard;
        let data = handle.path().app_data_dir().map_err(|e| e.to_string())?;
        let dir = parakeet::model_dir(&data);
        let progress_app = handle.clone();
        let fetched = parakeet::download(&dir, parakeet::engine::SOURCE_BASE_URL, move |p| {
            let _ = progress_app.emit("parakeet-download", p.percent);
        })
        .inspect_err(|e| {
            fault(
                &handle,
                Component::Capture,
                Kind::Internal,
                "model download",
                e,
            );
        })?;
        Ok(serde_json::json!({ "downloaded": true, "fetched_bytes": fetched }))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn listening_tone() -> ToneView {
    ToneView {
        sample_rate: tone::TONE_RATE_HZ,
        samples: tone::render(),
    }
}

/// GET /api/companion/info for the consent prompt: the notice text and version it shows, plus
/// the audio-format check (#365) — a hive whose `sample_rate` or `max_chunk_bytes` cannot take
/// the companion's fixed 16 kHz, 32,000-byte chunks is refused here, where the handshake reply
/// is already in hand, so the prompt never opens and no call is started against audio that
/// would be lost or garbled.
#[tauri::command]
async fn companion_info(app: AppHandle) -> Result<hive::Info, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let info = client(&app)?.info().map_err(|e| e.to_string())?;
        match info.audio_format_mismatch() {
            Some(message) => Err(message),
            None => Ok(info),
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The token a "Test connection" press uses: the one just typed in Settings, or none when the
/// field is left empty (its placeholder: "leave empty to keep the saved one").
fn typed_token(token: Option<String>) -> Option<String> {
    token
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
}

/// "Test connection" (#220, decided as its option A): checks the hive pairing in Settings with
/// the same `GET /api/companion/info` handshake a capture starts with, using the hive URL and
/// token as entered there (saved or not; an empty token field falls back to the token saved for
/// that URL), so a wrong URL or a refused token surfaces in Settings instead of mid-call. The
/// reply's `sample_rate` and `max_chunk_bytes` are checked against the companion's fixed stream
/// (#365): a hive that cannot take 16 kHz, 32,000-byte chunks fails the check with both sides'
/// numbers named, instead of passing and losing or garbling a call's transcript later. It
/// starts no meeting and writes nothing to the diagnostics log.
#[tauri::command]
async fn test_connection(hive_url: String, token: Option<String>) -> Result<hive::Info, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let url = hive::validate_base(&hive_url).map_err(|e| e.to_string())?;
        // An empty token field falls back to the saved one; a store that cannot be read is its
        // own error here too, not a test run with no token (#338).
        let token = match typed_token(token) {
            Some(t) => t,
            None => settings::token(&url)
                .map_err(token_read_error)?
                .unwrap_or_default(),
        };
        let info = Hive::new(&url, &token)
            .map_err(|e| e.to_string())?
            .info()
            .map_err(|e| e.to_string())?;
        match info.audio_format_mismatch() {
            Some(message) => Err(message),
            None => Ok(info),
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn list_apps(app: AppHandle) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let out = helper_command()?
            .arg("list")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .map_err(|e| e.to_string())?;
        apps_listing(out.status.success(), &out.status.to_string(), &out.stdout).inspect_err(
            |error| {
                fault(&app, Component::Capture, Kind::Internal, "list apps", error);
            },
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The `list` output as the app picker needs it, or the error to show and record. A helper that
/// exited non-zero is named by its status, not by the parse error its missing output causes; the
/// window message is gone at the next status line, so the diagnostics log keeps it.
fn apps_listing(
    success: bool,
    status_text: &str,
    stdout: &[u8],
) -> Result<serde_json::Value, String> {
    if !success {
        return Err(format!("the capture helper exited with {status_text}"));
    }
    serde_json::from_slice(stdout).map_err(|e| format!("capture helper: {e}"))
}

/// The output devices spoken replies can be played into, virtual devices first. A helper without
/// the `outputs` mode lists none, so the picker simply stays empty; a helper that runs but fails
/// lists none too, but records one diagnostics line (#369) — the empty picker alone cannot tell
/// a failed listing from a machine with no devices (or none wired for Betty's voice).
#[tauri::command]
async fn list_outputs(app: AppHandle) -> Result<Vec<speech::Output>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let out = helper_command()?
            .arg("outputs")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .map_err(|e| e.to_string())?;
        let (outputs, fault_line) =
            outputs_listing(out.status.success(), &out.status.to_string(), &out.stdout);
        if let Some(error) = fault_line {
            fault(
                &app,
                Component::Speech,
                Kind::Internal,
                "list outputs",
                &error,
            );
        }
        Ok(outputs)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The `outputs` listing as the picker needs it: the helper's stdout parsed, or — when the
/// helper ran but exited non-zero (#369) — an empty list plus the fault to record. The window
/// shows the same empty picker for a failed listing as for a machine with no devices, so that
/// line is the only thing that tells them apart; the message is phrased like the play path's
/// fault (speech.rs) so the log reads one way for every helper exit. A helper that cannot even
/// spawn is an error the window shows, and a helper without the mode answers success with no
/// array (speech.rs `parse_outputs`), which is why only the success flag decides.
fn outputs_listing(
    success: bool,
    status_text: &str,
    stdout: &[u8],
) -> (Vec<speech::Output>, Option<String>) {
    if success {
        return (speech::parse_outputs(stdout), None);
    }
    (
        Vec::new(),
        Some(format!("the capture helper exited with {status_text}")),
    )
}

/// Plays the "test Betty's voice" clip (speech.rs `test_clip`) into `device`, the one picked in
/// Speak through (saved or not), so the person can check the meeting app's microphone meter
/// before a real call (#176). Refused while Betty is listening to a call or another test plays;
/// nothing is sent to the hive and nothing plays on the default output.
#[tauri::command]
async fn test_speech(app: AppHandle, device: String) -> Result<(), String> {
    let guard = {
        let state = app.state::<AppState>();
        // Reserve `testing` before reading `starting`, the mirror of start_capture (reserve
        // `starting`, then read `testing`). With both SeqCst, an interleaved start and test press
        // cannot both pass: at least one sees the other's flag. Any early return drops the guard.
        let Some(guard) = reserve_start(&state.testing) else {
            return Err("The test sound is already playing.".into());
        };
        let in_call = state.starting.load(Ordering::SeqCst)
            || state.session.lock().map_err(|e| e.to_string())?.is_some();
        speech::test_gate(&device, in_call)?;
        guard
    };
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = guard;
        let (wav, duration_ms) = speech::test_clip();
        let mut command = helper_command()?;
        command.args(["play", device.trim()]);
        let (stop, cancel) = (AtomicBool::new(false), AtomicBool::new(false));
        speech::play_cancellable(command, &wav, duration_ms, &stop, &cancel)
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
        if state.testing.load(Ordering::SeqCst) {
            return Err("the test sound is still playing; try again in a moment".into());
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

#[tauri::command]
async fn stop_capture(app: AppHandle) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || stop_session(&app, true))
        .await
        .map_err(|e| e.to_string())
}

/// Whether a detector event reaches the UI. With "Offer to listen when a call
/// starts" off, a detected call is never offered, so a call start is dropped;
/// every other event (such as a call end) still flows.
fn should_emit(kind: EventKind, offer_on_call: bool) -> bool {
    kind != EventKind::CallStarted || offer_on_call
}

/// The message an `unrecognized_app` detector event records in the diagnostics log (#257): the
/// capture helper saw a process using the microphone that matches no meeting-app table entry,
/// so the message names it — the identifier a vendor rename would surface. The line is the
/// project's only signal that a table entry went stale (no telemetry, #177), so the name is
/// the whole point; [`diagnostics::sanitize`] caps it and strips URLs.
fn unrecognized_app_message(name: &str) -> String {
    let name = name.trim();
    if name.is_empty() {
        "an app used the microphone but matched no supported meeting app".to_string()
    } else {
        format!("an app used the microphone but matched no supported meeting app: {name}")
    }
}

/// Hands each log line on the detect helper's stderr to `report`, until it closes. A packaged
/// app has no terminal, and a helper that cannot see the audio graph keeps running, so its log
/// line is the only sign that no call will be offered.
fn read_detector_log(stderr: impl BufRead, mut report: impl FnMut(&str)) {
    for line in stderr.lines().map_while(Result::ok) {
        if let Some(text) = helper_log_line(&line) {
            report(text);
        }
    }
}

/// Runs the helper's `detect` mode and brings the window forward when a call starts. The
/// helper's `unrecognized_app` events (a microphone-using process outside the supported
/// tables, #257) never reach the window; each becomes one diagnostics line instead.
fn start_detector(app: &AppHandle) {
    let mut child = match spawn_helper(&["detect"], Stdio::piped()) {
        Ok(c) => c,
        Err(e) => {
            fault(app, Component::Detect, Kind::Internal, "start detector", &e);
            let _ = app.emit("capture-error", e);
            return;
        }
    };
    if let Some(stderr) = child.stderr.take() {
        let app = app.clone();
        thread::spawn(move || {
            read_detector_log(BufReader::new(stderr), |text| {
                let _ = app.emit("capture-warning", text);
                fault(
                    &app,
                    Component::Detect,
                    Kind::Internal,
                    "detector log",
                    text,
                );
            });
        });
    }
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
            // The line's shape is declared with the helpers' (`DetectLine` in
            // quorum-capture-common, #564), so the two sides cannot drift apart on the keys
            // or the event names; a line that is not a detect event this version knows is
            // skipped, like a line that is not JSON.
            let Some(event) = DetectLine::parse(&line) else {
                continue;
            };
            if event.kind == EventKind::UnrecognizedApp {
                // #257: the helper saw a process using the microphone that matches no
                // meeting-app table entry — the local signal that a vendor renamed a binary
                // or bundle id and the companion went blind on that app. One line per
                // episode of use, in the diagnostics log only (whatever the "Offer to
                // listen" setting, like a `capability` line); the window has no use for it.
                fault(
                    &app,
                    Component::Detect,
                    Kind::Unrecognized,
                    "app detection",
                    &unrecognized_app_message(&event.bundle_id),
                );
                continue;
            }
            let offer = config_dir(&app)
                .map(|d| settings::load(&d).settings.offer_on_call)
                .unwrap_or(true);
            if !should_emit(event.kind, offer) {
                continue;
            }
            if event.kind == EventKind::CallStarted {
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.show();
                    let _ = w.unminimize();
                    let _ = w.set_focus();
                }
            }
            let _ = app.emit(event.kind.ui_name(), event.to_json());
        }
        // #361: the helper's stdout closed. On app exit the run loop has already taken the
        // detector out of the state (and killed it), so nothing is left to report. Otherwise the
        // helper died mid-run — crashed, killed by the OS, or its stdout closed — and from here
        // no call is ever offered again: record it and tell the window, as a failed start does,
        // instead of leaving an app that looks ready but is blind.
        let Some((mut child, stdin)) = app
            .state::<AppState>()
            .detector
            .lock()
            .ok()
            .and_then(|mut d| d.take())
        else {
            return;
        };
        drop(stdin);
        let code = match child.try_wait() {
            Ok(Some(status)) => status.code(),
            // Still running with its stdout closed: it can no longer report a call, so end it.
            _ => {
                let _ = child.kill();
                child.wait().ok().and_then(|s| s.code())
            }
        };
        let message = detector_stopped_message(code);
        fault(
            &app,
            Component::Detect,
            Kind::Internal,
            "detector stopped",
            &message,
        );
        let _ = app.emit("capture-error", message);
    });
}

/// The window message and diagnostics line for a detect helper that stopped while the app was
/// running (#361): calls are no longer noticed until the companion is restarted. The exit code,
/// when the helper exited with one, is the only detail kept (a signal-killed helper has none).
fn detector_stopped_message(code: Option<i32>) -> String {
    let how = match code {
        Some(c) => format!("the detect helper exited with code {c}"),
        None => "the detect helper was stopped".to_string(),
    };
    format!(
        "call detection stopped ({how}): calls are no longer offered; quit and reopen the companion"
    )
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
        // Registered first, as the plugin asks: a second launch is bounced before the rest of the
        // setup runs, so exactly one detector, one diagnostics-log writer and one
        // "Betty is already listening" gate exist per computer (#367) — two processes would race
        // the log's per-process lock and could capture the same call twice. The second process
        // hands its arguments to this instance and exits; this callback brings the window
        // forward, the same act a detected call performs.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.show();
                let _ = w.unminimize();
                let _ = w.set_focus();
            }
        }))
        .manage(AppState::default())
        // #270: in the menu-bar-only mode the window's close button hides the window — the app
        // stays in the menu bar, Quit moves to the dot's menu, and a capture keeps running
        // under the red menu-bar indicator. Without the dot, closing the window keeps
        // quitting the app, as it always did: the dot is what still shows a listening capture
        // once the window is hidden, so its existence — not the saved preference, which stays
        // on when the mode failed to apply and can be set by hand where the mode does not
        // exist — is what the close button follows (#458).
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if menubar::active(window.app_handle()) {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_settings,
            save_settings,
            companion_info,
            test_connection,
            listening_tone,
            list_apps,
            list_outputs,
            test_speech,
            current_session,
            start_capture,
            stop_capture,
            parakeet_status,
            download_parakeet,
            recent_diagnostics,
            check_update,
            start_at_login,
            set_start_at_login
        ])
        .setup(|app| {
            panics::install_hook(app.handle().clone());
            // #270: an existing start-at-login entry is rewritten to start this copy (Linux), so
            // an update or a moved AppImage cannot leave it pointing at an old one.
            if let Err(e) = autostart::refresh() {
                fault(
                    app.handle(),
                    Component::Config,
                    Kind::Config,
                    "start at login",
                    &e,
                );
            }
            // #270: the menu-bar-only mode, when the saved setting has it on, moves the app into
            // the menu bar during setup — before the window or the Dock icon would show — so a
            // menu-bar launch never flashes a windowed app. A failure is recorded, not fatal:
            // the app simply stays the ordinary windowed app it was.
            let menu_bar = config_dir(app.handle())
                .map(|d| settings::load(&d).settings.menu_bar_only)
                .unwrap_or(false);
            if let Err(e) = menubar::apply(app.handle(), menu_bar) {
                fault(
                    app.handle(),
                    Component::Config,
                    Kind::Config,
                    "menu bar mode",
                    &e,
                );
            }
            start_detector(app.handle());
            Ok(())
        })
        .build(context)
        .expect("error while building the companion")
        .run(|app, event| {
            if let tauri::RunEvent::Ready = event {
                // #270: a login launch starts quietly — the window stays hidden while the
                // detector runs, and a call or opening the app brings it forward. Every other
                // launch shows the window at once, as before.
                if !autostart::launched_at_login(std::env::args()) {
                    show_main(app);
                }
            }
            // The Dock icon, or opening the app again from Finder, brings a hidden window back.
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen { .. } = event {
                show_main(app);
            }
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
        apps_listing, detector_stopped_message, diagnostics_write_warning, hive_fault,
        outputs_listing, read_detector_log, reserve_once, settings_fault_message, should_emit,
        typed_token, unrecognized_app_message, DetectLine, EventKind, HiveError,
    };
    use quorum_capture_common::detect::{unrecognized_json, CallEvent};
    use std::sync::atomic::AtomicBool;

    #[test]
    fn the_detect_helpers_log_lines_are_reported() {
        let stderr = "framework noise\nquorum-capture: pw-dump failed\nquorum-capture: \n";
        let mut lines = Vec::new();
        read_detector_log(stderr.as_bytes(), |text| lines.push(text.to_string()));
        assert_eq!(lines, ["pw-dump failed"]);
    }

    /// An inherited stderr goes nowhere in a packaged app, so the helper's line would be lost.
    #[test]
    fn the_detect_helpers_stderr_is_piped_to_the_reader() {
        let source = include_str!("main.rs");
        let body = source.split("fn start_detector(").nth(1).unwrap();
        let body = body.split("\nfn ").next().unwrap();
        assert!(body.contains(r#"spawn_helper(&["detect"], Stdio::piped())"#));
        assert!(body.contains("read_detector_log("));
    }

    #[test]
    fn a_typed_token_is_trimmed_and_an_empty_field_means_none() {
        assert_eq!(typed_token(Some(" tok ".into())), Some("tok".into()));
        assert_eq!(typed_token(Some("   ".into())), None);
        assert_eq!(typed_token(None), None);
    }

    #[test]
    fn a_failed_app_listing_names_the_helper_exit_or_the_unreadable_output() {
        assert_eq!(
            apps_listing(false, "exit status: 101", b""),
            Err("the capture helper exited with exit status: 101".to_string())
        );
        assert!(apps_listing(true, "exit status: 0", b"not json")
            .unwrap_err()
            .starts_with("capture helper: "));
        assert_eq!(
            apps_listing(true, "exit status: 0", b"[]"),
            Ok(serde_json::json!([]))
        );
    }

    /// `list_apps` needs a running app, so this reads the source: a listing that fails must leave
    /// a diagnostics line, not only a window message.
    #[test]
    fn a_failed_app_listing_is_recorded() {
        let source = include_str!("main.rs");
        let body = source.split("async fn list_apps(").nth(1).unwrap();
        let body = body.split("\n}").next().unwrap();
        let listed = body.split("apps_listing(").nth(1).unwrap();
        assert!(listed.contains(".inspect_err("));
        assert!(listed.contains("\"list apps\""));
    }

    /// `download_parakeet` needs a running app, so this reads the source: a download that fails
    /// after the button was pressed must leave a diagnostics line, not only a window message.
    #[test]
    fn a_failed_settings_model_download_is_recorded() {
        let source = include_str!("main.rs");
        let body = source.split("async fn download_parakeet(").nth(1).unwrap();
        let body = body.split("\n}").next().unwrap();
        let download = body.split("parakeet::download(").nth(1).unwrap();
        let handled = download.split("?;").next().unwrap();
        assert!(handled.contains(".inspect_err("));
        assert!(handled.contains("\"model download\""));
    }

    #[test]
    fn a_failed_diagnostics_write_warns_the_window_once_per_launch() {
        // #366: the log is the only after-the-fact support trail, so the first write failure
        // must say so in the window — once per app run, with a success neither warning nor
        // re-arming the message.
        let warned = AtomicBool::new(false);
        assert_eq!(diagnostics_write_warning(&warned, &Ok(())), None);
        assert_eq!(
            diagnostics_write_warning(&warned, &Err("read-only volume".into())),
            Some("faults could not be written to the diagnostics log")
        );
        assert_eq!(
            diagnostics_write_warning(&warned, &Err("disk full".into())),
            None
        );
        assert_eq!(diagnostics_write_warning(&warned, &Ok(())), None);
        assert_eq!(
            diagnostics_write_warning(&warned, &Err("disk full".into())),
            None
        );
    }

    #[test]
    fn a_stopped_detector_says_calls_are_no_longer_offered() {
        // #361: a detect helper that dies mid-run leaves the app blind to calls, so the message
        // says so and how to recover, with the exit code when there is one.
        assert_eq!(
            detector_stopped_message(Some(1)),
            "call detection stopped (the detect helper exited with code 1): calls are no longer \
             offered; quit and reopen the companion"
        );
        assert_eq!(
            detector_stopped_message(None),
            "call detection stopped (the detect helper was stopped): calls are no longer \
             offered; quit and reopen the companion"
        );
    }

    #[test]
    fn an_unrecognized_app_line_names_the_app() {
        // #257: the name is the signal — a vendor's renamed binary or bundle id is what the
        // log has to surface — so it is part of the message, and a nameless event still
        // records a line rather than being dropped.
        assert_eq!(
            unrecognized_app_message("us.zoom.newxos"),
            "an app used the microphone but matched no supported meeting app: us.zoom.newxos"
        );
        assert_eq!(
            unrecognized_app_message(" ms-teams-new.exe "),
            "an app used the microphone but matched no supported meeting app: ms-teams-new.exe"
        );
        assert_eq!(
            unrecognized_app_message(""),
            "an app used the microphone but matched no supported meeting app"
        );
    }

    #[test]
    fn call_started_is_dropped_when_offer_is_off() {
        assert!(!should_emit(EventKind::CallStarted, false));
        assert!(should_emit(EventKind::CallStarted, true));
    }

    #[test]
    fn the_detector_parses_the_lines_the_shared_crate_prints() {
        // #564: the host and the helpers declare the detect line together
        // (quorum-capture-common's detect module), so this parses what `CallEvent::to_json`
        // writes and hands the window the event under the kebab-case name it listens for —
        // not a string the two sides could drift apart on.
        let produced = CallEvent::Started {
            key: "zoom",
            app: "zoom",
        };
        let started = produced.to_json().to_string();
        let event = DetectLine::parse(&started).expect("a call line parses");
        assert_eq!(event.kind, EventKind::CallStarted);
        assert_eq!(event.bundle_id, "zoom");
        assert_eq!(event.kind.ui_name(), "call-started");
        assert_eq!(event.to_json()["app"], "zoom");
        let unrecognized = unrecognized_json("skype").to_string();
        let event = DetectLine::parse(&unrecognized).expect("an unrecognized line parses");
        assert_eq!(event.kind, EventKind::UnrecognizedApp);
        assert_eq!(event.bundle_id, "skype");
    }

    #[test]
    fn a_failed_outputs_listing_stays_empty_and_names_itself_for_the_log() {
        // #369: the picker shows the same empty list for a failed listing as for a machine
        // with no devices, so the fault line is the only signal — and it must carry the
        // helper's status, phrased like the play path's fault (speech.rs).
        let (outputs, fault) = outputs_listing(false, "exit code: 1", b"[{\"id\": \"b\"}]");
        assert!(outputs.is_empty());
        assert_eq!(
            fault.as_deref(),
            Some("the capture helper exited with exit code: 1")
        );
    }

    #[test]
    fn a_successful_outputs_listing_records_no_fault() {
        let (outputs, fault) =
            outputs_listing(true, "exit code: 0", b"[{\"id\": \"b\", \"name\": \"B\"}]");
        assert_eq!(fault, None);
        assert_eq!(outputs.len(), 1);
        assert_eq!(outputs[0].id, "b");
    }

    #[test]
    fn the_update_check_runs_at_most_once_per_launch() {
        let checked = AtomicBool::new(false);
        assert!(reserve_once(&checked));
        assert!(!reserve_once(&checked));
        assert!(!reserve_once(&checked));
    }

    #[test]
    fn a_settings_fault_names_the_fallback_and_the_kept_file() {
        // #360: the diagnostics line alone has to tell "never configured" from "configuration
        // lost", so it names both what the app runs on and that the file was left in place.
        let message = settings_fault_message(
            "the settings file is damaged: EOF while parsing a string at line 1 column 43",
        );
        assert!(message.contains("defaults are in use"));
        assert!(message.contains("left in place"));
        assert!(message.contains("damaged"));
        assert!(!message.contains("https://"));
    }

    /// The view mapping is half of what the compiler never checks for a new setting: the
    /// `Settings` literal in `save_settings` is exhaustive, but a field added to the model
    /// without its `SettingsView` field is a toggle that silently never reaches the window,
    /// and a view field the model does not have is a control with nothing behind it. This
    /// ties the two together by their serialized field names (#566), so both directions of
    /// the drift fail here instead of in the window. The view's `Default` derive exists for
    /// this test: any instance serializes every field, so the default one's keys are the
    /// view's keys.
    #[test]
    fn the_settings_view_carries_every_settings_field_and_nothing_else() {
        let keys = |value: serde_json::Value| -> std::collections::BTreeSet<String> {
            value
                .as_object()
                .expect("a struct serializes to a JSON object")
                .keys()
                .cloned()
                .collect()
        };
        let settings = keys(serde_json::to_value(super::settings::Settings::default()).unwrap());
        let view = keys(serde_json::to_value(super::SettingsView::default()).unwrap());
        let missing: Vec<&String> = settings.difference(&view).collect();
        assert!(
            missing.is_empty(),
            "Settings fields with no SettingsView field never reach the window: {missing:?}"
        );
        // What the view carries beyond the settings model is its status half — the parts
        // that report the credential store, the platform and the settings file rather than
        // a saved preference. A new one is fine; it belongs in this list, named, so adding
        // it stays a deliberate act rather than drift.
        let status: Vec<&str> = view.difference(&settings).map(String::as_str).collect();
        assert_eq!(
            status,
            [
                "has_token",
                "menu_bar_supported",
                "settings_error",
                "token_error"
            ]
        );
    }

    #[test]
    fn other_events_flow_regardless_of_offer() {
        assert!(should_emit(EventKind::CallEnded, false));
        assert!(should_emit(EventKind::CallEnded, true));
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
    fn a_trust_fault_is_recorded_by_name_without_the_chain() {
        let e = HiveError::Trust("invalid peer certificate: UnknownIssuer".into());
        let (kind, status, error) = hive_fault(&e);
        assert_eq!(kind, crate::diagnostics::Kind::Network);
        assert_eq!(status, None);
        // Exactly the fixed message: no chain text, no URL, no certificate detail.
        assert_eq!(error, "cannot trust the hive's certificate");
    }

    #[test]
    fn every_app_module_has_a_line_in_the_design_parts_map() {
        // docs/design.md "Parts" is the module map; it drifted twice (#97, #119) because nothing
        // tied it to the source tree. Every file and module directory here needs its own line.
        let crate_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let design = std::fs::read_to_string(crate_dir.join("../docs/design.md")).unwrap();
        let parts = design
            .split("## Parts")
            .nth(1)
            .and_then(|rest| rest.split("```").nth(1))
            .expect("docs/design.md has a fenced Parts block");
        let listed: Vec<&str> = parts
            .lines()
            .filter_map(|line| line.split_whitespace().next())
            .collect();
        let mut missing = Vec::new();
        for entry in std::fs::read_dir(crate_dir.join("src")).unwrap() {
            let entry = entry.unwrap();
            let name = entry.file_name().into_string().unwrap();
            let path = if entry.file_type().unwrap().is_dir() {
                format!("src-tauri/src/{name}/")
            } else if name.ends_with(".rs") {
                format!("src-tauri/src/{name}")
            } else {
                continue;
            };
            if !listed.contains(&path.as_str()) {
                missing.push(path);
            }
        }
        missing.sort();
        assert!(
            missing.is_empty(),
            "add these to the Parts block in docs/design.md: {missing:?}"
        );
    }

    #[test]
    fn the_design_parts_map_names_the_settings_file_for_settings_rs() {
        // #492: the Parts line for settings.rs said only "hive URL and token" long after the
        // module became the whole persisted settings model, because the map guard above checks
        // only that a line exists for every file, not what the line says. A reader navigating by
        // the map concluded there was no central settings model. Pin the claim the issue's
        // recommendation names: the line must say where the settings live (settings.json), so a
        // setting added without the map following fails here instead of drifting silently.
        let crate_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let design = std::fs::read_to_string(crate_dir.join("../docs/design.md")).unwrap();
        let parts = design
            .split("## Parts")
            .nth(1)
            .and_then(|rest| rest.split("```").nth(1))
            .expect("docs/design.md has a fenced Parts block");
        let line = parts
            .lines()
            .find(|line| line.starts_with("src-tauri/src/settings.rs"))
            .expect("the Parts block has a settings.rs line");
        assert!(
            line.contains("settings.json"),
            "the Parts map's settings.rs line must name settings.json — the module is the whole \
             persisted settings model, not just the hive URL and token (see #492)"
        );
    }
}
