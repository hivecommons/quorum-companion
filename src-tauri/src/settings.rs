//! Where the companion keeps its settings: the hive URL in a small JSON file in the app's config
//! directory, the companion token in the OS credential store (never in the file): the macOS
//! keychain, or Windows Credential Manager (generic credential, the `keyring` crate's
//! `v1` Windows backend). The file is saved by writing a temporary file and renaming it
//! over the old one, so a crash mid-save cannot leave a half file; a file that exists but
//! cannot be read or parsed is reported by [`load`], never silently read as defaults (#360).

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
    /// Live in the macOS menu bar instead of the Dock, with no window until opened (menubar.rs,
    /// #270). Off by default, macOS only for now; on the other platforms it is a preference
    /// nothing reads. Unlike start at login it is stored here, because a window model is the
    /// app's own state, not an OS registration that could be the truth of the setting.
    #[serde(default)]
    pub menu_bar_only: bool,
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

/// The values a fresh install starts from — and the fallback when the settings file exists but
/// cannot be used. These are the file format's defaults (the serde defaults), not
/// [`Settings::default`]'s: the derive makes every bool false, the format makes the
/// on-by-default toggles true.
fn unconfigured() -> Settings {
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

/// The settings as they could be read, and why they could not when they could not. A missing
/// file is a fresh install (the defaults, no error). A file that exists but cannot be read or
/// parsed — a crash or power loss mid-save on a build before #360 could leave one — still
/// yields the defaults, but the file is left untouched (so recovery is possible) and the
/// reason is in `error`, so the window can say the settings were lost instead of looking
/// freshly installed and stranding the token saved under the now-empty hive URL's keychain
/// account ([#360](https://github.com/hivecommons/quorum-companion/issues/360)).
pub struct Loaded {
    pub settings: Settings,
    pub error: Option<String>,
}

pub fn load(dir: &Path) -> Loaded {
    let file = path(dir);
    let body = match fs::read_to_string(&file) {
        Ok(body) => body,
        // A missing file is the first launch, not a fault.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Loaded {
                settings: unconfigured(),
                error: None,
            }
        }
        Err(e) => {
            return Loaded {
                settings: unconfigured(),
                error: Some(format!("cannot read the settings file: {e}")),
            }
        }
    };
    match serde_json::from_str(&body) {
        Ok(settings) => Loaded {
            settings,
            error: None,
        },
        Err(e) => Loaded {
            settings: unconfigured(),
            error: Some(format!("the settings file is damaged: {e}")),
        },
    }
}

