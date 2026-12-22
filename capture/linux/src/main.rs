//! quorum-capture: the Linux capture module of the Quorum companion.
//!
//! The Tauri app runs this helper as a child process, like the macOS helper in capture/macos. It
//! never talks to the network; it only reads audio on this computer and writes to stdout.
//!
//!   quorum-capture detect          JSON lines on stdout when a meeting app starts or stops using
//!                                  the microphone (its PipeWire recording stream is running). A
//!                                  microphone-using process that matches no table entry is
//!                                  reported once per use as {"event": "unrecognized_app",
//!                                  "bundle_id": ...} (#257): the app records it as one line in
//!                                  the local diagnostics log, the project's only signal that a
//!                                  vendor renamed a binary.
//!   quorum-capture list            One JSON array of the meeting apps that are running.
//!   quorum-capture capture <app>   Captures that app's output stream node (PipeWire per-node
//!                                  capture with `pw-record`, falling back to the PulseAudio
//!                                  monitor of its sink-input with `parec` on pipewire-pulse)
//!                                  and the default source as the microphone, as 16 kHz mono
//!                                  s16le PCM. Frames on stdout: 1 byte channel (0 = call,
//!                                  1 = mic), 4 bytes little-endian length, then the PCM bytes.
//!   quorum-capture outputs         One JSON array of the audio output devices (PipeWire
//!                                  `Audio/Sink` nodes): `[{"id", "name", "virtual"}]`, `id`
//!                                  being the `node.name`.
//!   quorum-capture play <device>   Reads one WAV (PCM, 16-bit, mono, 24 kHz) from stdin until
//!                                  EOF and plays it into that sink only (`pw-play`, falling
//!                                  back to `paplay` on pipewire-pulse), never on the default
//!                                  output. Exits 0 once played, non-zero with a one-line
//!                                  reason on stderr otherwise.
//!
//! The app id (`bundle_id` in the JSON) is a short executable name, e.g. `zoom` or `chrome`.
//! The helper exits when its stdin closes, so it never outlives the app; it stops its recorders
//! first, and they also get SIGTERM if the helper dies. Logs go to stderr.

// The pure modules are only wired up on Linux; elsewhere they are built for their tests.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

mod apps;
mod graph;
mod pcm;
#[cfg(target_os = "linux")]
mod pipewire;

use quorum_capture_common::stdio::log;

/// Stops the recorders and exits.
fn shutdown(code: i32) -> ! {
    #[cfg(target_os = "linux")]
    pipewire::stop_recorders();
    std::process::exit(code)
}

const USAGE: &str = "usage: quorum-capture detect | list | capture <app> | outputs | play <device>";

#[cfg(target_os = "linux")]
fn main() {
    // First, so a panic anywhere below reaches the app instead of being dropped (#346).
    quorum_capture_common::stdio::log_panics();
    quorum_capture_common::stdio::set_exit_hook(|code| shutdown(code));
    let args: Vec<String> = std::env::args().collect();
    match (args.get(1).map(String::as_str), args.get(2)) {
        (Some("detect"), _) => {
            quorum_capture_common::stdio::exit_when_stdin_closes();
            pipewire::run_detect()
        }
        (Some("list"), _) => pipewire::run_list(),
        (Some("capture"), Some(app)) => {
            quorum_capture_common::stdio::exit_when_stdin_closes();
            pipewire::run_capture(app)
        }
        (Some("outputs"), _) => pipewire::run_outputs(),
        // stdin carries the WAV here, so its end is no reason to exit.
        (Some("play"), Some(device)) => pipewire::run_play(device),
        _ => {
            log(USAGE);
            std::process::exit(64);
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn main() {
    log(USAGE);
    log("this capture module runs on Linux; macOS uses capture/macos");
    std::process::exit(69);
}
