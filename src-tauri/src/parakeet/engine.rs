// Parakeet model download and lifecycle, adapted from Meetily (MIT)
// <frontend/src-tauri/src/parakeet_engine/parakeet_engine.rs at commit 2166bc6>.
//
// Copyright (c) 2024 Zackriya Solutions (Meetily, MIT)
//
// Adapted for the companion (hivecommons/hive#21410, spike B):
// - the tokio download state machine (watch channels, cancellation tokens, revision counters)
//   became one blocking function under a mutex, matching the companion's std-thread style;
// - a failed or cancelled download leaves the partial files on disk and a retry resumes them.
// - every artifact is also pinned by SHA-256 (#113), checked after a download and before a load.
// - companion additions beyond Meetily (#275): downloads serialize on a process-wide lock (the
//   Settings pre-download and a capture start write the same files) and refuse to start when the
//   volume cannot fit what is still missing.
// The model catalog (the pinned HuggingFace revision and the exact artifact byte sizes), the
// exact-size validation and the Range-resume behavior are otherwise Meetily's.

//! The Parakeet model on disk: one pinned int8 export, downloaded on first use (never bundled),
//! validated by exact byte sizes and SHA-256, with partial downloads resumed.
//!
//! The model is Parakeet TDT 0.6B v3 (NVIDIA NeMo, CC-BY-4.0) as an int8 ONNX export by
//! istupakov, pinned to one HuggingFace revision. Four artifacts, 670,619,706 bytes in all. The
//! exact sizes are the cheap check (a truncated file is resumed); the SHA-256 pins are the
//! integrity check, run once a download completes and again before the model is loaded into
//! ONNX Runtime. A file whose digest does not match is deleted so the next attempt re-fetches
//! it, the same bar `scripts/fetch-smart-turn.sh` holds the smart-turn model to.
//!
//! The download runs at a capture start (first use) or ahead of one, from the Settings action
//! #275 added; either way it is one download at a time and it refuses to start when the volume
//! holding the model directory cannot fit the bytes still missing.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use crate::parakeet::model::{ParakeetError, ParakeetModel};

/// The one model the companion uses: Parakeet TDT 0.6B v3, int8 ONNX.
pub const MODEL_NAME: &str = "parakeet-tdt-0.6b-v3-int8";

/// One file of the export, with the exact byte count and the SHA-256 (lowercase hex) a complete
/// download has.
struct Artifact {
    filename: &'static str,
    exact_bytes: u64,
    sha256: &'static str,
}

const ARTIFACTS: &[Artifact] = &[
    Artifact {
        filename: "encoder-model.int8.onnx",
        exact_bytes: 652_183_999,
        sha256: "6139d2fa7e1b086097b277c7149725edbab89cc7c7ae64b23c741be4055aff09",
    },
    Artifact {
        filename: "decoder_joint-model.int8.onnx",
        exact_bytes: 18_202_004,
        sha256: "eea7483ee3d1a30375daedc8ed83e3960c91b098812127a0d99d1c8977667a70",
    },
    Artifact {
        filename: "nemo128.onnx",
        exact_bytes: 139_764,
        sha256: "a9fde1486ebfcc08f328d75ad4610c67835fea58c73ba57e3209a6f6cf019e9f",
    },
    Artifact {
        filename: "vocab.txt",
        exact_bytes: 93_939,
        sha256: "d58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d",
    },
];

/// The pinned HuggingFace revision the artifacts come from. Upstream rewrote the repository's
/// history (a later "Update INT8 decoder quantization" commit replaced the int8 artifacts), so
/// the revision this pin first named stopped resolving and every fresh download 404'd on its
/// first artifact; it moved to this one, whose four artifacts are byte-identical to the SHA-256
/// pins above (each re-verified against the pins at the move, #386).
pub const SOURCE_BASE_URL: &str = "https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/676e7dfc730a954fba4463b3c03611ab513fa273";

