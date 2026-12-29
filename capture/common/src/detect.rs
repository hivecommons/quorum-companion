//! The `detect` mode's state machines, shared by the Linux and Windows helpers so call detection
//! cannot drift between them (#524): when a call starts and ends (`Detector`, with its two-poll
//! grace), the once-per-episode report of a microphone user outside the meeting-app table
//! (`Unrecognized`, #257), the poll cadence, and the JSON lines `detect` prints. What each helper
//! keeps is how it finds the apps using the microphone (`capture/linux/src/graph.rs` reads the
//! PipeWire graph, `capture/windows/src/apps.rs` a WASAPI session and process snapshot). The macOS
//! helper's `CallTracker` (`capture/macos/core.swift`) follows these rules; Swift cannot link this
//! crate (#274).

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
        let (event, key, app) = match self {
            CallEvent::Started { key, app } => ("call_started", key, app),
            CallEvent::Ended { key, app } => ("call_ended", key, app),
        };
        json!({ "event": event, "bundle_id": key.as_ref(), "app": app.as_ref() })
    }
}

/// The JSON line for a microphone user that matches no table entry (#257): `name` is its binary
/// or executable.
pub fn unrecognized_json(name: &str) -> Value {
    json!({ "event": "unrecognized_app", "bundle_id": name })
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
