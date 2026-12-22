//! The standalone spike B scorecard harness (#160): the app modules the scorecard tests live
//! in, compiled without the app crate, so `scripts/spike-b/score.sh --standalone` can run the
//! same `spike_b_fixture` measurement on a machine that cannot build `src-tauri` — Linux
//! without the Tauri system libraries (webkit2gtk and friends), where a capture-path
//! measurement would otherwise be impossible. Every module is included by path from
//! `src-tauri/src`, the `scripts/spike-a` pattern, so the harness measures the shipped code,
//! not a copy; the scorecard itself (`parakeet/scorecard.rs`, with its `spike_b_fixture`
//! test) arrives through `parakeet/mod.rs`'s own `#[cfg(test)] mod scorecard;` exactly as in
//! the app crate.
//!
//! The one difference from an in-app run is which ONNX Runtime library the scorecard loads:
//! `runtime()` looks beside this crate's manifest, so pass the staged library explicitly with
//! `QUORUM_SPIKE_B_RUNTIME` (score.sh --standalone points it at `src-tauri/smart-turn/`, the
//! directory `scripts/fetch-smart-turn.sh` stages). Nothing here is reachable from the
//! capture path and CI never builds it.

#[path = "../../../../src-tauri/src/audio.rs"]
pub mod audio;
#[path = "../../../../src-tauri/src/denoise.rs"]
pub mod denoise;
#[path = "../../../../src-tauri/src/ort_runtime.rs"]
pub mod ort_runtime;
#[path = "../../../../src-tauri/src/parakeet/mod.rs"]
pub mod parakeet;
#[path = "../../../../src-tauri/src/smart_turn.rs"]
pub mod smart_turn;
