//! The startup update check (#165, decided there as its option A). At most once per launch the
//! app asks GitHub's releases API for the latest release, compares its tag with the running
//! version and hands a newer one to the window, which shows a notice with a link to the
//! release. It never downloads or installs anything, sends no companion token and no hive URL,
//! uses the same no-redirect HTTPS client shape as the hive requests (#32), and stays silent
//! when it is offline or the request fails. `releases/latest` skips pre-releases, so the
//! rollback runbook's containment step (demote the bad release, mark the last good one Latest)
//! also stops the notice from offering a bad version.

use std::time::Duration;

use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};

/// The GitHub API endpoint for the latest release. Unauthenticated clients get 60 requests an
/// hour per IP address, far more than one check per launch needs.
pub const LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/hivecommons/quorum-companion/releases/latest";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

/// A release newer than the running version: its version number and the release page to link.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Update {
    pub version: String,
    pub url: String,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    html_url: String,
}

/// A release tag (`vX.Y.Z`, with or without the `v`) as a comparable triple. Pre-release and
/// otherwise unparseable tags count as no version, so they are never offered.
fn version_of(tag: &str) -> Option<(u64, u64, u64)> {
    let core = tag.trim();
    let core = core.strip_prefix('v').unwrap_or(core);
    let mut parts = core.split('.');
    let mut numbers = [0u64; 3];
    for slot in &mut numbers {
        *slot = parts.next()?.parse().ok()?;
    }
    if parts.next().is_some() {
        return None;
    }
    Some((numbers[0], numbers[1], numbers[2]))
}

/// Whether `tag` names a version newer than the running `current`.
fn is_newer(tag: &str, current: &str) -> bool {
    match (version_of(tag), version_of(current)) {
        (Some(latest), Some(running)) => latest > running,
        _ => false,
    }
}

/// Asks the releases API at `api` for the latest release and returns it when its tag is newer
/// than `current`. Every failure is silent (`None`): offline, a timeout, a non-2xx answer, a
/// redirect (the client never follows one), or a body without a newer tag.
pub fn check(api: &str, current: &str) -> Option<Update> {
    let http = Client::builder()
        .timeout(REQUEST_TIMEOUT)
        // Like the hive client: https only, and a redirect is never followed. Plain HTTP is for
        // an API on this machine (the tests).
        .https_only(!api.starts_with("http://"))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .ok()?;
    let reply = http
        .get(api)
        .header("Accept", "application/vnd.github+json")
        .header("User-Agent", format!("quorum-companion/{current}"))
        .send()
        .ok()?;
    if !reply.status().is_success() {
        return None;
    }
    let release: Release = reply.json().ok()?;
    let tag = release.tag_name.trim();
    if !is_newer(tag, current) {
        return None;
    }
    Some(Update {
        version: tag.strip_prefix('v').unwrap_or(tag).to_string(),
        url: release.html_url,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread::JoinHandle;

    #[test]
    fn tags_compare_as_versions() {
        assert!(is_newer("v0.3.0", "0.2.0"));
        assert!(is_newer("v0.2.10", "v0.2.9"));
        assert!(is_newer("0.10.0", "v0.9.0"));
        assert!(!is_newer("v0.2.0", "0.2.0"));
        assert!(!is_newer("v0.1.9", "0.2.0"));
        assert!(!is_newer("v0.3", "0.2.0"));
        assert!(!is_newer("v0.3.0.1", "0.2.0"));
        // A pre-release tag is never offered (and releases/latest never serves one).
        assert!(!is_newer("v0.3.0-rc.1", "0.2.0"));
        assert!(!is_newer("not a version", "0.2.0"));
        assert!(!is_newer("v0.3.0", "not a version"));
    }

    /// Serves one canned `(status, body)` on a loopback port, then returns the raw request it
    /// saw (lowercased, so header names compare however the client cases them).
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
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            conn.write_all(reply.as_bytes()).unwrap();
            seen
        });
        (base, handle)
    }

    #[test]
    fn a_newer_release_is_returned_with_its_page_link() {
        let (base, server) = serve(
            200,
            r#"{"tag_name":"v0.3.0","html_url":"https://github.com/hivecommons/quorum-companion/releases/tag/v0.3.0"}"#,
        );
        let update = check(&base, "0.2.0").unwrap();
        assert_eq!(update.version, "0.3.0");
        assert_eq!(
            update.url,
            "https://github.com/hivecommons/quorum-companion/releases/tag/v0.3.0"
        );
        let seen = server.join().unwrap();
        assert!(seen.starts_with("get / "), "{}", seen);
        assert!(
            seen.contains("user-agent: quorum-companion/0.2.0"),
            "{}",
            seen
        );
        // No companion token and no hive URL: the request carries only what GitHub needs.
        assert!(!seen.contains("x-hive-companion-token"), "{}", seen);
    }

    #[test]
    fn the_same_or_an_older_release_is_no_update() {
        let (base, server) = serve(
            200,
            r#"{"tag_name":"v0.2.0","html_url":"https://x.example"}"#,
        );
        assert_eq!(check(&base, "0.2.0"), None);
        server.join().unwrap();
        let (base, server) = serve(
            200,
            r#"{"tag_name":"v0.1.9","html_url":"https://x.example"}"#,
        );
        assert_eq!(check(&base, "0.2.0"), None);
        server.join().unwrap();
    }

    #[test]
    fn failures_are_silent() {
        // A refused answer.
        let (base, server) = serve(403, r#"{"message":"rate limited"}"#);
        assert_eq!(check(&base, "0.2.0"), None);
        server.join().unwrap();
        // A body that is not a release.
        let (base, server) = serve(200, "not json");
        assert_eq!(check(&base, "0.2.0"), None);
        server.join().unwrap();
        // Offline: nothing listens on the port.
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        assert_eq!(check(&format!("http://127.0.0.1:{port}"), "0.2.0"), None);
    }

    #[test]
    fn a_redirect_is_not_followed() {
        let elsewhere = TcpListener::bind("127.0.0.1:0").unwrap();
        elsewhere.set_nonblocking(true).unwrap();
        let target = format!(
            "http://127.0.0.1:{}/steal",
            elsewhere.local_addr().unwrap().port()
        );
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let server = std::thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            let mut raw = Vec::new();
            let mut buf = [0u8; 1024];
            while !raw.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = conn.read(&mut buf).unwrap();
                assert!(n > 0, "client closed before finishing its request head");
                raw.extend_from_slice(&buf[..n]);
            }
            let reply = format!(
                "HTTP/1.1 302 Found\r\nLocation: {target}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            conn.write_all(reply.as_bytes()).unwrap();
        });
        assert_eq!(check(&base, "0.2.0"), None);
        server.join().unwrap();
        assert_eq!(
            elsewhere.accept().map(|_| ()).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock,
            "the redirect target was contacted"
        );
    }
}