/// The host the artifacts download from — `SOURCE_BASE_URL`'s own host, read off the URL so the
/// two cannot drift apart — for the download's HTTP-error message. `hive answered <status>` is
/// the hive client's wording for an actual hive refusal (`src-tauri/src/hive.rs`) and the
/// runbook's row routing it to hive reachability; a Hugging Face status must not wear it (#322).
fn source_host() -> &'static str {
    let after_scheme = SOURCE_BASE_URL
        .strip_prefix("https://")
        .unwrap_or(SOURCE_BASE_URL);
    after_scheme.split('/').next().unwrap_or(after_scheme)
}

/// The whole export's byte count.
pub const TOTAL_BYTES: u64 = 652_183_999 + 18_202_004 + 139_764 + 93_939;

/// How often the download progress is reported.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);
/// A download that receives nothing for this long fails (a retry resumes where it stopped).
const STALL_TIMEOUT: Duration = Duration::from_secs(30);

/// Download progress for the window: whole percents, and the bytes behind them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Progress {
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub percent: u8,
}

impl Progress {
    fn new(downloaded: u64, total: u64) -> Self {
        let percent = if total > 0 {
            ((downloaded as f64 / total as f64) * 100.0).min(99.0) as u8
        } else {
            0
        };
        Progress {
            downloaded_bytes: downloaded,
            total_bytes: total,
            percent,
        }
    }
}

/// True when every artifact is on disk with exactly its pinned size.
pub fn is_downloaded(model_dir: &Path) -> bool {
    validate(model_dir, ARTIFACTS).is_ok()
}

/// Every artifact present with exactly its pinned size, else why not. Which catalog is checked
/// is a parameter so [`download_catalog`] can verify the catalog it fetched (#555).
fn validate(model_dir: &Path, artifacts: &[Artifact]) -> Result<(), String> {
    for artifact in artifacts {
        let path = model_dir.join(artifact.filename);
        let len = fs::metadata(&path)
            .map_err(|e| format!("{}: {e}", artifact.filename))?
            .len();
        if len != artifact.exact_bytes {
            return Err(format!(
                "{} has {len} bytes, expected {}",
                artifact.filename, artifact.exact_bytes
            ));
        }
    }
    Ok(())
}

/// The SHA-256 of the file at `path`, lowercase hex.
fn sha256_hex(path: &Path) -> std::io::Result<String> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        let read = file.read(&mut buf)?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// Every artifact present with its pinned size and SHA-256. A file whose digest does not match
/// is deleted, so the next download fetches it again instead of trusting its size.
fn verify(model_dir: &Path, artifacts: &[Artifact]) -> Result<(), String> {
    validate(model_dir, artifacts)?;
    verify_artifacts(model_dir, artifacts)
}

fn verify_artifacts(model_dir: &Path, artifacts: &[Artifact]) -> Result<(), String> {
    for artifact in artifacts {
        let path = model_dir.join(artifact.filename);
        let actual = sha256_hex(&path).map_err(|e| format!("{}: {e}", artifact.filename))?;
        if actual != artifact.sha256 {
            let _ = fs::remove_file(&path);
            return Err(format!(
                "{} failed its SHA-256 check (got {actual}); deleted it so a retry re-fetches it",
                artifact.filename
            ));
        }
    }
    Ok(())
}

/// The model directory under the app's data directory.
pub fn model_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("models").join("parakeet").join(MODEL_NAME)
}

/// The bytes of the model already on disk, each partial file counted up to its pinned size: what
/// a download still has to fetch, and the number the disk-space check below needs.
fn bytes_on_disk(model_dir: &Path, artifacts: &[Artifact]) -> u64 {
    artifacts
        .iter()
        .map(|a| {
            fs::metadata(model_dir.join(a.filename))
                .map(|m| m.len().min(a.exact_bytes))
                .unwrap_or(0)
        })
        .sum()
}

/// Why a download that cannot fit is refused (#275's disk-space check): `None` when it fits — or
/// when the free space is unknown (`available` is `None`), because an answer that could not be
/// had must not refuse a download that could succeed.
fn disk_space_error(available: Option<u64>, needed: u64) -> Option<String> {
    let available = available?;
    (needed > available).then(|| {
        format!(
            "not enough space on this computer for the model: about {} MB free, about {} MB still to download",
            available / 1_000_000,
            needed / 1_000_000,
        )
    })
}

