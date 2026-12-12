//! The process's one ONNX Runtime environment.
//!
//! `ort` 2.0.0-rc.14 removed the global environment that `EnvironmentBuilder::commit` used to
//! install, and sessions are now built from an explicit [`Environment`]. ONNX Runtime still
//! allows only one environment per process, and the app ships one runtime
//! (`scripts/fetch-smart-turn.sh`) for both the smart-turn and Parakeet engines, so the first
//! load creates the environment and every later load shares it. That is the same sharing the
//! old `commit()` (which returned `false` when an environment already existed) provided.

use std::path::Path;
use std::sync::{Mutex, OnceLock};

use ort::environment::Environment;

static ENVIRONMENT: OnceLock<Environment> = OnceLock::new();
/// Serializes the first load so two engines starting together cannot both call
/// `EnvironmentBuilder::build`, which errors once an environment exists.
static INIT: Mutex<()> = Mutex::new(());

/// Loads ONNX Runtime from `runtime` the first time and returns the shared environment. Later
/// calls ignore `runtime` and return the same environment.
pub fn environment(runtime: &Path) -> Result<Environment, String> {
    if let Some(environment) = ENVIRONMENT.get() {
        return Ok(environment.clone());
    }
    let _guard = INIT
        .lock()
        .map_err(|_| "the ONNX Runtime initializer was poisoned".to_string())?;
    if let Some(environment) = ENVIRONMENT.get() {
        return Ok(environment.clone());
    }
    let environment = ort::init_from(runtime)
        .map_err(|e| e.to_string())?
        .with_name("quorum-companion")
        .build()
        .map_err(|e| e.to_string())?;
    Ok(ENVIRONMENT.get_or_init(|| environment).clone())
}
