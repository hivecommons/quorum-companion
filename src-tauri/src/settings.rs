//! Where the companion keeps its settings: the hive URL in a small JSON file in the app's config
//! directory, the companion token in the OS credential store (never in the file): the macOS
//! keychain, or Windows Credential Manager (generic credential, the `keyring` crate's
//! `windows-native` backend).
//!
//! The file is saved atomically (a temporary file renamed over it), and a file that exists but
//! cannot be read or parsed is reported by [`load_reported`] rather than silently replaced with
//! the defaults ([#360]): the token lives in the store under the hive URL's account, so a lost
//! `hive_url` strands it.
//!
//! [#360]: https://github.com/hivecommons/quorum-companion/issues/360

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const KEYCHAIN_SERVICE: &str = "dev.hivecommons.quorum-companion";
const SETTINGS_FILE: &str = "settings.json";

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Settings {
    #[serde(default)]
    pub hive_url: String,
    /// Name the hive attributes the microphone channel to; empty = the hive user.
    #[serde(default)]
    pub host_name: String,
    /// Ask before every call (true) or never offer (false).
    #[serde(default = "default_true")]
    pub offer_on_call: bool,
    /// Play Betty's listening chime on this computer when she is about to answer.
    #[serde(default = "default_true")]
    pub listening_chime: bool,
    /// The output device (the helper's `outputs` id) Betty's spoken replies are played into,
    /// normally a virtual microphone; empty = none chosen, so she never speaks.
    #[serde(default)]
    pub speech_device: String,
    /// Clean the captured audio on this computer before upload: high-pass, RNNoise and Silero
    /// speech detection, with non-speech windows sent as digital silence. On by default.
    #[serde(default = "default_true")]
    pub noise_suppression: bool,
    /// Silero speech probability at or above which a 32 ms window is kept, 0..=1.
    #[serde(default = "default_vad_threshold")]
    pub vad_threshold: f32,
    /// Detect a finished turn early with the in-process smart-turn model (smart_turn.rs) and
    /// tell the hive, so it can answer before the speaker's full pause runs out. Off by
    /// default: the consented real-fixture scorecard on quorum-companion#148 governs
    /// enabling it. When the model or its runtime cannot load, or scoring fails, turns end at
    /// the usual pause, as with this off.
    #[serde(default)]
    pub smart_turn: bool,
    /// Transcribe on this computer (Parakeet, spike B) and send text segments instead of the
    /// audio, so the hive needs no transcription service and no audio leaves the laptop. Off by
    /// default: the audio is uploaded for transcription on the hive, as it always was.
    #[serde(default)]
    pub transcribe_locally: bool,
    /// Ask GitHub's releases API for the latest release at most once per launch and show a
    /// notice when one is newer (update.rs). The request goes to GitHub, not to the hive, so
    /// it is easy to turn off.
    #[serde(default = "default_true")]
    pub check_for_updates: bool,
}

fn default_true() -> bool {
    true
}

fn default_vad_threshold() -> f32 {
    crate::denoise::DEFAULT_VAD_THRESHOLD
}

pub fn path(dir: &Path) -> PathBuf {
    dir.join(SETTINGS_FILE)
}

/// The settings as [`load_reported`] answers them.
pub struct Loaded {
    /// The settings to use: the file's when it parsed, the defaults otherwise.
    pub settings: Settings,
    /// Why the defaults are in use: the file exists but could not be read or parsed — the
    /// one-line reason the window shows and the diagnostics log records, so "configuration
    /// lost" (a crash mid-save left a truncated file, [#360]) is told apart from "never
    /// configured" (a missing file, `None`). The file itself is left untouched, so manual
    /// recovery stays possible.
    ///
    /// [#360]: https://github.com/hivecommons/quorum-companion/issues/360
    pub lost: Option<String>,
}

/// The defaults a missing or unusable file falls back to: the same values a fresh install
/// starts from (the `#[serde(default)]` attributes on [`Settings`] spell out why each is what
/// it is).
fn defaults() -> Settings {
    Settings {
        offer_on_call: true,
        listening_chime: true,
        noise_suppression: true,
        vad_threshold: default_vad_threshold(),
        transcribe_locally: false,
        check_for_updates: true,
        ..Settings::default()
    }
}

/// The settings to use, with no report of why: the answer for callers that only act on the
/// values (a capture start, the update check) and cannot do anything with a lost file.
pub fn load(dir: &Path) -> Settings {
    load_reported(dir).settings
}

