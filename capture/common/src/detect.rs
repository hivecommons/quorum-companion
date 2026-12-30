//! The `detect` mode's state machines, shared by the Linux and Windows helpers so call detection
//! cannot drift between them (#524): when a call starts and ends (`Detector`, with its two-poll
//! grace), the once-per-episode report of a microphone user outside the meeting-app table
//! (`Unrecognized`, #257), the poll cadence, and the JSON lines `detect` prints — which the host
//! parses back as [`DetectLine`] (#564), so the two sides share one declaration of the keys. What
//! each helper keeps is how it finds the apps using the microphone (`capture/linux/src/graph.rs`
//! reads the PipeWire graph, `capture/windows/src/apps.rs` a WASAPI session and process snapshot).
//! The macOS helper's `CallTracker` (`capture/macos/core.swift`) follows these rules; Swift
//! cannot link this crate (#274).

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use serde_json::{json, Value};

/// How often `detect` polls which apps use the microphone.
pub const POLL: Duration = Duration::from_secs(2);
/// A call ends after this many polls in a row without the app using the microphone (as on macOS).
pub const MISSES_TO_END: u32 = 2;

/// A call change [`Detector::step`] reports: `key` is the app id the helper passes around
/// (`bundle_id` in the JSON: the app id on Linux, the executable on Windows), `app` the name hive
/// records.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallEvent<K, A> {
    Started { key: K, app: A },
    Ended { key: K, app: A },
}

impl<K: AsRef<str>, A: AsRef<str>> CallEvent<K, A> {
    /// The JSON line the app reads (same keys as the macOS helper).
    pub fn to_json(&self) -> Value {
        let (kind, key, app) = match self {
            CallEvent::Started { key, app } => (EventKind::CallStarted, key, app),
            CallEvent::Ended { key, app } => (EventKind::CallEnded, key, app),
        };
        json!({ "event": kind.wire_name(), "bundle_id": key.as_ref(), "app": app.as_ref() })
    }
}

/// The JSON line for a microphone user that matches no table entry (#257): `name` is its binary
/// or executable.
pub fn unrecognized_json(name: &str) -> Value {
    json!({ "event": EventKind::UnrecognizedApp.wire_name(), "bundle_id": name })
}

/// The kind of a `detect` line. The wire name is the `event` key's value the helpers print and
/// the host matches on, so both sides take it from here (#564); the UI name is the kebab-case
/// event name the window listens for, derived in this one place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventKind {
    CallStarted,
    CallEnded,
    UnrecognizedApp,
}

impl EventKind {
    /// The `event` key's value on the line.
    pub fn wire_name(self) -> &'static str {
        match self {
            EventKind::CallStarted => "call_started",
            EventKind::CallEnded => "call_ended",
            EventKind::UnrecognizedApp => "unrecognized_app",
        }
    }

    /// The kebab-case event name the window listens for (`call-started`, `ui/main.js`).
    pub fn ui_name(self) -> &'static str {
        match self {
            EventKind::CallStarted => "call-started",
            EventKind::CallEnded => "call-ended",
            EventKind::UnrecognizedApp => "unrecognized-app",
        }
    }

    /// The kind a wire name names, or `None` for an event this version does not know.
    fn from_wire_name(name: &str) -> Option<Self> {
        Some(match name {
            "call_started" => EventKind::CallStarted,
            "call_ended" => EventKind::CallEnded,
            "unrecognized_app" => EventKind::UnrecognizedApp,
            _ => return None,
        })
    }
}

/// One line of the helper's `detect` stdout: the host's counterpart of [`CallEvent::to_json`] and
/// [`unrecognized_json`] (`src-tauri/src/main.rs`), so the keys and the event names are declared
/// once, on both sides of the crate boundary, instead of the host reading them by string key
/// (#564). `app` is absent from an [`EventKind::UnrecognizedApp`] line, which carries only the
/// name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetectLine {
    pub kind: EventKind,
    /// The app id the helper passes around (the `bundle_id` key); empty when the line carries
    /// none, as the host's unnamed diagnostics message already handles (#257).
    pub bundle_id: String,
    /// The name hive records (the `app` key).
    pub app: Option<String>,
}

