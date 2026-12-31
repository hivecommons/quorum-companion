//! A small, bounded, local record of runtime faults.
//!
//! Every fault the companion reports to the window (a capture helper that stopped, audio the hive
//! refused or the app could not send, a replies poll or a spoken reply that failed) is also
//! appended here as one JSON object per line, so it can be read after the window has closed or the
//! app has restarted. So is each absent hive capability the companion can detect
//! (Kind::Capability, #168): those degrade silently in the window by design, so this log is
//! their only trace. So is each use of the microphone by a process that matches no supported
//! meeting app (Kind::Unrecognized, #257): the local, no-telemetry signal that a vendor
//! renamed a binary or bundle id and the companion went blind on that app. The file is a
//! ring: once it grows past `MAX_BYTES` it is compacted to the newest `KEEP_LINES` lines, so
//! it never grows without bound. It is local only; nothing is sent off the computer.
//!
//! Privacy (CONTRIBUTING.md, consent): a record must never hold meeting ids, participant names,
//! transcript or reply text, audio, URLs or tokens. Callers pass bounded fields only, hive status
//! replies and network errors are not copied, and [`sanitize`] caps the text and replaces any URL
//! with `[url]`.

use std::cell::Cell;
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;
use std::thread::JoinHandle;

use serde::{Deserialize, Serialize};

/// The log file's name inside the app data directory.
pub const FILE_NAME: &str = "diagnostics.log";
/// The file is compacted once it grows past this, keeping it small.
pub const MAX_BYTES: u64 = 256 * 1024;
/// How many of the newest lines a compaction keeps.
pub const KEEP_LINES: usize = 500;
/// How many characters of an error survive [`sanitize`].
pub const MAX_ERROR_CHARS: usize = 200;
/// How many records the `recent_diagnostics` command returns.
pub const RECENT_LIMIT: usize = 50;

/// Serializes appends and compactions: faults are recorded from several threads at once.
static WRITE_LOCK: Mutex<()> = Mutex::new(());

/// Which part of the companion the fault came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Component {
    Capture,
    Send,
    Speech,
    Poll,
    Detect,
    /// The app's own configuration: a settings file that could not be read or parsed (#360).
    Config,
}

impl Component {
    pub const fn as_str(self) -> &'static str {
        match self {
            Component::Capture => "capture",
            Component::Send => "send",
            Component::Speech => "speech",
            Component::Poll => "poll",
            Component::Detect => "detect",
            Component::Config => "config",
        }
    }
}

/// What kind of event it was, coarse enough to be safe to record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Network,
    Gap,
    Status,
    Config,
    Capture,
    Speech,
    Internal,
    /// The hive (or its quorum) lacks an optional feature the companion uses: not a fault on
    /// either side and nothing the window needs to say, but the trace that tells "too old" from
    /// "turned off over there" (#168). Recorded once per session and feature.
    Capability,
    /// A process used the microphone without matching any supported meeting app (#257): not a
    /// fault in the companion and nothing the window needs to say, but the project's only
    /// signal that a vendor renamed a binary or bundle id and a capture table entry went
    /// stale. Recorded once per episode of microphone use.
    Unrecognized,
}

impl Kind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Kind::Network => "network",
            Kind::Gap => "gap",
            Kind::Status => "status",
            Kind::Config => "config",
            Kind::Capture => "capture",
            Kind::Speech => "speech",
            Kind::Internal => "internal",
            Kind::Capability => "capability",
            Kind::Unrecognized => "unrecognized",
        }
    }
}

/// One fault, as written to the log and read back from it.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Record {
    /// UTC, `YYYY-MM-DDTHH:MM:SSZ`.
    pub at: String,
    pub component: String,
    pub kind: String,
    pub operation: String,
    /// The sanitized message; see [`sanitize`].
    pub error: String,
    /// The companion's version when the fault was recorded.
    pub version: String,
    /// The send attempt that failed (0 when the fault is not a retry).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub attempt: u32,
    /// The hive's HTTP status, when the fault was an answer rather than a transport error.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    /// Which capture of this launch the fault happened in (1 for the first call after the app
    /// starts). Left out for a fault outside a call. An in-memory ordinal, never persisted
    /// across launches and never a meeting id, so it cannot identify a call or a person (#518).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capture: Option<u32>,
}

