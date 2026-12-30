//! The hive's companion API (hive docs/meetings.md, "Desktop companion").
//!
//! Every request carries the per-user companion token in `X-Hive-Companion-Token`; the hive
//! admits it on `/api/companion/*` only. TLS is required except for a hive on this machine, and
//! the hive's certificate is validated against the public root set bundled in the app (#282): a
//! hive behind a private CA is refused by name ([`HiveError::Trust`]), not as an unreachable host.

use std::time::Duration;

use quorum_capture_common::TARGET_RATE;
use reqwest::blocking::{Client, RequestBuilder, Response};
use reqwest::{Method, StatusCode};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::audio::CHUNK_BYTES;

pub const TOKEN_HEADER: &str = "X-Hive-Companion-Token";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// The end request's own deadline (#376): Stop, app quit and the capture helper dying on its own
/// all wait on that one request, so it may not carry the client's full [`REQUEST_TIMEOUT`] — a
/// hive that cannot be reached the slow way (packets silently dropped, a wedged hive that accepts
/// the connection and never answers) would otherwise hold the window on the listening screen, or
/// the whole app exit, for up to 30 seconds with no message. A few seconds is enough for a
/// reachable hive to answer, which is the common case; a failure is recorded exactly as before,
/// and the background retry of a failed end (#368) uses the same deadline per attempt.
const END_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug)]
pub enum HiveError {
    /// The hive wants chunk `expected` next on this channel.
    Gap { expected: u64 },
    /// The hive answered with an error status.
    Status { status: u16, message: String },
    /// The request did not complete.
    Network(String),
    /// The hive was reached but its certificate did not validate against the bundled public
    /// roots (#282): a private-CA hive (or an expired or mis-issued certificate), named as
    /// itself so it is not mistaken for an unreachable one.
    Trust(String),
    /// The settings are not usable (bad URL, no token).
    Config(String),
}

impl std::fmt::Display for HiveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HiveError::Gap { expected } => {
                write!(f, "chunk out of order; the hive expects {expected}")
            }
            HiveError::Status { status, message } => write!(f, "hive answered {status}: {message}"),
            HiveError::Network(m) => write!(f, "cannot reach the hive: {m}"),
            HiveError::Trust(m) => write!(
                f,
                "cannot trust the hive's certificate: {m}; the companion validates the hive \
                 against public certificate authorities only (the root set bundled in the app), \
                 so a hive behind a private one cannot be connected to yet"
            ),
            HiveError::Config(m) => write!(f, "{m}"),
        }
    }
}

/// GET /api/companion/info.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Info {
    pub consent_version: String,
    pub consent_text: String,
    pub sample_rate: u32,
    pub max_chunk_bytes: usize,
}

impl Info {
    /// Whether the handshake describes audio this companion cannot send (#365). The companion's
    /// stream is fixed — 16 kHz mono s16le PCM (capture/common's `TARGET_RATE`) cut into
    /// one-second, 32,000-byte chunks ([`CHUNK_BYTES`]) — so a hive reporting a different
    /// `sample_rate` transcribes the stream at the wrong rate, and one whose `max_chunk_bytes`
    /// is below `CHUNK_BYTES` refuses every chunk (a refused chunk is lost; the sender moves
    /// on). `Some(message)` names both sides' numbers, worded for the window; `None` when the
    /// hive takes the stream as the companion sends it. Checked wherever the reply is already
    /// in hand: **Test connection** and the consent prompt's fetch.
    pub fn audio_format_mismatch(&self) -> Option<String> {
        let mut mismatches = Vec::new();
        if self.sample_rate != TARGET_RATE {
            mismatches.push(format!(
                "its sample rate is {} Hz, not the {} Hz this companion records",
                self.sample_rate, TARGET_RATE
            ));
        }
        if self.max_chunk_bytes < CHUNK_BYTES {
            mismatches.push(format!(
                "its chunk limit is {} bytes, below the {}-byte chunks this companion sends",
                self.max_chunk_bytes, CHUNK_BYTES
            ));
        }
        if mismatches.is_empty() {
            return None;
        }
        Some(format!(
            "this hive cannot take this companion's audio ({}); a call now would be lost or \
             garbled, and nothing on this computer changes that",
            mismatches.join("; ")
        ))
    }
}