/// The bytes free on the volume holding `dir`, which must exist. `None` when the platform answer
/// cannot be had; the caller treats that as unknown, not as zero.
#[cfg(unix)]
fn available_bytes(dir: &Path) -> Option<u64> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let path = CString::new(dir.as_os_str().as_bytes()).ok()?;
    let mut stats: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: statvfs only reads the NUL-terminated `path` and writes into `stats`, both of
    // which outlive the call.
    let ok = unsafe { libc::statvfs(path.as_ptr(), &mut stats) } == 0;
    ok.then(|| stats.f_bavail as u64 * stats.f_frsize as u64)
}

/// The Windows half of [`available_bytes`]: GetDiskFreeSpaceExW on the volume holding `dir`.
#[cfg(windows)]
fn available_bytes(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    let mut path: Vec<u16> = dir.as_os_str().encode_wide().collect();
    path.push(0);
    let mut free = 0u64;
    // SAFETY: GetDiskFreeSpaceExW only reads the NUL-terminated `path` and writes into `free`;
    // the two null pointers are optional out-parameters it may skip.
    let answer = unsafe {
        windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
            path.as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    (answer != 0).then_some(free)
}

/// One download at a time, process-wide: the Settings pre-download (#275) and a capture start's
/// first-use download write the same files, and two at once would append to one artifact twice.
/// A second caller waits here; when the first is done every artifact is complete, so the
/// waiter's own pass below skips them and only re-verifies.
static DOWNLOAD_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Downloads the model into `model_dir` (resuming partial artifacts), reporting progress.
/// Returns the bytes fetched this call. A file whose size does not match the pin is restarted
/// from zero (or resumed when it is short, if the server honors Range). Refused before any bytes
/// move when the volume holding `model_dir` cannot fit what is still missing.
///
/// `base_url` is where the artifacts come from — [`SOURCE_BASE_URL`] from every caller, and a
/// loopback server from the tests, the same injection point `update.rs::check` and
/// `hive.rs::Hive::new` already give their endpoints (#555). The HTTP-error wording still names
/// [`source_host`], the pinned model server, because the runbook routes on it whatever URL the
/// bytes came from.
pub fn download(
    model_dir: &Path,
    base_url: &str,
    progress: impl FnMut(Progress),
) -> Result<u64, String> {
    download_catalog(model_dir, base_url, ARTIFACTS, progress)
}

/// The download state machine over one catalog: [`download`] over the shipped `ARTIFACTS`, and
/// the tests over a tiny fake so no real bytes move (#555). The catalog is a parameter for the
/// same reason `base_url` is: the shipped one's sizes are pinned at hundreds of megabytes.
fn download_catalog(
    model_dir: &Path,
    base_url: &str,
    artifacts: &[Artifact],
    mut progress: impl FnMut(Progress),
) -> Result<u64, String> {
    // Poisoning is ignored on purpose: a download that panicked mid-write left partial files,
    // which the resume logic below handles like any other interrupted download.
    let _one_at_a_time = DOWNLOAD_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    fs::create_dir_all(model_dir).map_err(|e| e.to_string())?;
    let mut fetched = 0u64;
    let mut confirmed = bytes_on_disk(model_dir, artifacts);
    let total_bytes: u64 = artifacts.iter().map(|a| a.exact_bytes).sum();
    if let Some(reason) = disk_space_error(available_bytes(model_dir), total_bytes - confirmed) {
        return Err(reason);
    }
    let client = reqwest::blocking::Client::builder()
        .user_agent(concat!("quorum-companion/", env!("CARGO_PKG_VERSION")))
        .timeout(STALL_TIMEOUT)
        .connect_timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?;
    let mut last_report = Instant::now();
    progress(Progress::new(confirmed, total_bytes));
    for artifact in artifacts {
        let path = model_dir.join(artifact.filename);
        let local = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        if local == artifact.exact_bytes {
            continue;
        }
        // A file that is too long cannot be resumed; start it over.
        let mut resume_from = if local > artifact.exact_bytes {
            0
        } else {
            local
        };
        let url = format!("{base_url}/{}", artifact.filename);
        let mut request = client.get(&url);
        if resume_from > 0 {
            request = request.header(reqwest::header::RANGE, format!("bytes={resume_from}-"));
        }
        let mut response = request
            .send()
            .map_err(|e| format!("{}: {e}", artifact.filename))?;
        let append = match response.status() {
            reqwest::StatusCode::PARTIAL_CONTENT => true,
            reqwest::StatusCode::OK => {
                // The server ignored the Range; whatever is on disk is not usable.
                resume_from = 0;
                false
            }
            status => {
                // Named for the model server, not the hive: this request went to Hugging Face,
                // and the runbook routes a `hive answered` status to hive reachability (#322).
                return Err(format!(
                    "{}: {} answered {status}",
                    artifact.filename,
                    source_host()
                ));
            }
        };
        let mut file = if append {
            fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .map_err(|e| format!("{}: {e}", artifact.filename))?
        } else {
            fs::OpenOptions::new()
                .create(true)
                .truncate(true)
                .write(true)
                .open(&path)
                .map_err(|e| format!("{}: {e}", artifact.filename))?
        };
        let mut artifact_bytes = resume_from;
        let mut chunk = [0u8; 256 * 1024];
        loop {
            let read = response
                .read(&mut chunk)
                .map_err(|e| format!("{}: {e}", artifact.filename))?;
            if read == 0 {
                break;
            }
            if artifact_bytes + read as u64 > artifact.exact_bytes {
                return Err(format!(
                    "{} is larger than the pinned {} bytes",
                    artifact.filename, artifact.exact_bytes
                ));
            }
            file.write_all(&chunk[..read])
                .map_err(|e| format!("{}: {e}", artifact.filename))?;
            artifact_bytes += read as u64;
            fetched += read as u64;
            confirmed += read as u64;
            if last_report.elapsed() >= PROGRESS_INTERVAL {
                progress(Progress::new(confirmed, total_bytes));
                last_report = Instant::now();
            }
        }
        if artifact_bytes != artifact.exact_bytes {
            return Err(format!(
                "{} stopped at {artifact_bytes} of {} bytes",
                artifact.filename, artifact.exact_bytes
            ));
        }
    }
    verify(model_dir, artifacts)?;
    progress(Progress {
        downloaded_bytes: total_bytes,
        total_bytes,
        percent: 100,
    });
    Ok(fetched)
}

/// The loaded model behind a mutex, shared by both capture channels.
pub struct Engine {
    model: std::sync::Mutex<Option<ParakeetModel>>,
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Engine")
            .field("loaded", &self.loaded())
            .finish()
    }
}