/// Ordinal of the capture in progress, or 0 when none is live.
static CURRENT_CAPTURE: AtomicU32 = AtomicU32::new(0);
/// Captures started since launch.
static CAPTURES_STARTED: AtomicU32 = AtomicU32::new(0);

/// Marks a capture as live and returns its ordinal (1 on the first of this launch).
pub fn begin_capture() -> u32 {
    let n = CAPTURES_STARTED
        .fetch_add(1, Ordering::SeqCst)
        .saturating_add(1);
    CURRENT_CAPTURE.store(n, Ordering::SeqCst);
    n
}

/// Marks capture `n` as over: later faults carry no ordinal. A no-op when a newer capture has
/// already begun, since stop_session frees the session slot before its slow teardown (killing
/// the helper, the hive's end request) and a new call can start meanwhile; clearing then would
/// strip the new call's ordinal from its faults.
pub fn end_capture(n: u32) {
    let _ = CURRENT_CAPTURE.compare_exchange(n, 0, Ordering::SeqCst, Ordering::SeqCst);
}

/// The ordinal of the live capture, if any.
pub fn current_capture() -> Option<u32> {
    match CURRENT_CAPTURE.load(Ordering::SeqCst) {
        0 => None,
        n => Some(n),
    }
}

thread_local! {
    /// The capture this thread's faults belong to, while a [`CapturePin`] or [`spawn`] set it.
    static PINNED_CAPTURE: Cell<Option<u32>> = const { Cell::new(None) };
}

/// Pins the faults this thread records to one capture until the guard drops, then restores the
/// thread's previous pin. Returned by [`pin_capture`].
#[must_use = "the pin lasts only while the guard is held"]
pub struct CapturePin(Option<u32>);

impl Drop for CapturePin {
    fn drop(&mut self) {
        PINNED_CAPTURE.with(|pinned| pinned.set(self.0));
    }
}

/// Pins every fault this thread records, and every thread it starts through [`spawn`], to
/// capture `n`, however late the line is written. The session start holds one while it starts
/// the call's worker threads (the helper-log reader, the frame reader, the sender, the turn
/// reporter, the speaker and the replies poll): `stop_session` clears the live ordinal without
/// joining them, and a new call can begin while they wind down, so a sender draining its backlog
/// through an outage would otherwise write its counted loss summaries with no ordinal, or stamped
/// onto the next, healthy call (#612, the class #588 fixed for the end-meeting retry).
pub fn pin_capture(n: u32) -> CapturePin {
    CapturePin(PINNED_CAPTURE.with(|pinned| pinned.replace(Some(n))))
}

/// `std::thread::spawn`, with the new thread pinned to the capture the calling thread is pinned
/// to (if any), so the faults it records belong to that capture for its whole life.
pub fn spawn<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> JoinHandle<T> {
    let capture = PINNED_CAPTURE.with(Cell::get);
    std::thread::spawn(move || {
        PINNED_CAPTURE.with(|pinned| pinned.set(capture));
        f()
    })
}