/// POST /api/companion/meetings.
#[derive(Debug, Serialize)]
pub struct StartRequest<'a> {
    pub title: &'a str,
    pub app: &'a str,
    pub host_name: &'a str,
    pub consent_version: &'a str,
    pub consent_attested: bool,
    /// The person ticked "Let Betty speak in this call" and chose an output device; left out
    /// otherwise, so a hive that predates spoken replies sees the request it always did.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speech_allowed: Option<bool>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Meeting {
    pub id: String,
    #[serde(default)]
    pub state: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Line {
    pub seq: i64,
    pub text: String,
    #[serde(default)]
    pub at: String,
}

/// GET /api/companion/meetings/{id}/replies.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Replies {
    #[serde(default)]
    pub lines: Vec<Line>,
    pub next_seq: i64,
    pub state: String,
    /// Play Betty's listening chime now (true once per chime; an older hive leaves it out).
    #[serde(default)]
    pub tone: bool,
    /// A spoken reply to play into the call (once; absent when no clip waits or on an older hive).
    #[serde(default)]
    pub speech: Option<Speech>,
    /// Stop playing this clip now (once; barge-in, quorum docs/contract.md "Companion audio").
    /// Quorum sends the clip id as a bare number: `"cancel_speech":3`.
    #[serde(default)]
    pub cancel_speech: Option<u64>,
}

/// A spoken reply (quorum docs/contract.md, "Companion audio"): `audio` is a base64 WAV file
/// (RIFF, PCM, 24 kHz, mono, 16-bit) and `duration_ms` its length.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Speech {
    pub id: u64,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub audio: String,
    #[serde(default)]
    pub duration_ms: u64,
}

#[derive(Debug, Deserialize)]
struct ErrorBody {
    #[serde(default)]
    error: String,
    expected_seq: Option<u64>,
}

/// Checks a hive URL: https, or http only for a hive on this machine.
pub fn validate_base(raw: &str) -> Result<String, HiveError> {
    let url = Url::parse(raw.trim()).map_err(|e| HiveError::Config(format!("hive URL: {e}")))?;
    let host = url.host_str().unwrap_or_default().to_string();
    let local = matches!(host.as_str(), "localhost" | "127.0.0.1" | "[::1]" | "::1");
    match url.scheme() {
        "https" => {}
        "http" if local => {}
        _ => return Err(HiveError::Config("the hive URL must use https".into())),
    }
    if host.is_empty() {
        return Err(HiveError::Config("the hive URL has no host".into()));
    }
    Ok(url.as_str().trim_end_matches('/').to_string())
}

pub struct Hive {
    base: String,
    token: String,
    http: Client,
}

