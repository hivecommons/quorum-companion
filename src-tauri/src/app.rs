//! App-wide infrastructure shared by the Tauri shell (main.rs), the capture session
//! (session.rs) and the panic handler (panics.rs): the state store, the hive client, the
//! capture helper's command, the app's directories, and fault recording. Pulled out of
//! main.rs (#590) so the session engine no longer imports its infrastructure from the
//! entry file.

use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::diagnostics::{self, Component, Kind};
use crate::hive::{Hive, HiveError};
use crate::session::Session;
use crate::settings;

const HELPER: &str = "quorum-capture";

#[derive(Default)]
pub(crate) struct AppState {
    pub(crate) session: Mutex<Option<Session>>,
    /// Set while a start is in flight, from `start_capture` until `start_blocking` returns, so
    /// overlapping starts cannot each spawn a helper and orphan one of them.
    pub(crate) starting: Arc<AtomicBool>,
    /// Set while the "test Betty's voice" clip plays, so two presses cannot overlap.
    pub(crate) testing: Arc<AtomicBool>,
    /// Set while the Settings transcription-model download runs, so two presses cannot overlap.
    pub(crate) downloading: Arc<AtomicBool>,
    pub(crate) detector: Mutex<Option<(Child, Option<ChildStdin>)>>,
}

#[derive(Clone, Serialize)]
pub(crate) struct SessionView {
    pub(crate) meeting_id: String,
    pub(crate) app: String,
}

pub(crate) fn config_dir(app: &AppHandle) -> Result<PathBuf, String> {
    app.path().app_config_dir().map_err(|e| e.to_string())
}

/// The bundle's resource directory (where the ONNX Runtime library lives on this OS).
pub(crate) fn resource_dir(app: &AppHandle) -> Result<PathBuf, String> {
    app.path().resource_dir().map_err(|e| e.to_string())
}

fn helper_path() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    Ok(exe.with_file_name(format!("{HELPER}{}", std::env::consts::EXE_SUFFIX)))
}

/// The capture helper as a command; on Windows it runs without a console window.
pub(crate) fn helper_command() -> Result<Command, String> {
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

pub(crate) fn spawn_helper(args: &[&str], stderr: Stdio) -> Result<Child, String> {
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
pub(crate) fn token_read_error(e: String) -> String {
    format!("cannot read the companion token from the OS credential store: {e}")
}

pub(crate) fn client(app: &AppHandle) -> Result<Hive, String> {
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
/// (#366), so the log's absence is not mistaken for an empty log. The fault is attributed to the
/// capture this thread is pinned to (a session worker, `diagnostics::pin_capture`, #612), or
/// otherwise to whichever capture is live when the line is written.
pub(crate) fn record_fault(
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
        diagnostics::fault_capture(),
    );
}

/// [`record_fault`] with the fault pinned to one capture's ordinal (`None` for a fault outside
/// any call) instead of attributed to whichever capture is live when the line is written: the
/// end-meeting retry (#368) writes its final-failure line up to `OUTAGE_HOLD` after
/// `stop_session` cleared that capture's ordinal — or after a newer call took it (#518) — so
/// reading the live one there would drop the ordinal or stamp the failure onto the healthy call
/// that followed, splitting one support trail across two calls (#588).
#[allow(clippy::too_many_arguments)]
pub(crate) fn record_fault_of_capture(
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
pub(crate) fn fault(
    app: &AppHandle,
    component: Component,
    kind: Kind,
    operation: &str,
    error: &str,
) {
    record_fault(app, component, kind, operation, error, 0, None);
}

/// How a hive error is recorded: the kind, the HTTP status when there is one, and a message that
/// carries no hive reply text, URL or token (the window still shows the full error).
pub(crate) fn hive_fault(e: &HiveError) -> (Kind, Option<u16>, String) {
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

#[cfg(test)]
mod tests {
    use super::{diagnostics_write_warning, hive_fault};
    use crate::hive::HiveError;
    use std::sync::atomic::AtomicBool;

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
}