/// The ordinal a fault written now, on this thread, belongs to: the thread's pinned capture
/// ([`pin_capture`], [`spawn`]) when it has one, otherwise the live capture, if any.
pub fn fault_capture() -> Option<u32> {
    PINNED_CAPTURE.with(Cell::get).or_else(current_capture)
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

impl Record {
    /// A fault at the current time with no retry attempt and no HTTP status.
    pub fn new(
        component: Component,
        kind: Kind,
        operation: &str,
        error: &str,
        version: &str,
    ) -> Record {
        Record {
            at: now(),
            component: component.as_str().to_string(),
            kind: kind.as_str().to_string(),
            operation: operation.to_string(),
            error: sanitize(error),
            version: version.to_string(),
            attempt: 0,
            status: None,
            capture: fault_capture(),
        }
    }
}

pub fn path(dir: &Path) -> PathBuf {
    dir.join(FILE_NAME)
}

/// Appends one fault, compacting the file when it has grown past `MAX_BYTES`. Best effort: a
/// diagnostics failure is never worth failing a capture over.
pub fn record(dir: &Path, entry: &Record) -> Result<(), String> {
    let line = serde_json::to_string(entry).map_err(|e| e.to_string())?;
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let file = path(dir);
    let mut f = fs::OpenOptions::new()
        .create(true)
        .read(true)
        .append(true)
        .open(&file)
        .map_err(|e| e.to_string())?;
    // A crash during an earlier append can leave the file ending mid-line. Start this record on
    // a line of its own, or it joins the torn line and is skipped with it when read (#440).
    let mut out = String::with_capacity(line.len() + 2);
    if ends_mid_line(&mut f).map_err(|e| e.to_string())? {
        out.push('\n');
    }
    out.push_str(&line);
    out.push('\n');
    f.write_all(out.as_bytes()).map_err(|e| e.to_string())?;
    drop(f);
    if fs::metadata(&file).map(|m| m.len()).unwrap_or(0) > MAX_BYTES {
        compact(&file).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Whether the file is non-empty and its last byte is not a newline, as a torn append leaves it.
fn ends_mid_line(f: &mut fs::File) -> std::io::Result<bool> {
    if f.metadata()?.len() == 0 {
        return Ok(false);
    }
    f.seek(SeekFrom::End(-1))?;
    let mut last = [0u8; 1];
    f.read_exact(&mut last)?;
    Ok(last[0] != b'\n')
}

/// The newest `limit` faults, oldest first. A torn or corrupt line (for example from a crash
/// during an append, even one cut inside a multibyte character) is skipped, and a missing file
/// reads as no faults.
pub fn recent(dir: &Path, limit: usize) -> Vec<Record> {
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(bytes) = fs::read(path(dir)) else {
        return Vec::new();
    };
    let body = String::from_utf8_lossy(&bytes);
    let mut records: Vec<Record> = body
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    if records.len() > limit {
        records.drain(..records.len() - limit);
    }
    records
}

/// Keeps the newest `KEEP_LINES` lines, and drops the oldest of those until the file fits
/// `MAX_BYTES`. Written to a temporary file and renamed so a crash cannot leave a half file.
/// Invalid UTF-8 from a torn append is decoded lossily, so it cannot stop compaction.
fn compact(file: &Path) -> std::io::Result<()> {
    let bytes = fs::read(file)?;
    let body = String::from_utf8_lossy(&bytes);
    let mut lines: Vec<&str> = body.lines().filter(|l| !l.trim().is_empty()).collect();
    if lines.len() > KEEP_LINES {
        lines.drain(..lines.len() - KEEP_LINES);
    }
    let mut start = 0;
    let mut total: usize = lines.iter().map(|l| l.len() + 1).sum();
    while total > MAX_BYTES as usize && start + 1 < lines.len() {
        total -= lines[start].len() + 1;
        start += 1;
    }
    let kept = lines[start..].join("\n");
    let tmp = file.with_extension("log.tmp");
    fs::write(&tmp, format!("{kept}\n"))?;
    fs::rename(&tmp, file)
}

/// Caps the text at `MAX_ERROR_CHARS` and replaces each URL with `[url]`, so a record cannot
/// carry a hive URL or a token embedded in one.
pub fn sanitize(text: &str) -> String {
    truncate(&redact_urls(text), MAX_ERROR_CHARS)
}

fn redact_urls(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = find_url(rest) {
        out.push_str(&rest[..pos]);
        out.push_str("[url]");
        rest = &rest[pos..];
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

fn find_url(text: &str) -> Option<usize> {
    match (text.find("http://"), text.find("https://")) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

fn truncate(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars).collect();
    out.push_str("...");
    out
}

/// The current UTC time in the record's `YYYY-MM-DDTHH:MM:SSZ` form.
pub fn now() -> String {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0);
    timestamp(ms)
}

/// Milliseconds since the Unix epoch as a UTC timestamp (no date dependency, one small function).
fn timestamp(ms: u64) -> String {
    let secs = ms / 1000;
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (h, mi, s) = (rem / 3_600, (rem % 3_600) / 60, rem % 60);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = (if z >= 0 { z } else { z - 146_096 }) / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z")
}

#[cfg(test)]
mod tests {
    use super::*;

    // The only test that touches the capture ordinal, so the shared statics see no other writer.
    #[test]
    fn a_late_stop_leaves_the_next_capture_attributed() {
        let first = begin_capture();
        assert_eq!(current_capture(), Some(first));
        // The next call begins while the first one's stop is still tearing down.
        let second = begin_capture();
        assert_eq!(second, first + 1);
        end_capture(first);
        assert_eq!(current_capture(), Some(second));
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        // A worker started under the first call's pin keeps its ordinal after the newer call
        // took the live one, and after that one ended too (#612); an unpinned thread reads the
        // live one, and the pin ends with its guard.
        let worker = {
            let _pin = pin_capture(first);
            assert_eq!(fault_capture(), Some(first));
            spawn(move || {
                let early = fault_capture();
                let _ = rx.recv();
                let late = Record::new(Component::Send, Kind::Network, "send audio", "x", "0");
                (early, late.capture)
            })
        };
        assert_eq!(fault_capture(), Some(second));
        end_capture(second);
        assert_eq!(current_capture(), None);
        assert_eq!(fault_capture(), None);
        tx.send(()).unwrap();
        assert_eq!(worker.join().unwrap(), (Some(first), Some(first)));
        assert_eq!(spawn(fault_capture).join().unwrap(), None);
    }

    fn temp(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("qc-diagnostics-{name}-{}", std::process::id()))
    }

    fn sample(attempt: u32) -> Record {
        Record {
            at: "2026-12-06T12:00:00Z".into(),
            component: Component::Send.as_str().into(),
            kind: Kind::Network.as_str().into(),
            operation: "audio send".into(),
            error: "cannot reach the hive".into(),
            version: "0.2.0".into(),
            attempt,
            status: None,
            capture: None,
        }
    }

    #[test]
    fn a_fault_is_readable_after_the_window_is_gone() {
        let dir = temp("survive");
        let _ = fs::remove_dir_all(&dir);
        record(&dir, &sample(0)).unwrap();
        // A fresh read of the file alone, as after the window closed or the app restarted.
        let back = recent(&dir, 10);
        assert_eq!(back, vec![sample(0)]);
        assert_eq!(back[0].at, "2026-12-06T12:00:00Z");
        assert_eq!(back[0].component, "send");
        assert_eq!(back[0].kind, "network");
        assert_eq!(back[0].version, "0.2.0");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_capability_line_round_trips_with_its_kind() {
        // Support greps the log for the kind (#168's runbook), so the wire format is part of
        // the contract: one line, kind "capability", naming the feature in the operation.
        let dir = temp("capability");
        let _ = fs::remove_dir_all(&dir);
        let note = Record::new(
            Component::Send,
            Kind::Capability,
            "report turn",
            "the hive predates the turn signal; it is not sent again this meeting",
            "0.3.0",
        );
        record(&dir, &note).unwrap();
        let back = recent(&dir, 10);
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].kind, "capability");
        assert_eq!(back[0].component, "send");
        assert_eq!(back[0].operation, "report turn");
        assert_eq!(
            back[0].error,
            "the hive predates the turn signal; it is not sent again this meeting"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unrecognized_line_round_trips_with_its_kind() {
        // Support greps the log for the kind (#257), so the wire format is part of the
        // contract: one line, kind "unrecognized", component "detect", naming the app.
        let dir = temp("unrecognized");
        let _ = fs::remove_dir_all(&dir);
        let note = Record::new(
            Component::Detect,
            Kind::Unrecognized,
            "app detection",
            "an app used the microphone but matched no supported meeting app: us.zoom.newxos",
            "0.3.0",
        );
        record(&dir, &note).unwrap();
        let back = recent(&dir, 10);
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].kind, "unrecognized");
        assert_eq!(back[0].component, "detect");
        assert_eq!(back[0].operation, "app detection");
        assert_eq!(
            back[0].error,
            "an app used the microphone but matched no supported meeting app: us.zoom.newxos"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_log_is_a_bounded_ring() {
        let dir = temp("bounded");
        let _ = fs::remove_dir_all(&dir);
        for attempt in 0..3_000u32 {
            record(&dir, &sample(attempt)).unwrap();
        }
        let size = fs::metadata(path(&dir)).unwrap().len();
        assert!(size <= MAX_BYTES, "the log grew to {size} bytes");
        let all = recent(&dir, usize::MAX);
        // Compaction dropped the oldest entries, and the newest fault survives.
        assert!(all.len() < 3_000, "no compaction happened");
        assert!(all.first().unwrap().attempt > 0, "old entries were kept");
        assert_eq!(all.last().unwrap().attempt, 2_999);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_torn_line_is_skipped_when_reading() {
        let dir = temp("torn");
        let _ = fs::remove_dir_all(&dir);
        record(&dir, &sample(1)).unwrap();
        // Simulate a crash mid-append: a valid line followed by a line cut off before the end.
        let mut body = fs::read_to_string(path(&dir)).unwrap();
        body.push_str("{\"at\":\"2026-12-06T12:00:01Z\"\n");
        fs::write(path(&dir), body).unwrap();
        assert_eq!(recent(&dir, 10), vec![sample(1)]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_first_fault_after_a_torn_append_is_readable() {
        let dir = temp("torn-then-record");
        let _ = fs::remove_dir_all(&dir);
        record(&dir, &sample(1)).unwrap();
        // Simulate a crash mid-append: a partial line with no newline at the end of the file.
        let mut body = fs::read(path(&dir)).unwrap();
        body.extend_from_slice(b"{\"at\":\"2026-12-06T12:00:01Z\",\"comp");
        fs::write(path(&dir), body).unwrap();
        record(&dir, &sample(2)).unwrap();
        assert_eq!(recent(&dir, 10), vec![sample(1), sample(2)]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_line_torn_inside_a_multibyte_character_keeps_the_ring_readable_and_bounded() {
        let dir = temp("torn-utf8");
        let _ = fs::remove_dir_all(&dir);
        record(&dir, &sample(1)).unwrap();
        // Simulate a crash mid-append inside "é": only its first byte (0xC3) reached the file.
        let mut body = fs::read(path(&dir)).unwrap();
        body.extend_from_slice(b"{\"at\":\"2026-12-06T12:00:01Z\",\"error\":\"caf\xC3");
        fs::write(path(&dir), body).unwrap();
        assert_eq!(recent(&dir, 10), vec![sample(1)]);
        // Later appends still compact the file back under the bound.
        for attempt in 2..3_000u32 {
            record(&dir, &sample(attempt)).unwrap();
        }
        let size = fs::metadata(path(&dir)).unwrap().len();
        assert!(size <= MAX_BYTES, "the log grew to {size} bytes");
        let all = recent(&dir, usize::MAX);
        assert!(all.len() < 3_000, "no compaction happened");
        assert_eq!(all.last().unwrap().attempt, 2_999);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn urls_are_redacted_and_long_text_is_capped() {
        assert_eq!(
            sanitize("cannot reach https://hive.example/x?token=abc after 750 ms"),
            "cannot reach [url] after 750 ms"
        );
        assert!(!sanitize("http://h.example/b").contains("h.example"));
        let long = sanitize(&"x".repeat(MAX_ERROR_CHARS + 100));
        assert_eq!(long.chars().count(), MAX_ERROR_CHARS + 3);
    }

    #[test]
    fn timestamps_are_utc() {
        assert_eq!(timestamp(0), "1970-01-01T00:00:00Z");
        assert_eq!(timestamp(1_767_225_600_000), "2026-01-01T00:00:00Z");
        assert_eq!(
            timestamp(1_767_225_600_000 + 86_400_000),
            "2026-01-02T00:00:00Z"
        );
    }
}
