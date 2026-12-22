//! The helper's side of the stdout/stdin contract with the Tauri host: frames and JSON lines
//! written under the stdout lock, a stderr log line, and exit when the parent closes stdin.
//! Shared by the Linux and Windows helpers so the two copies cannot drift.

use std::any::Any;
use std::io::{self, Read, Write};
use std::panic::Location;
use std::sync::OnceLock;

/// What to run instead of a bare `process::exit` when the helper must stop (for example to stop
/// child recorders first). The helper then exits from inside the hook.
static EXIT_HOOK: OnceLock<fn(i32)> = OnceLock::new();

/// Registers the exit hook. Only the first call has an effect.
pub fn set_exit_hook(hook: fn(i32)) {
    let _ = EXIT_HOOK.set(hook);
}

fn exit(code: i32) -> ! {
    if let Some(hook) = EXIT_HOOK.get() {
        hook(code);
    }
    std::process::exit(code)
}

pub fn log(message: &str) {
    eprintln!("quorum-capture: {message}");
}

/// The panic payload's message: what `panic!` was given, or a placeholder for a payload raised
/// with `panic_any`.
fn panic_message(payload: &(dyn Any + Send)) -> String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_string()
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else {
        "a panic payload that is not a string".to_string()
    }
}

/// The one line the panic hook logs for a panic: the thread it happened on, the panic's location
/// and its message, with the message's line breaks folded to spaces so the line stays one line.
fn panic_line(thread: &str, location: Option<&Location<'_>>, message: &str) -> String {
    let message = message.replace(['\n', '\r'], " ");
    match location {
        Some(location) => format!("panic in thread '{thread}' at {location}: {message}"),
        None => format!("panic in thread '{thread}': {message}"),
    }
}

/// Installs the panic hook: every panic in the helper, on any thread, is logged as one line
/// through [`log`]. The app only shows and records helper stderr lines that carry the prefix
/// (`src-tauri/src/session.rs`), so without this hook Rust's own `thread '<main>' panicked at …`
/// output is dropped and a crashing helper looks like one that exited silently (#346).
pub fn log_panics() {
    std::panic::set_hook(Box::new(|info| {
        let thread = std::thread::current();
        log(&panic_line(
            thread.name().unwrap_or("<unnamed>"),
            info.location(),
            &panic_message(info.payload()),
        ));
    }));
}

/// Writes one frame or line under the stdout lock, so the call and microphone threads never
/// interleave.
pub fn write_stdout(bytes: &[u8]) {
    let mut out = io::stdout().lock();
    if out.write_all(bytes).and_then(|()| out.flush()).is_err() {
        drop(out);
        // The app is gone; never keep capturing alone.
        exit(0);
    }
}

pub fn write_frame(channel: u8, pcm: &[u8]) {
    if !pcm.is_empty() {
        write_stdout(&crate::frame(channel, pcm));
    }
}

pub fn emit_json(value: &serde_json::Value) {
    let mut line = value.to_string();
    line.push('\n');
    write_stdout(line.as_bytes());
}

/// Exits when the parent closes stdin (or dies), so the helper never keeps capturing alone.
pub fn exit_when_stdin_closes() {
    std::thread::spawn(|| {
        let mut stdin = io::stdin();
        let mut buf = [0u8; 256];
        loop {
            match stdin.read(&mut buf) {
                Ok(0) | Err(_) => exit(0),
                Ok(_) => {}
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panic_payloads_message_is_extracted() {
        assert_eq!(panic_message(&"recorder died"), "recorder died");
        assert_eq!(panic_message(&"recorder died".to_string()), "recorder died");
        let payload: &(dyn Any + Send) = &7;
        assert_eq!(
            panic_message(payload),
            "a panic payload that is not a string"
        );
    }

    #[test]
    fn a_panic_line_names_the_thread_location_and_message_on_one_line() {
        let location = Location::caller();
        let line = panic_line(
            "call",
            Some(location),
            "recorder died: cannot read the node",
        );
        assert_eq!(
            line,
            format!("panic in thread 'call' at {location}: recorder died: cannot read the node")
        );
        assert_eq!(line.lines().count(), 1, "{line}");
        // A message with line breaks stays one line, folded to spaces.
        let folded = panic_line("mic", None, "a\nmessage\r\nover two lines");
        assert_eq!(folded, "panic in thread 'mic': a message  over two lines");
        // Without a location the line still names the thread and the message.
        assert_eq!(
            panic_line("<unnamed>", None, "recorder died"),
            "panic in thread '<unnamed>': recorder died"
        );
    }

    /// Runs in the child of `a_panicking_helper_leaves_a_prefixed_trace` only, which sets the
    /// environment variable: installs the hook and panics, so the parent can read what a
    /// crashing helper leaves on stderr.
    #[test]
    fn panics_in_the_child_process() {
        if std::env::var_os("QUORUM_CAPTURE_CHILD_PANIC").is_none() {
            return;
        }
        log_panics();
        panic!("helper defect under test");
    }

    /// The reason this crate exists: a panic must reach the app, which only passes helper stderr
    /// lines carrying the `quorum-capture: ` prefix to the window and the diagnostics log
    /// (#346). Rust's default hook writes no prefix, so before [`log_panics`] a crash left no
    /// line the app kept.
    #[test]
    fn a_panicking_helper_leaves_a_prefixed_trace() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "stdio::tests::panics_in_the_child_process",
                "--nocapture",
            ])
            .env("QUORUM_CAPTURE_CHILD_PANIC", "1")
            .output()
            .expect("the child test binary runs");
        let stderr = String::from_utf8_lossy(&output.stderr);
        let line = stderr
            .lines()
            .find(|line| line.starts_with("quorum-capture: "))
            .unwrap_or_else(|| panic!("no prefixed line in the child's stderr:\n{stderr}"));
        assert!(line.contains("panic in thread '"), "{line}");
        assert!(line.contains("helper defect under test"), "{line}");
        // The child's panic went through the hook, so the default hook's unprefixed wording —
        // the wording the app drops — printed nothing.
        assert!(!stderr.contains("panicked at "), "{stderr}");
    }
}