impl Engine {
    pub fn new() -> Engine {
        Engine {
            model: std::sync::Mutex::new(None),
        }
    }

    /// Loads the model (downloading it first when it is not on disk). `runtime` is the ONNX
    /// Runtime library the bundle already ships. Loading a different model than the one already
    /// held replaces it; the one pinned here is the only catalog entry.
    pub fn load(&self, model_dir: &Path, runtime: &Path) -> Result<(), String> {
        if !is_downloaded(model_dir) {
            download(model_dir, SOURCE_BASE_URL, |_| {})?;
        }
        // The pinned digests, not the sizes, decide what reaches ONNX Runtime's parser.
        verify(model_dir, ARTIFACTS)?;
        let model = ParakeetModel::new(model_dir, runtime).map_err(|e| e.to_string())?;
        *self.model.lock().map_err(|e| e.to_string())? = Some(model);
        Ok(())
    }

    /// True when a model is loaded. (Used by the tests; kept for the spike scorecard harness.)
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn loaded(&self) -> bool {
        self.model.lock().map(|m| m.is_some()).unwrap_or(false)
    }

    /// Transcribes 16 kHz mono samples in -1..1, one utterance at a time.
    pub fn transcribe(&self, samples: &[f32]) -> Result<String, String> {
        let mut guard = self.model.lock().map_err(|e| e.to_string())?;
        let model = guard.as_mut().ok_or("no Parakeet model loaded")?;
        let result = model
            .transcribe_samples(samples.to_vec())
            .map_err(|e: ParakeetError| e.to_string())?;
        Ok(result.text.trim().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread::JoinHandle;

    #[test]
    fn the_catalog_sums_to_the_pinned_total() {
        assert_eq!(TOTAL_BYTES, 670_619_706);
        assert_eq!(
            ARTIFACTS.iter().map(|a| a.exact_bytes).sum::<u64>(),
            TOTAL_BYTES
        );
    }

    #[test]
    fn validation_rejects_short_long_and_missing_files() {
        let dir = std::env::temp_dir().join(format!("qc-parakeet-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        assert!(validate(&dir, ARTIFACTS).is_err());
        fs::create_dir_all(&dir).unwrap();
        for a in ARTIFACTS {
            fs::write(dir.join(a.filename), vec![0u8; a.exact_bytes as usize]).unwrap();
        }
        assert!(validate(&dir, ARTIFACTS).is_ok());
        fs::write(dir.join("vocab.txt"), vec![0u8; 10]).unwrap();
        assert!(validate(&dir, ARTIFACTS).is_err());
        fs::remove_file(dir.join("vocab.txt")).unwrap();
        assert!(validate(&dir, ARTIFACTS).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_catalog_pins_a_sha256_for_every_artifact() {
        for a in ARTIFACTS {
            assert_eq!(a.sha256.len(), 64, "{}", a.filename);
            let hex = a.sha256.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'));
            assert!(hex, "{}", a.filename);
        }
    }

    #[test]
    fn the_source_url_names_the_live_revision_the_pins_were_reverified_against() {
        // The pin is load-bearing (#386): upstream rewrote the model repository's history, so the
        // revision the URL first named stopped resolving and every fresh download failed with a
        // 404 on its first artifact, while the four artifacts' bytes lived on at this revision.
        // This pins the whole URL — host, repository, and the one revision whose four artifacts
        // were re-verified byte-identical to the SHA-256 pins above — so a dead, truncated or
        // wrong-repository pin cannot come back silently. Moving the pin deliberately means
        // re-verifying every artifact's digest at the new revision first (the digests, not the
        // sizes, are what the change must hold fixed) and changing this test with it.
        assert_eq!(
            SOURCE_BASE_URL,
            "https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/676e7dfc730a954fba4463b3c03611ab513fa273"
        );
    }

    #[test]
    fn an_http_error_names_the_model_server_not_the_hive() {
        // The wording is load-bearing (#322): `hive answered <status>` is the runbook's row for a
        // hive refusal, routed to hive reachability, and a download's HTTP error comes from the
        // model server. The host named in that error is read off SOURCE_BASE_URL, so this pins
        // both that it is Hugging Face's and that it cannot drift from the URL the requests go
        // to.
        assert_eq!(source_host(), "huggingface.co");
        let err = format!(
            "{}: {} answered 503 Service Unavailable",
            ARTIFACTS[0].filename,
            source_host()
        );
        assert_eq!(
            err,
            "encoder-model.int8.onnx: huggingface.co answered 503 Service Unavailable"
        );
    }

    #[test]
    fn a_right_sized_file_with_the_wrong_digest_is_rejected_and_deleted() {
        let dir = std::env::temp_dir().join(format!("qc-parakeet-sha-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        // SHA-256 of the three bytes "abc".
        let pinned = [Artifact {
            filename: "vocab.txt",
            exact_bytes: 3,
            sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        }];
        fs::write(dir.join("vocab.txt"), b"abc").unwrap();
        assert!(verify_artifacts(&dir, &pinned).is_ok());
        assert!(dir.join("vocab.txt").exists());
        // Same length, different bytes: the size check alone would pass it.
        fs::write(dir.join("vocab.txt"), b"abd").unwrap();
        let err = verify_artifacts(&dir, &pinned).unwrap_err();
        assert!(err.contains("SHA-256"), "{err}");
        assert!(!dir.join("vocab.txt").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_real_catalog_rejects_zero_filled_files_of_the_pinned_sizes() {
        let dir = std::env::temp_dir().join(format!("qc-parakeet-zero-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        // The small artifacts only: enough to show verify() runs the digests after the sizes.
        let small: Vec<&Artifact> = ARTIFACTS
            .iter()
            .filter(|a| a.exact_bytes < 1_000_000)
            .collect();
        for a in &small {
            fs::write(dir.join(a.filename), vec![0u8; a.exact_bytes as usize]).unwrap();
        }
        for a in small {
            let one = [Artifact {
                filename: a.filename,
                exact_bytes: a.exact_bytes,
                sha256: a.sha256,
            }];
            assert!(verify_artifacts(&dir, &one).is_err(), "{}", a.filename);
            assert!(!dir.join(a.filename).exists(), "{}", a.filename);
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn progress_never_reaches_100_before_the_end() {
        let half = Progress::new(TOTAL_BYTES / 2, TOTAL_BYTES);
        assert_eq!(half.percent, 50);
        assert_eq!(half.downloaded_bytes, TOTAL_BYTES / 2);
        let done = Progress::new(TOTAL_BYTES, TOTAL_BYTES);
        assert_eq!(done.percent, 99);
    }

    #[test]
    fn bytes_on_disk_counts_each_partial_up_to_its_pinned_size() {
        let dir = std::env::temp_dir().join(format!("qc-parakeet-ondisk-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        // Not even the directory: every artifact counts as nothing.
        assert_eq!(bytes_on_disk(&dir, ARTIFACTS), 0);
        fs::create_dir_all(&dir).unwrap();
        // A short file counts as itself, a file longer than its pin as the pin, a missing
        // artifact as nothing.
        fs::write(dir.join("vocab.txt"), vec![0u8; 1_000]).unwrap();
        fs::write(dir.join("nemo128.onnx"), vec![0u8; 200_000]).unwrap();
        assert_eq!(bytes_on_disk(&dir, ARTIFACTS), 1_000 + 139_764);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_disk_space_check_refuses_only_what_cannot_fit() {
        // Just enough, and more than enough, are not refusals.
        assert_eq!(disk_space_error(Some(TOTAL_BYTES), TOTAL_BYTES), None);
        assert_eq!(disk_space_error(Some(TOTAL_BYTES * 2), TOTAL_BYTES), None);
        // An unknown free space is not a refusal either: the download runs as it always did.
        assert_eq!(disk_space_error(None, TOTAL_BYTES), None);
        // A refusal names both numbers, in MB.
        let err = disk_space_error(Some(500_000_000), TOTAL_BYTES).unwrap();
        assert!(err.contains("500 MB"), "{err}");
        assert!(err.contains("670 MB"), "{err}");
    }

    #[test]
    fn available_bytes_answers_for_a_directory_that_exists() {
        // The temp directory exists and sits on a real volume, so the platform answer is a
        // number; the check only needs it to be some non-negative byte count (a full disk is a
        // valid answer the caller compares against what is missing).
        let free = available_bytes(&std::env::temp_dir());
        assert!(free.is_some(), "the temp directory's free space is unknown");
    }

    #[test]
    fn an_unloaded_engine_refuses_to_transcribe() {
        let engine = Engine::new();
        assert!(!engine.loaded());
        assert_eq!(
            engine.transcribe(&[0.0]).unwrap_err(),
            "no Parakeet model loaded"
        );
    }

    // The download's HTTP state machine, driven against a loopback server the way update.rs's
    // and hive.rs's tests drive their clients (#555): the four branches a regression turns into
    // a never-completing 671 MB download — resume on 206, restart on 200, the error status that
    // must name the model server, and the two size guards.

    /// One `ARTIFACTS`-shaped catalog whose pinned bytes are the eight below, so the state
    /// machine runs without moving any real bytes.
    const FIXTURE: &[Artifact] = &[Artifact {
        filename: "fixture.bin",
        exact_bytes: 8,
        sha256: "924592b9b103f14f833faafb67f480691f01988aa457c0061769f58cd47311bc",
    }];

    /// Serves one canned `(status, body)` reply on a loopback port, then returns the raw request
    /// head it saw (lowercased, so header names compare however the client cases them) —
    /// update.rs's `serve`, reused so the resume tests can read the `range:` line out of it.
    fn serve(status: u16, body: &'static str) -> (String, JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let handle = std::thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            let mut raw = Vec::new();
            let mut buf = [0u8; 1024];
            let head_end = loop {
                let n = conn.read(&mut buf).unwrap();
                raw.extend_from_slice(&buf[..n]);
                if let Some(i) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                    break i + 4;
                }
                assert!(n > 0, "client closed before finishing its request head");
            };
            let seen = String::from_utf8_lossy(&raw[..head_end]).to_lowercase();
            let reply = format!(
                "HTTP/1.1 {status} X\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            conn.write_all(reply.as_bytes()).unwrap();
            seen
        });
        (base, handle)
    }

    #[test]
    fn a_partial_file_is_resumed_by_a_range_request() {
        let dir = std::env::temp_dir().join(format!("qc-parakeet-resume-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        // A download that stopped three bytes in left the partial on disk.
        fs::write(dir.join("fixture.bin"), b"012").unwrap();
        let (base, server) = serve(206, "34567");
        let fetched = download_catalog(&dir, &base, FIXTURE, |_| {}).unwrap();
        // Only the missing bytes crossed the wire, and they were appended, not rewritten.
        assert_eq!(fetched, 5, "only the missing bytes were fetched");
        assert_eq!(fs::read(dir.join("fixture.bin")).unwrap(), b"01234567");
        let seen = server.join().unwrap();
        assert!(seen.starts_with("get /fixture.bin "), "{seen}");
        // The resume asked for the bytes after the partial file's end.
        assert!(seen.contains("range: bytes=3-"), "{seen}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_server_that_ignores_range_restarts_the_file_from_zero() {
        let dir = std::env::temp_dir().join(format!("qc-parakeet-restart-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        // Same partial file, but the server answers a plain 200: whatever is on disk is not
        // usable, and the full response must replace it, not be appended onto it.
        fs::write(dir.join("fixture.bin"), b"012").unwrap();
        let (base, server) = serve(200, "01234567");
        let fetched = download_catalog(&dir, &base, FIXTURE, |_| {}).unwrap();
        assert_eq!(fetched, 8, "a full answer is re-fetched, not appended");
        assert_eq!(fs::read(dir.join("fixture.bin")).unwrap(), b"01234567");
        let seen = server.join().unwrap();
        // The resume was still attempted — the server ignored it, not the client.
        assert!(seen.contains("range: bytes=3-"), "{seen}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_error_status_fails_naming_the_model_server() {
        let dir = std::env::temp_dir().join(format!("qc-parakeet-status-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let (base, server) = serve(503, "");
        let err = download_catalog(&dir, &base, FIXTURE, |_| {}).unwrap_err();
        // The request went to the loopback server, but the wording names the pinned model
        // server — `source_host()` reads `SOURCE_BASE_URL`, and the runbook's row 3 routes on
        // exactly this shape (#322): a model-server status must not read as a hive refusal.
        assert_eq!(
            err,
            "fixture.bin: huggingface.co answered 503 Service Unavailable"
        );
        server.join().unwrap();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_short_body_stops_and_leaves_the_partial_for_a_retry() {
        let dir = std::env::temp_dir().join(format!("qc-parakeet-short-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let (base, server) = serve(200, "012345");
        let err = download_catalog(&dir, &base, FIXTURE, |_| {}).unwrap_err();
        assert_eq!(err, "fixture.bin stopped at 6 of 8 bytes");
        // The runbook's row 2 promise: the bytes that did arrive stay on disk, so a retry
        // resumes them instead of starting the 671 MB download over.
        assert_eq!(fs::read(dir.join("fixture.bin")).unwrap(), b"012345");
        server.join().unwrap();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_body_longer_than_the_pin_is_refused() {
        let dir = std::env::temp_dir().join(format!("qc-parakeet-toobig-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let (base, server) = serve(200, "012345678");
        let err = download_catalog(&dir, &base, FIXTURE, |_| {}).unwrap_err();
        // The guard that makes resume safe: a file past its pinned size cannot be resumed, so
        // the extra bytes are refused before they are written.
        assert_eq!(err, "fixture.bin is larger than the pinned 8 bytes");
        server.join().unwrap();
        let _ = fs::remove_dir_all(&dir);
    }
}