/// The string at `key`, or `None` when the key is absent or not a string.
fn str_field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(|v| v.as_str())
}

impl DetectLine {
    /// Parses one `detect` stdout line, or `None` when it is not JSON or names no event this
    /// version knows; the host skips those, as it already skips a line that is not JSON. A
    /// missing `bundle_id` parses as empty rather than refusing the line, so a nameless
    /// unrecognized-app event still reaches the diagnostics log.
    pub fn parse(line: &str) -> Option<DetectLine> {
        let value = serde_json::from_str::<Value>(line).ok()?;
        let kind = EventKind::from_wire_name(value.get("event")?.as_str()?)?;
        let bundle_id = str_field(&value, "bundle_id")
            .unwrap_or_default()
            .to_string();
        let app = str_field(&value, "app").map(str::to_string);
        Some(DetectLine {
            kind,
            bundle_id,
            app,
        })
    }

    /// The line again, as the helper wrote it: what the host passes to the window.
    pub fn to_json(&self) -> Value {
        match &self.app {
            Some(app) => json!({
                "event": self.kind.wire_name(),
                "bundle_id": self.bundle_id,
                "app": app
            }),
            None => json!({ "event": self.kind.wire_name(), "bundle_id": self.bundle_id }),
        }
    }
}

/// Turns polls of the apps in a call into started / ended events. A call ends only after
/// `misses_to_end` polls in a row without the app using the microphone, so a short mute or a
/// device switch does not end it. Within one poll the ended calls come first, then the started
/// ones, each in key order.
pub struct Detector<K, A> {
    misses_to_end: u32,
    /// App key to (hive app name, polls missed so far).
    active: BTreeMap<K, (A, u32)>,
}

impl<K: Ord + Clone, A: Clone> Detector<K, A> {
    pub fn new(misses_to_end: u32) -> Self {
        Detector {
            misses_to_end: misses_to_end.max(1),
            active: BTreeMap::new(),
        }
    }

    /// The events for this poll, given the apps in a call now (key to hive app name).
    pub fn step(&mut self, now: &BTreeMap<K, A>) -> Vec<CallEvent<K, A>> {
        let mut events = Vec::new();
        let mut ended = Vec::new();
        for (key, (_, misses)) in self.active.iter_mut() {
            if now.contains_key(key) {
                *misses = 0;
            } else {
                *misses += 1;
                if *misses >= self.misses_to_end {
                    ended.push(key.clone());
                }
            }
        }
        for key in ended {
            if let Some((app, _)) = self.active.remove(&key) {
                events.push(CallEvent::Ended { key, app });
            }
        }
        for (key, app) in now {
            if let Entry::Vacant(slot) = self.active.entry(key.clone()) {
                slot.insert((app.clone(), 0));
                events.push(CallEvent::Started {
                    key: key.clone(),
                    app: app.clone(),
                });
            }
        }
        events
    }
}

/// Reports microphone users that match no table entry (#257): one report per name per episode of
/// microphone use, with the same grace as call detection, so a short mute does not re-report.
pub struct Unrecognized<K> {
    misses_to_end: u32,
    /// Name to polls missed so far.
    seen: BTreeMap<K, u32>,
}

impl<K: Ord + Clone> Unrecognized<K> {
    pub fn new(misses_to_end: u32) -> Self {
        Unrecognized {
            misses_to_end: misses_to_end.max(1),
            seen: BTreeMap::new(),
        }
    }