pub fn save(dir: &Path, s: &Settings) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let body = serde_json::to_string_pretty(s).map_err(|e| e.to_string())?;
    // Written to a temporary file in the same directory and renamed over the old one — the
    // pattern diagnostics.rs's compact() uses — so a crash or power loss mid-save cannot leave
    // a half file that the next launch would read as defaults (#360).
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

    /// The fresh-install defaults are declared twice — the serde defaults govern a settings
    /// file written before a field existed (its key is missing, so the format's default fills
    /// it in), `unconfigured()` governs a fresh install and a damaged file (#360) — and
    /// nothing tied the two together: the `..Settings::default()` spread absorbs a new field
    /// without a compile error, so an on-by-default toggle forgotten in `unconfigured()`
    /// makes a fresh install and an upgrade silently disagree, the divergence #360 was filed
    /// to keep observable. This is the tie (#566): serialize `unconfigured()` as the file
    /// format does, reduce it to the empty object a file written before every field looks
    /// like, read it back — which is the serde defaults — and the two must be equal, with
    /// no hand-written per-field assert to remember to extend.
    #[test]
    fn the_serde_defaults_and_the_fresh_install_defaults_agree() {
        let mut file = serde_json::to_value(unconfigured())
            .unwrap()
            .as_object()
            .expect("a struct serializes to a JSON object")
            .clone();
        // Every key a settings file written before a field existed lacks.
        file.clear();
        let read: Settings = serde_json::from_value(serde_json::Value::Object(file)).unwrap();
        assert_eq!(
            read,
            unconfigured(),
            "the file format's defaults and the fresh-install defaults disagree: a fresh \
             install and an upgrade over an existing settings.json silently get different \
             settings"
        );
    }

    #[test]
    fn settings_round_trip_and_default() {
        let dir = std::env::temp_dir().join(format!("qc-settings-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        assert!(load(&dir).settings.offer_on_call);
        assert!(load(&dir).settings.listening_chime);
        assert!(load(&dir).settings.check_for_updates);
        // A missing file is the first launch, not a fault.
        assert_eq!(load(&dir).error, None);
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
            menu_bar_only: true,
        };
        save(&dir, &s).unwrap();
        assert_eq!(load(&dir).settings, s);
        // Settings saved before the chime existed keep it on.
        fs::write(path(&dir), r#"{"hive_url":"https://h.example"}"#).unwrap();
        assert!(load(&dir).settings.listening_chime);
        // ...and smart-turn off: it is opt-in and stays off for settings that predate it.
        assert!(!load(&dir).settings.smart_turn);
        // ...and no output device for spoken replies.
        assert_eq!(load(&dir).settings.speech_device, "");
        // Settings saved before the speech filter existed turn it on with the default threshold.
        assert!(load(&dir).settings.noise_suppression);
        assert_eq!(
            load(&dir).settings.vad_threshold,
            crate::denoise::DEFAULT_VAD_THRESHOLD
        );
        // ...and local transcription stays off until the person turns it on.
        assert!(!load(&dir).settings.transcribe_locally);
        // ...and the update check stays on for settings that predate it.
        assert!(load(&dir).settings.check_for_updates);
        // ...and the menu-bar mode stays off: it is opt-in, so settings that predate it keep
        // the ordinary windowed app (#270).
        assert!(!load(&dir).settings.menu_bar_only);
        // A missing file gets the same defaults.
        let fresh = std::env::temp_dir().join(format!("qc-settings-fresh-{}", std::process::id()));
        let _ = fs::remove_dir_all(&fresh);
        assert!(load(&fresh).settings.noise_suppression);
        assert!(!load(&fresh).settings.smart_turn);
        assert!(load(&fresh).settings.check_for_updates);
        assert!(!load(&fresh).settings.menu_bar_only);
        assert_eq!(
            load(&fresh).settings.vad_threshold,
            crate::denoise::DEFAULT_VAD_THRESHOLD
        );
        fs::write(path(&dir), "not json").unwrap();
        assert_eq!(load(&dir).settings.hive_url, "");
        assert!(
            load(&dir).error.is_some(),
            "an unparseable file is reported"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_damaged_settings_file_is_reported_and_left_in_place() {
        // #360: a crash or power loss mid-save on a build before the atomic save could leave a
        // file like this, and load() swallowed it into defaults with no trace — stranding the
        // token saved under the now-empty hive URL's keychain account. The values still fall
        // back, but the reason is reported and the file is kept for recovery.
        let dir = std::env::temp_dir().join(format!("qc-settings-damaged-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let truncated = r#"{"hive_url":"https://h.example","host_name":"An"#;
        fs::create_dir_all(&dir).unwrap();
        fs::write(path(&dir), truncated).unwrap();
        let loaded = load(&dir);
        assert_eq!(loaded.settings.hive_url, "");
        assert!(loaded.settings.offer_on_call, "the values fall back");
        let error = loaded.error.expect("a damaged file is reported");
        assert!(
            error.contains("damaged"),
            "the error names the cause: {error}"
        );
        // The file is left untouched, so a fix or manual recovery is still possible.
        assert_eq!(fs::read_to_string(path(&dir)).unwrap(), truncated);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unreadable_settings_file_is_reported_too() {
        // The read side of #360: any read failure, not only a parse failure, is its own answer
        // rather than a silent fresh install. A directory in the file's place fails the read on
        // every platform without depending on permissions.
        let dir = std::env::temp_dir().join(format!("qc-settings-unread-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(path(&dir)).unwrap();
        let loaded = load(&dir);
        assert!(loaded.settings.offer_on_call);
        assert!(loaded.error.is_some(), "an unreadable file is reported");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_replaces_the_file_and_leaves_no_temporary_behind() {
        let dir = std::env::temp_dir().join(format!("qc-settings-atomic-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let s = Settings {
            hive_url: "https://h.example".into(),
            ..unconfigured()
        };
        save(&dir, &s).unwrap();
        assert_eq!(load(&dir).settings, s);
        assert!(
            !dir.join("settings.json.tmp").exists(),
            "the temporary file is renamed away"
        );
        // A leftover temporary (a crash between write and rename, or one left by an older
        // build) is never read as settings.
        fs::write(dir.join("settings.json.tmp"), "not json").unwrap();
        assert_eq!(load(&dir).settings, s);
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
        // The locked-store shape (keyring's NoStorageAccess) and any other store failure read
        // as an error (#338), so the read path cannot flatten into "no token saved".
        assert!(classified(Err(keyring::Error::NoStorageAccess(
            "keyring is locked".into()
        )))
        .is_err());
        assert!(classified(Err(keyring::Error::TooLong("password".into(), 1))).is_err());
    }
}