/// The settings to use and, when the file exists but cannot be read or parsed, why the
/// defaults are in use instead ([#360]): a truncated `settings.json` (a crash or power loss
/// mid-save) must not read as a fresh install, because the token is stored under the hive
/// URL's keyring account ([`account`]) and an emptied `hive_url` strands it.
///
/// [#360]: https://github.com/hivecommons/quorum-companion/issues/360
pub fn load_reported(dir: &Path) -> Loaded {
    let file = path(dir);
    match fs::read_to_string(&file) {
        // A missing file is a fresh install (or a deliberate reset), not a loss.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Loaded {
            settings: defaults(),
            lost: None,
        },
        Err(e) => Loaded {
            settings: defaults(),
            lost: Some(e.to_string()),
        },
        Ok(body) => match serde_json::from_str(&body) {
            Ok(settings) => Loaded {
                settings,
                lost: None,
            },
            Err(e) => Loaded {
                settings: defaults(),
                lost: Some(e.to_string()),
            },
        },
    }
}

pub fn save(dir: &Path, s: &Settings) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let body = serde_json::to_string_pretty(s).map_err(|e| e.to_string())?;
    // Written to a temporary file and renamed, as diagnostics.rs compacts its log, so a crash
    // or power loss mid-save cannot leave a truncated file for load_reported to swallow into
    // defaults ([#360]).
    let file = path(dir);
    let tmp = file.with_extension("json.tmp");
    fs::write(&tmp, body).map_err(|e| e.to_string())?;
    fs::rename(&tmp, &file).map_err(|e| e.to_string())
}

/// The keychain account a hive's token is stored under (one token per hive URL).
fn account(hive_url: &str) -> String {
    hive_url.trim().trim_end_matches('/').to_string()
}

/// The companion token for a hive URL, as the credential store answered: `Ok(None)` is "no token
/// saved", `Ok(Some)` the token, and `Err` that the store could not be read — a locked or
/// unavailable keyring (a Secret Service not unlocked at login on Linux, a locked keychain on
/// macOS), which must not read as "no token saved" ([#338]). The save path ([`set_token`]) has
/// always failed clearly; this makes the read path symmetric.
///
/// [#338]: https://github.com/hivecommons/quorum-companion/issues/338
pub fn token(hive_url: &str) -> Result<Option<String>, String> {
    let entry =
        keyring::Entry::new(KEYCHAIN_SERVICE, &account(hive_url)).map_err(|e| e.to_string())?;
    classified(entry.get_password())
}