    /// The names to report this poll, in order: each one in `now` that was not reported yet (a
    /// name stays reported until `misses_to_end` polls in a row without it).
    pub fn step(&mut self, now: &BTreeSet<K>) -> Vec<K> {
        let mut reports = Vec::new();
        let misses_to_end = self.misses_to_end;
        self.seen.retain(|name, misses| {
            if now.contains(name) {
                *misses = 0;
                return true;
            }
            *misses += 1;
            *misses < misses_to_end
        });
        for name in now {
            if !self.seen.contains_key(name) {
                self.seen.insert(name.clone(), 0);
                reports.push(name.clone());
            }
        }
        reports
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn calls(entries: &[(&'static str, &'static str)]) -> BTreeMap<&'static str, &'static str> {
        entries.iter().copied().collect()
    }

    fn started(key: &'static str, app: &'static str) -> CallEvent<&'static str, &'static str> {
        CallEvent::Started { key, app }
    }

    fn ended(key: &'static str, app: &'static str) -> CallEvent<&'static str, &'static str> {
        CallEvent::Ended { key, app }
    }

    fn names(entries: &[&str]) -> BTreeSet<String> {
        entries.iter().map(|n| n.to_string()).collect()
    }

    #[test]
    fn detection_has_a_one_poll_grace() {
        let mut d = Detector::new(MISSES_TO_END);
        let zoom = calls(&[("zoom", "zoom")]);
        let none = calls(&[]);
        assert_eq!(d.step(&zoom), [started("zoom", "zoom")]);
        assert!(d.step(&zoom).is_empty());
        // One poll without the microphone (a mute, a device switch) is not the end.
        assert!(d.step(&none).is_empty());
        assert!(d.step(&zoom).is_empty());
        assert!(d.step(&none).is_empty());
        assert_eq!(d.step(&none), [ended("zoom", "zoom")]);
        assert!(d.step(&none).is_empty());
        // A new call of the same app starts again.
        assert_eq!(d.step(&zoom), [started("zoom", "zoom")]);
    }

    #[test]
    fn detection_tracks_apps_separately() {
        let mut d = Detector::new(1);
        let both = calls(&[("chrome", "browser"), ("slack", "slack")]);
        assert_eq!(
            d.step(&both),
            [started("chrome", "browser"), started("slack", "slack")]
        );
        let chrome = calls(&[("chrome", "browser")]);
        assert_eq!(d.step(&chrome), [ended("slack", "slack")]);
    }

    #[test]
    fn ended_calls_come_before_started_ones_in_one_poll() {
        let mut d = Detector::new(1);
        assert_eq!(
            d.step(&calls(&[("zoom.exe", "zoom")])),
            [started("zoom.exe", "zoom")]
        );
        assert_eq!(
            d.step(&calls(&[("slack.exe", "slack")])),
            [ended("zoom.exe", "zoom"), started("slack.exe", "slack")]
        );
    }

    #[test]
    fn a_zero_grace_still_waits_one_poll() {
        let mut d = Detector::new(0);
        assert_eq!(d.step(&calls(&[("zoom", "zoom")])).len(), 1);
        assert_eq!(d.step(&calls(&[])), [ended("zoom", "zoom")]);
        let mut u = Unrecognized::new(0);
        assert_eq!(u.step(&names(&["skype"])), ["skype"]);
        assert!(u.step(&names(&[])).is_empty());
        assert_eq!(u.step(&names(&["skype"])), ["skype"]);
    }

    #[test]
    fn owned_keys_work_as_well_as_static_ones() {
        let mut d: Detector<String, String> = Detector::new(MISSES_TO_END);
        let now = BTreeMap::from([("zoom".to_string(), "zoom".to_string())]);
        assert_eq!(
            d.step(&now),
            [CallEvent::Started {
                key: "zoom".to_string(),
                app: "zoom".to_string()
            }]
        );
    }

    #[test]
    fn events_are_the_macos_json_lines() {
        let line = started("zoom", "zoom").to_json().to_string();
        let expected = r#"{"app":"zoom","bundle_id":"zoom","event":"call_started"}"#;
        assert_eq!(line, expected);
        let line = ended("chrome.exe", "browser").to_json();
        assert_eq!(line["event"], "call_ended");
        assert_eq!(line["bundle_id"], "chrome.exe");
        assert_eq!(line["app"], "browser");
        let line = unrecognized_json("skype").to_string();
        assert_eq!(line, r#"{"bundle_id":"skype","event":"unrecognized_app"}"#);
    }

    #[test]
    fn the_host_parses_the_lines_the_helpers_print() {
        // The consumer side of the contract (#564): what to_json and unrecognized_json write is
        // what DetectLine parses, and the line comes back as the same JSON, so the window's
        // payload is the helper's own line.
        let started = started("zoom", "zoom").to_json().to_string();
        let line = DetectLine::parse(&started).expect("a call line parses");
        assert_eq!(line.kind, EventKind::CallStarted);
        assert_eq!(line.bundle_id, "zoom");
        assert_eq!(line.app.as_deref(), Some("zoom"));
        assert_eq!(line.to_json().to_string(), started);
        let ended = ended("chrome.exe", "browser").to_json().to_string();
        let line = DetectLine::parse(&ended).expect("an end line parses");
        assert_eq!(line.kind, EventKind::CallEnded);
        assert_eq!(line.to_json().to_string(), ended);
        let unrecognized = unrecognized_json("skype").to_string();
        let line = DetectLine::parse(&unrecognized).expect("an unrecognized line parses");
        assert_eq!(line.kind, EventKind::UnrecognizedApp);
        assert_eq!(line.bundle_id, "skype");
        assert_eq!(line.app, None);
        assert_eq!(line.to_json().to_string(), unrecognized);
    }

    #[test]
    fn lines_that_are_not_detect_events_are_refused() {
        assert_eq!(DetectLine::parse("not json"), None);
        // The `capturing` event goes to the helper's stderr, not this contract.
        assert_eq!(DetectLine::parse(r#"{"event": "capturing"}"#), None);
        assert_eq!(DetectLine::parse("{}"), None);
        assert_eq!(DetectLine::parse(r#"{"event": 7}"#), None);
        // A nameless unrecognized event still parses, with an empty name, so the host records a
        // diagnostics line for it rather than dropping it (#257).
        let line = DetectLine::parse(r#"{"event": "unrecognized_app"}"#).expect("parses");
        assert_eq!(line.kind, EventKind::UnrecognizedApp);
        assert_eq!(line.bundle_id, "");
        assert_eq!(
            line.to_json().to_string(),
            r#"{"bundle_id":"","event":"unrecognized_app"}"#
        );
        // A call line without an app parses with the app absent, not wrong.
        let no_app = r#"{"event": "call_started", "bundle_id": "zoom"}"#;
        let line = DetectLine::parse(no_app).expect("parses");
        assert_eq!(line.app, None);
    }

    #[test]
    fn ui_names_are_the_kebab_case_of_the_wire_names() {
        assert_eq!(EventKind::CallStarted.wire_name(), "call_started");
        assert_eq!(EventKind::CallStarted.ui_name(), "call-started");
        assert_eq!(EventKind::CallEnded.wire_name(), "call_ended");
        assert_eq!(EventKind::CallEnded.ui_name(), "call-ended");
        assert_eq!(EventKind::UnrecognizedApp.wire_name(), "unrecognized_app");
        assert_eq!(EventKind::UnrecognizedApp.ui_name(), "unrecognized-app");
    }

    #[test]
    fn unrecognized_names_are_reported_once_per_episode() {
        let mut u = Unrecognized::new(MISSES_TO_END);
        let skype = names(&["skype"]);
        let none = names(&[]);
        assert_eq!(u.step(&skype), ["skype"]);
        // Still recording: no re-report.
        assert!(u.step(&skype).is_empty());
        // One poll without the microphone (a mute) is not a new episode.
        assert!(u.step(&none).is_empty());
        assert!(u.step(&skype).is_empty());
        // Two polls without it end the episode, so the next use reports again.
        assert!(u.step(&none).is_empty());
        assert!(u.step(&none).is_empty());
        assert_eq!(u.step(&skype), ["skype"]);
        // A second unrecognized name alongside is its own report.
        assert_eq!(u.step(&names(&["skype", "discord"])), ["discord"]);
    }
}
