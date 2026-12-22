//! quorum-capture: the Windows capture module of the Quorum companion.
//!
//! The Tauri app runs this helper as a child process, like the macOS helper in capture/macos. It
//! never talks to the network; it only reads audio on this computer and writes to stdout.
//!
//!   quorum-capture detect          JSON lines on stdout when a meeting app starts or stops using
//!                                  the microphone (WASAPI audio session enumeration). A
//!                                  microphone-using process that matches no table entry is
//!                                  reported once per use as {"event": "unrecognized_app",
//!                                  "bundle_id": ...} (#257): the app records it as one line in
//!                                  the local diagnostics log, the project's only signal that a
//!                                  vendor renamed an executable.
//!   quorum-capture list            One JSON array of the meeting apps that are running.
//!   quorum-capture outputs         One JSON array of active render endpoints.
//!   quorum-capture play <id>       Plays a 24 kHz mono s16le WAV from stdin on that endpoint.
//!   quorum-capture capture <exe>   Captures that app's audio, with its whole process tree
//!                                  (WASAPI process loopback, Windows 10 2004 or later), and the
//!                                  default microphone, as 16 kHz mono s16le PCM. Frames on
//!                                  stdout: 1 byte channel (0 = call, 1 = mic), 4 bytes
//!                                  little-endian length, then the PCM bytes.
//!
//! The app id (`bundle_id` in the JSON) is the meeting app's executable name, e.g. `zoom.exe`.
//! The helper exits when its stdin closes, so it never outlives the app. Logs go to stderr.

// The pure modules are only wired up on Windows; elsewhere they are built for their tests.
#![cfg_attr(not(windows), allow(dead_code))]

mod apps;
mod pcm;
mod playback;
#[cfg(windows)]
mod wasapi;

use quorum_capture_common::stdio::log;

const USAGE: &str = "usage: quorum-capture detect | list | capture <exe> | outputs | play <id>";

#[cfg(windows)]
fn main() {
    // First, so a panic anywhere below reaches the app instead of being dropped (#346).
    quorum_capture_common::stdio::log_panics();
    let args: Vec<String> = std::env::args().collect();
    match (args.get(1).map(String::as_str), args.get(2)) {
        (Some("detect"), _) => {
            quorum_capture_common::stdio::exit_when_stdin_closes();
            wasapi::run_detect()
        }
        (Some("list"), _) => wasapi::run_list(),
        (Some("outputs"), None) => wasapi::run_outputs(),
        (Some("play"), Some(id)) if args.len() == 3 => wasapi::run_play(id),
        (Some("capture"), Some(exe)) => {
            quorum_capture_common::stdio::exit_when_stdin_closes();
            wasapi::run_capture(exe)
        }
        _ => {
            log(USAGE);
            std::process::exit(64);
        }
    }
}

#[cfg(not(windows))]
fn main() {
    log(USAGE);
    log("this capture module runs on Windows; macOS uses capture/macos");
    std::process::exit(69);
}