/// One `get_password` answer as [`token`] reports it: a blank token counts as none saved, a
/// missing entry is "no token saved", and every other failure — a store that is locked, absent
/// or unavailable — is an error rather than `None`, so it cannot arrive as an empty token and a
/// hive `401`/`403`.
fn classified(result: Result<String, keyring::Error>) -> Result<Option<String>, String> {
    match result {
        Ok(t) => Ok(Some(t).filter(|t| !t.trim().is_empty())),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

pub fn set_token(hive_url: &str, token: &str) -> Result<(), String> {
    let entry =
        keyring::Entry::new(KEYCHAIN_SERVICE, &account(hive_url)).map_err(|e| e.to_string())?;
    if token.trim().is_empty() {
        return match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.to_string()),
        };
    }
    entry.set_password(token.trim()).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_and_default() {
        let dir = std::env::temp_dir().join(format!("qc-settings-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        assert!(load(&dir).offer_on_call);
        assert!(load(&dir).listening_chime);
        assert!(load(&dir).check_for_updates);
        let s = Settings {
            hive_url: "https://h.example".into(),
            host_name: "Ana".into(),
            offer_on_call: false,
            listening_chime: false,
            speech_device: "BlackHole2ch_UID".into(),
            noise_suppression: false,
            vad_threshold: 0.7,
            smart_turn: true,
            transcribe_locally: true,
            check_for_updates: false,
        };
        save(&dir, &s).unwrap();
        assert_eq!(load(&dir), s);
        // Settings saved before the chime existed keep it on.
        fs::write(path(&dir), r#"{"hive_url":"https://h.example"}"#).unwrap();
        assert!(load(&dir).listening_chime);
        // ...and smart-turn off: it is opt-in and stays off for settings that predate it.
        assert!(!load(&dir).smart_turn);
        // ...and no output device for spoken replies.
        assert_eq!(load(&dir).speech_device, "");
        // Settings saved before the speech filter existed turn it on with the default threshold.
        assert!(load(&dir).noise_suppression);
        assert_eq!(
            load(&dir).vad_threshold,
            crate::denoise::DEFAULT_VAD_THRESHOLD
        );
        // ...and local transcription stays off until the person turns it on.
        assert!(!load(&dir).transcribe_locally);
        // ...and the update check stays on for settings that predate it.
        assert!(load(&dir).check_for_updates);
        // A missing file gets the same defaults.
        let fresh = std::env::temp_dir().join(format!("qc-settings-fresh-{}", std::process::id()));
        let _ = fs::remove_dir_all(&fresh);
        assert!(load(&fresh).noise_suppression);
        assert!(!load(&fresh).smart_turn);
        assert!(load(&fresh).check_for_updates);
        assert_eq!(
            load(&fresh).vad_threshold,
            crate::denoise::DEFAULT_VAD_THRESHOLD
        );
        fs::write(path(&dir), "not json").unwrap();
        assert_eq!(load(&dir).hive_url, "");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_save_leaves_no_temporary_file_behind() {
        // The rename must complete the save: a leftover settings.json.tmp would mean the old
        // file was never replaced (#360's failure mode, half-built from the other side).
        let dir = std::env::temp_dir().join(format!("qc-settings-atomic-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        save(&dir, &Settings::default()).unwrap();
        assert!(path(&dir).is_file());
        assert!(
            !dir.join("settings.json.tmp").exists(),
            "the temporary file survived the save"
        );
        // Saving over an existing file replaces it whole, through the same rename.
        save(
            &dir,
            &Settings {
                hive_url: "https://h.example".into(),
                ..Settings::default()
            },
        )
        .unwrap();
        assert_eq!(load(&dir).hive_url, "https://h.example");
        assert!(!dir.join("settings.json.tmp").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_truncated_file_reports_the_loss_and_keeps_the_file() {
        // A crash mid-save (before the fix: a crash mid-write) leaves a truncated file; loading
        // it must say the settings were lost rather than read as a fresh install, and must not
        // touch the file, so recovery or inspection stays possible (#360).
        let dir = std::env::temp_dir().join(format!("qc-settings-lost-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        save(
            &dir,
            &Settings {
                hive_url: "https://h.example".into(),
                ..Settings::default()
            },
        )
        .unwrap();
        // The crash shape: the file cut off inside the JSON body.
        let whole = fs::read_to_string(path(&dir)).unwrap();
        fs::write(path(&dir), &whole[..whole.len() - 10]).unwrap();
        let before = fs::read_to_string(path(&dir)).unwrap();
        let report = load_reported(&dir);
        assert_eq!(report.settings, defaults());
        assert!(
            report.lost.is_some(),
            "a truncated file is a loss, not a reset"
        );
        // The file is left exactly as the crash left it, so recovery stays possible.
        assert_eq!(fs::read_to_string(path(&dir)).unwrap(), before);
        // A file that is not JSON at all is the same loss.
        fs::write(path(&dir), "not json").unwrap();
        assert!(load_reported(&dir).lost.is_some());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_file_is_a_fresh_install_not_a_loss() {
        let dir =
            std::env::temp_dir().join(format!("qc-settings-fresh-report-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let report = load_reported(&dir);
        assert_eq!(report.settings, defaults());
        assert_eq!(
            report.lost, None,
            "no file means never configured, not lost"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn token_accounts_ignore_a_trailing_slash() {
        assert_eq!(account(" https://h.example/ "), "https://h.example");
    }

    #[test]
    fn a_locked_or_unavailable_store_is_an_error_not_no_token() {
        assert_eq!(classified(Ok("t".into())), Ok(Some("t".into())));
        // A blank secret counts as none saved, as before.
        assert_eq!(classified(Ok("  ".into())), Ok(None));
        // A missing entry is "no token saved".
        assert_eq!(classified(Err(keyring::Error::NoEntry)), Ok(None));
        // The locked-store shape (keyring 3's NoStorageAccess) and any other store failure read
        // as an error (#338), so the read path cannot flatten into "no token saved".
        assert!(classified(Err(keyring::Error::NoStorageAccess(
            "keyring is locked".into()
        )))
        .is_err());
        assert!(classified(Err(keyring::Error::TooLong("password".into(), 1))).is_err());
    }
}