impl Hive {
    pub fn new(base: &str, token: &str) -> Result<Hive, HiveError> {
        if token.trim().is_empty() {
            return Err(HiveError::Config(
                "no companion token: create one in the hive dashboard".into(),
            ));
        }
        let base = validate_base(base)?;
        let http = Client::builder()
            .timeout(REQUEST_TIMEOUT)
            .https_only(!base.starts_with("http://"))
            // The companion API never redirects, and reqwest would copy the token header onto one.
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| HiveError::Config(e.to_string()))?;
        Ok(Hive {
            base,
            token: token.trim().to_string(),
            http,
        })
    }

    fn request(&self, method: Method, path: &str) -> RequestBuilder {
        self.http
            .request(method, format!("{}{}", self.base, path))
            .header(TOKEN_HEADER, &self.token)
    }

    fn send(builder: RequestBuilder) -> Result<Response, HiveError> {
        let resp = builder.send().map_err(transport_error)?;
        if resp.status().is_success() {
            return Ok(resp);
        }
        let status = resp.status();
        let body: ErrorBody = resp.json().unwrap_or(ErrorBody {
            error: String::new(),
            expected_seq: None,
        });
        if status == StatusCode::CONFLICT {
            if let Some(expected) = body.expected_seq {
                return Err(HiveError::Gap { expected });
            }
        }
        Err(HiveError::Status {
            status: status.as_u16(),
            message: body.error,
        })
    }

    fn json<T: for<'de> Deserialize<'de>>(resp: Response) -> Result<T, HiveError> {
        resp.json()
            .map_err(|e| HiveError::Network(format!("unreadable reply: {e}")))
    }

    pub fn info(&self) -> Result<Info, HiveError> {
        Self::json(Self::send(
            self.request(Method::GET, "/api/companion/info"),
        )?)
    }

    pub fn start(&self, req: &StartRequest) -> Result<Meeting, HiveError> {
        Self::json(Self::send(
            self.request(Method::POST, "/api/companion/meetings")
                .json(req),
        )?)
    }

    pub fn audio(&self, id: &str, channel: &str, seq: u64, pcm: Vec<u8>) -> Result<(), HiveError> {
        let path = format!("/api/companion/meetings/{id}/audio?channel={channel}&seq={seq}");
        Self::send(
            self.request(Method::POST, &path)
                .header("Content-Type", "application/octet-stream")
                .body(pcm),
        )?;
        Ok(())
    }

    /// One text segment for a meeting transcribed on the person's computer (spike B): the
    /// utterance's times on the channel's audio clock and its transcription, in place of the
    /// audio chunk the segment was cut from.
    #[allow(clippy::too_many_arguments)]
    pub fn segment(
        &self,
        id: &str,
        channel: &str,
        seq: u64,
        start_ms: u64,
        end_ms: u64,
        speech_end_ms: Option<u64>,
        text: &str,
    ) -> Result<(), HiveError> {
        let path = format!("/api/companion/meetings/{id}/segments?channel={channel}&seq={seq}");
        let mut body = serde_json::json!({
            "start_ms": start_ms,
            "end_ms": end_ms,
            "text": text,
        });
        if let Some(end) = speech_end_ms {
            body["speech_end_ms"] = serde_json::json!(end);
        }
        Self::send(
            self.request(Method::POST, &path)
                .header("Content-Type", "application/json")
                .json(&body),
        )?;
        Ok(())
    }

    pub fn replies(&self, id: &str, after: i64) -> Result<Replies, HiveError> {
        let path = format!(
            "/api/companion/meetings/{id}/replies?after={}",
            after.max(0)
        );
        Self::json(Self::send(self.request(Method::GET, &path))?)
    }

    /// Reports a spoken reply as played, or failed with a reason, so the hive settles its `say`
    /// (and falls back to chat for anything not played).
    pub fn speech(
        &self,
        id: &str,
        clip: u64,
        played: bool,
        reason: Option<&str>,
    ) -> Result<(), HiveError> {
        let mut query = url::form_urlencoded::Serializer::new(String::new());
        query.append_pair("id", &clip.to_string());
        query.append_pair("status", if played { "played" } else { "failed" });
        if let Some(r) = reason.filter(|r| !played && !r.is_empty()) {
            query.append_pair("reason", r);
        }
        let path = format!("/api/companion/meetings/{id}/speech?{}", query.finish());
        Self::send(self.request(Method::POST, &path))?;
        Ok(())
    }

    /// POST /api/companion/meetings/{id}/end. Only the stop path sends it (Stop, app quit, the
    /// capture helper dying on its own), and Stop and quit wait on it, so the request carries its
    /// own short deadline ([`END_TIMEOUT`]) instead of the client's full [`REQUEST_TIMEOUT`]
    /// (#376): a hive that does not answer bounds the wait to a few seconds rather than half a
    /// minute.
    pub fn end(&self, id: &str) -> Result<(), HiveError> {
        Self::send(
            self.request(Method::POST, &format!("/api/companion/meetings/{id}/end"))
                .timeout(END_TIMEOUT),
        )?;
        Ok(())
    }

    /// POST /api/companion/meetings/{id}/turn: a predicted end of turn, additive in
    /// `quorum.contract/v1.x`. The companion's smart-turn hook (turn.rs) sends it when a
    /// speaker's pause reached the early window and the model scored the turn complete, and
    /// only from a session that uploads audio: a local-transcription session sends text
    /// segments and no chunks, holds no sequence `seq` could name, and never sends this
    /// (#540). `seq` is the number of chunks the companion had pushed on that channel when
    /// the pause was detected, so the hive can place the hint against its own chunk sequence;
    /// `probability` is the model's score. A hive that predates the signal answers 404, which
    /// the companion takes as "not supported" and stops sending; older hives are unchanged.
    pub fn turn(
        &self,
        id: &str,
        channel: &str,
        seq: u64,
        probability: f32,
    ) -> Result<(), HiveError> {
        let path = format!(
            "/api/companion/meetings/{id}/turn?channel={channel}&seq={seq}&probability={probability:.3}"
        );
        Self::send(self.request(Method::POST, &path))?;
        Ok(())
    }
}

/// A send that failed before the hive answered, sorted into a trust failure (the hive's
/// certificate did not validate against the bundled public roots, #282) or an ordinary network
/// error. reqwest reports both as one error type, so the chain's text tells them apart (see
/// [`certificate_detail`]).
fn transport_error(e: reqwest::Error) -> HiveError {
    match certificate_detail(&e) {
        Some(detail) => HiveError::Trust(detail),
        None => HiveError::Network(e.to_string()),
    }
}

/// The first level below the top of an error chain that names a certificate, if any: the detail
/// of a rejected hive certificate ("invalid peer certificate: UnknownIssuer", an expired
/// certificate, a fatal `CertificateUnknown` alert, ...). The top level is skipped on purpose:
/// reqwest's own message embeds the request URL ("error sending request for url (...)"), so a
/// hive host or path containing the word would turn every DNS, timeout or refused-connection
/// failure into a trust failure. The levels below it (hyper, rustls) carry no URL; rustls names
/// the certificate in every trust failure and the transport's failures do not. The invariant
/// rests on dependency message text (reqwest 0.12 / rustls 0.23 as pinned in Cargo.lock), so a
/// bump of either should re-check it. `&dyn Error` so a test can walk a chain shaped like a real
/// failure.
fn certificate_detail(e: &(dyn std::error::Error + 'static)) -> Option<String> {
    let mut level = e.source();
    while let Some(err) = level {
        let message = err.to_string();
        if message.to_lowercase().contains("certificate") {
            return Some(message);
        }
        level = err.source();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(sample_rate: u32, max_chunk_bytes: usize) -> Info {
        Info {
            consent_version: "v1".into(),
            consent_text: String::new(),
            sample_rate,
            max_chunk_bytes,
        }
    }

    #[test]
    fn a_hive_that_takes_the_companions_stream_passes_the_format_check() {
        // Exactly the companion's format, and a chunk limit with room above it: both take the
        // stream as it is sent, so neither is a mismatch (#365).
        assert_eq!(info(16_000, 32_000).audio_format_mismatch(), None);
        assert_eq!(info(16_000, 1_048_576).audio_format_mismatch(), None);
    }

    #[test]
    fn a_different_sample_rate_is_refused_with_both_numbers_named() {
        let message = info(8_000, 32_000).audio_format_mismatch().unwrap();
        assert!(message.contains("8000 Hz"), "{message}");
        assert!(message.contains("16000 Hz"), "{message}");
        // The chunk limit matches, so only the rate is named.
        assert!(!message.contains("chunk limit"), "{message}");
    }

    #[test]
    fn a_chunk_limit_below_the_companions_chunks_is_refused_with_both_numbers_named() {
        let message = info(16_000, 10_000).audio_format_mismatch().unwrap();
        assert!(message.contains("10000 bytes"), "{message}");
        assert!(message.contains("32000-byte"), "{message}");
        // The rate matches, so only the chunk limit is named.
        assert!(!message.contains("sample rate"), "{message}");
    }

    #[test]
    fn both_mismatches_are_named_in_one_message() {
        let message = info(22_050, 8_192).audio_format_mismatch().unwrap();
        assert!(message.contains("22050 Hz"), "{message}");
        assert!(message.contains("16000 Hz"), "{message}");
        assert!(message.contains("8192 bytes"), "{message}");
        assert!(message.contains("32000-byte"), "{message}");
    }

    #[test]
    fn hive_urls_need_tls_unless_local() {
        assert_eq!(
            validate_base("https://hive.example.dev/").unwrap(),
            "https://hive.example.dev"
        );
        assert_eq!(
            validate_base(" https://h.example/x/ ").unwrap(),
            "https://h.example/x"
        );
        assert!(validate_base("http://localhost:3002").is_ok());
        assert!(validate_base("http://127.0.0.1:3002").is_ok());
        assert!(validate_base("http://hive.example.dev").is_err());
        assert!(validate_base("ftp://hive.example.dev").is_err());
        assert!(validate_base("not a url").is_err());
    }

    #[test]
    fn a_client_needs_a_token_and_a_valid_url() {
        assert!(matches!(
            Hive::new("https://h.example", " "),
            Err(HiveError::Config(_))
        ));
        assert!(matches!(
            Hive::new("http://h.example", "tok"),
            Err(HiveError::Config(_))
        ));
        assert!(Hive::new("https://h.example", "tok").is_ok());
    }

    #[test]
    fn errors_read_well() {
        assert_eq!(
            HiveError::Gap { expected: 3 }.to_string(),
            "chunk out of order; the hive expects 3"
        );
        assert_eq!(
            HiveError::Status {
                status: 403,
                message: "nope".into()
            }
            .to_string(),
            "hive answered 403: nope"
        );
        assert_eq!(
            HiveError::Network("no route to host".into()).to_string(),
            "cannot reach the hive: no route to host"
        );
        // A trust failure names itself, so a private-CA hive is not read as an unreachable one.
        assert_eq!(
            HiveError::Trust("invalid peer certificate: UnknownIssuer".into()).to_string(),
            "cannot trust the hive's certificate: invalid peer certificate: UnknownIssuer; the \
             companion validates the hive against public certificate authorities only (the root \
             set bundled in the app), so a hive behind a private one cannot be connected to yet"
        );
    }

    /// One level of a synthetic error chain, standing in for the reqwest → hyper → rustls chain
    /// a failed TLS handshake produces; `certificate_detail` walks the real one the same way.
    #[derive(Debug)]
    struct Level {
        message: String,
        inner: Option<Box<Level>>,
    }

    impl Level {
        fn new(message: &str) -> Level {
            Level {
                message: message.into(),
                inner: None,
            }
        }

        fn wrapping(self, message: &str) -> Level {
            Level {
                message: message.into(),
                inner: Some(Box::new(self)),
            }
        }
    }

    impl std::fmt::Display for Level {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "{}", self.message)
        }
    }

    impl std::error::Error for Level {
        fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
            self.inner
                .as_deref()
                .map(|l| l as &(dyn std::error::Error + 'static))
        }
    }

    #[test]
    fn a_rejected_certificate_is_a_trust_failure_and_nothing_else_is() {
        // Every way rustls reports an untrusted, expired or refused hive certificate names the
        // certificate somewhere in the chain, whatever the levels above it say.
        for detail in [
            "invalid peer certificate: UnknownIssuer",
            "invalid peer certificate: Expired",
            "invalid peer certificate: NotValidForName",
            "received fatal alert: CertificateUnknown",
        ] {
            let chain = Level::new(detail).wrapping("error trying to connect");
            assert_eq!(certificate_detail(&chain).as_deref(), Some(detail));
        }
        // A private-CA hive is still reached: the outer level names the URL, the chain's lower
        // level carries the certificate detail, and only that detail is kept.
        let chain = Level::new("invalid peer certificate: UnknownIssuer")
            .wrapping("error sending request for url (https://hive.example/)");
        assert_eq!(
            certificate_detail(&chain).as_deref(),
            Some("invalid peer certificate: UnknownIssuer")
        );
        // A hive URL containing the word does not turn a network failure into a trust failure:
        // the URL-bearing top level is never inspected.
        let chain = Level::new("error trying to connect: dns error: no such host")
            .wrapping("error sending request for url (https://cert.hive.example/certs)");
        assert_eq!(certificate_detail(&chain), None);
        // Ordinary network failures mention no certificate, so they stay network errors.
        for plain in [
            "error trying to connect: tcp connect error: Connection refused (os error 111)",
            "error trying to connect: dns error: no such host",
            "operation timed out",
        ] {
            let chain = Level::new(plain).wrapping("error sending request for url (https://h/)");
            assert_eq!(certificate_detail(&chain), None, "{plain}");
        }
    }

    #[test]
    fn replies_decode_with_defaults() {
        let r: Replies = serde_json::from_str(
            r#"{"next_seq":2,"state":"live","lines":[{"seq":2,"text":"hi"}]}"#,
        )
        .unwrap();
        assert_eq!(
            r.lines,
            vec![Line {
                seq: 2,
                text: "hi".into(),
                at: String::new()
            }]
        );
        assert!(!r.tone);
        let empty: Replies = serde_json::from_str(r#"{"next_seq":0,"state":"ended"}"#).unwrap();
        assert!(empty.lines.is_empty());
        let chime: Replies =
            serde_json::from_str(r#"{"next_seq":3,"state":"live","tone":true}"#).unwrap();
        assert!(chime.tone);
    }
    #[test]
    fn replies_decode_a_spoken_reply() {
        let r: Replies = serde_json::from_str(
            r#"{"next_seq":1,"state":"live","speech":{"id":1,"text":"An AI is speaking.","audio":"UklGRg==","duration_ms":900}}"#,
        )
        .unwrap();
        assert_eq!(
            r.speech,
            Some(Speech {
                id: 1,
                text: "An AI is speaking.".into(),
                audio: "UklGRg==".into(),
                duration_ms: 900
            })
        );
        let none: Replies = serde_json::from_str(r#"{"next_seq":0,"state":"live"}"#).unwrap();
        assert_eq!(none.speech, None);
        assert_eq!(none.cancel_speech, None);
        // Quorum sends the id as a bare number; hive relays it unchanged (hive#21916).
        let both: Replies = serde_json::from_str(
            r#"{"next_seq":1,"state":"live","cancel_speech":4,"speech":{"id":5}}"#,
        )
        .unwrap();
        assert_eq!(both.cancel_speech, Some(4));
        assert_eq!(both.speech.map(|c| c.id), Some(5));
    }

    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread::JoinHandle;

    /// Serves one canned `(status, body)` per connection on a loopback port, then returns the raw
    /// requests it saw (lowercased, so header names compare however the client cases them).
    fn serve(replies: Vec<(u16, &'static str)>) -> (String, JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let handle = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for (status, body) in replies {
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
                let head = String::from_utf8_lossy(&raw[..head_end]).to_lowercase();
                let want = head
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length:"))
                    .and_then(|v| v.trim().parse::<usize>().ok())
                    .unwrap_or(0);
                while raw.len() < head_end + want {
                    let n = conn.read(&mut buf).unwrap();
                    assert!(n > 0, "client closed before finishing its request body");
                    raw.extend_from_slice(&buf[..n]);
                }
                seen.push(String::from_utf8_lossy(&raw).to_lowercase());
                let reply = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                conn.write_all(reply.as_bytes()).unwrap();
            }
            seen
        });
        (base, handle)
    }

    #[test]
    fn a_conflict_with_expected_seq_is_a_gap_and_the_request_is_well_formed() {
        let (base, server) = serve(vec![(409, r#"{"error":"gap","expected_seq":7}"#)]);
        let hive = Hive::new(&base, " tok ").unwrap();
        let err = hive.audio("m1", "mic", 3, vec![1, 2, 3, 4]).unwrap_err();
        assert!(matches!(err, HiveError::Gap { expected: 7 }), "{err:?}");
        let seen = server.join().unwrap();
        assert!(
            seen[0].starts_with("post /api/companion/meetings/m1/audio?channel=mic&seq=3 "),
            "{}",
            seen[0]
        );
        assert!(
            seen[0].contains("x-hive-companion-token: tok\r\n"),
            "{}",
            seen[0]
        );
        assert!(seen[0].contains("content-type: application/octet-stream"));
        assert!(seen[0].contains("content-length: 4"));
    }

    #[test]
    fn a_text_segment_is_posted_as_json_with_its_times() {
        let ok = r#"{"seq":3,"duplicate":false}"#;
        let (base, server) = serve(vec![(200, ok)]);
        let hive = Hive::new(&base, "tok").unwrap();
        hive.segment("m1", "mic", 3, 1200, 2100, Some(1900), "hello Betty")
            .unwrap();
        let seen = server.join().unwrap();
        assert!(
            seen[0].starts_with("post /api/companion/meetings/m1/segments?channel=mic&seq=3 "),
            "{}",
            seen[0]
        );
        assert!(seen[0].contains("content-type: application/json"));
        assert!(seen[0].contains(r#""start_ms":1200"#), "{}", seen[0]);
        assert!(seen[0].contains(r#""end_ms":2100"#), "{}", seen[0]);
        assert!(seen[0].contains(r#""speech_end_ms":1900"#), "{}", seen[0]);
        assert!(seen[0].contains(r#""text":"hello betty""#), "{}", seen[0]);
    }

    #[test]
    fn a_text_segment_gap_is_answered_with_the_expected_seq() {
        let (base, server) = serve(vec![(409, r#"{"error":"gap","expected_seq":7}"#)]);
        let hive = Hive::new(&base, "tok").unwrap();
        let err = hive
            .segment("m1", "call", 3, 0, 99, None, "hi")
            .unwrap_err();
        assert!(matches!(err, HiveError::Gap { expected: 7 }), "{err:?}");
        server.join().unwrap();
    }

    #[test]
    fn other_error_statuses_keep_the_hives_message() {
        let (base, server) = serve(vec![
            (403, r#"{"error":"nope"}"#),
            (409, r#"{"error":"ended"}"#),
            (500, "<html>boom</html>"),
        ]);
        let hive = Hive::new(&base, "tok").unwrap();
        let denied = hive.info().unwrap_err();
        assert!(
            matches!(&denied, HiveError::Status { status: 403, message } if message == "nope"),
            "{denied:?}"
        );
        // A 409 without expected_seq is an ordinary status error, not a gap.
        let ended = hive.end("m1").unwrap_err();
        assert!(
            matches!(&ended, HiveError::Status { status: 409, message } if message == "ended"),
            "{ended:?}"
        );
        // An unreadable error body still reports the status, with an empty message.
        let boom = hive.end("m1").unwrap_err();
        assert!(
            matches!(&boom, HiveError::Status { status: 500, message } if message.is_empty()),
            "{boom:?}"
        );
        server.join().unwrap();
    }

    /// A wedged hive — the outage the stop path actually meets (#376): the connection is
    /// accepted and never answered, so the request fails only at its deadline.
    #[test]
    fn the_end_request_gives_up_long_before_the_client_timeout() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let _wedged = std::thread::spawn(move || {
            let (_conn, _) = listener.accept().unwrap();
            std::thread::sleep(REQUEST_TIMEOUT * 2);
        });
        let hive = Hive::new(&base, "tok").unwrap();
        let started = std::time::Instant::now();
        let err = hive.end("m1").unwrap_err();
        let waited = started.elapsed();
        // Stop and app quit wait on this one request, so it carries its own short deadline
        // (END_TIMEOUT): the call fails as unreachable within it, not after the client's full
        // 30-second timeout, which held the window on the listening screen — or the whole
        // exit — for up to half a minute.
        assert!(matches!(err, HiveError::Network(_)), "{err:?}");
        assert!(waited < REQUEST_TIMEOUT, "end waited {waited:?}");
    }

    #[test]
    fn replies_never_ask_before_the_start_and_decode_the_answer() {
        let (base, server) = serve(vec![(
            200,
            r#"{"next_seq":5,"state":"live","tone":true,"lines":[{"seq":4,"text":"hi"}]}"#,
        )]);
        let hive = Hive::new(&base, "tok").unwrap();
        let r = hive.replies("m1", -9).unwrap();
        assert_eq!((r.next_seq, r.tone, r.lines.len()), (5, true, 1));
        let seen = server.join().unwrap();
        assert!(
            seen[0].starts_with("get /api/companion/meetings/m1/replies?after=0 "),
            "{}",
            seen[0]
        );
    }

    fn start_request(speech_allowed: Option<bool>) -> StartRequest<'static> {
        StartRequest {
            title: "t",
            app: "zoom",
            host_name: "",
            consent_version: "v1",
            consent_attested: true,
            speech_allowed,
        }
    }

    #[test]
    fn a_start_sends_speech_allowed_only_when_set() {
        let meeting = r#"{"id":"m1","state":"live"}"#;
        let (base, server) = serve(vec![(200, meeting), (200, meeting)]);
        let hive = Hive::new(&base, "tok").unwrap();
        hive.start(&start_request(None)).unwrap();
        hive.start(&start_request(Some(true))).unwrap();
        let seen = server.join().unwrap();
        assert!(seen[0].starts_with("post /api/companion/meetings "));
        assert!(!seen[0].contains("speech_allowed"), "{}", seen[0]);
        assert!(seen[1].contains(r#""speech_allowed":true"#), "{}", seen[1]);
    }

    #[test]
    fn a_turn_report_is_well_formed() {
        let (base, server) = serve(vec![(200, r#"{"accepted":true}"#)]);
        let hive = Hive::new(&base, "tok").unwrap();
        hive.turn("m1", "mic", 3, 0.8756).unwrap();
        let seen = server.join().unwrap();
        assert!(
            seen[0].starts_with(
                "post /api/companion/meetings/m1/turn?channel=mic&seq=3&probability=0.876 "
            ),
            "{}",
            seen[0]
        );
        assert!(
            seen[0].contains("x-hive-companion-token: tok\r\n"),
            "{}",
            seen[0]
        );
    }

    #[test]
    fn a_hive_without_the_turn_route_answers_a_status_error() {
        let (base, server) = serve(vec![(404, r#"{"error":"no such route"}"#)]);
        let hive = Hive::new(&base, "tok").unwrap();
        let err = hive.turn("m1", "call", 0, 0.9).unwrap_err();
        assert!(
            matches!(&err, HiveError::Status { status: 404, .. }),
            "{err:?}"
        );
        server.join().unwrap();
    }

    #[test]
    fn speech_reports_carry_the_clip_status_and_an_encoded_reason() {
        let ok = r#"{"id":1,"accepted":true}"#;
        let (base, server) = serve(vec![(200, ok), (200, ok), (200, ok)]);
        let hive = Hive::new(&base, "tok").unwrap();
        hive.speech("m1", 1, true, None).unwrap();
        hive.speech("m1", 2, false, Some("no such device: bh&x"))
            .unwrap();
        hive.speech("m1", 3, true, Some("ignored")).unwrap();
        let seen = server.join().unwrap();
        let path = "post /api/companion/meetings/m1/speech?";
        let failed = "id=2&status=failed&reason=no+such+device%3a+bh%26x ";
        assert!(seen[0].starts_with(&format!("{path}id=1&status=played ")));
        assert!(
            seen[1].starts_with(&format!("{path}{failed}")),
            "{}",
            seen[1]
        );
        assert!(seen[2].starts_with(&format!("{path}id=3&status=played ")));
        assert!(seen[0].contains("x-hive-companion-token: tok\r\n"));
    }

    #[test]
    fn an_unreadable_success_body_is_a_network_error() {
        let (base, server) = serve(vec![(200, "not json")]);
        let hive = Hive::new(&base, "tok").unwrap();
        assert!(matches!(hive.info().unwrap_err(), HiveError::Network(_)));
        server.join().unwrap();
    }

    #[test]
    fn a_redirect_is_not_followed_so_the_token_stays_on_the_hive() {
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
        let hive = Hive::new(&base, "tok").unwrap();
        let err = hive.info().unwrap_err();
        assert!(
            matches!(err, HiveError::Status { status: 302, .. }),
            "{err:?}"
        );
        server.join().unwrap();
        assert_eq!(
            elsewhere.accept().map(|_| ()).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock,
            "the redirect target was contacted"
        );
    }

    #[test]
    fn an_unreachable_hive_is_a_network_error() {
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let hive = Hive::new(&format!("http://127.0.0.1:{port}"), "tok").unwrap();
        assert!(matches!(hive.info().unwrap_err(), HiveError::Network(_)));
    }
}
