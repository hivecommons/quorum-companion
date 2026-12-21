//! What the helper reads from the PipeWire graph, and the decisions it takes from it. Plain
//! logic over the JSON of `pw-dump` and `pactl --format=json`, tested on every platform.
//!
//! Every app stream is a node: `Stream/Output/Audio` for what the app plays (the call audio the
//! helper captures), `Stream/Input/Audio` for what it records (a meeting app using the
//! microphone means a call is on). Nodes carry the app's `application.process.binary`, which
//! [`crate::apps`] maps to a meeting app. Output devices are `Audio/Sink` nodes, which
//! `outputs` lists and `play` targets.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use serde_json::{json, Value};

use crate::apps;

/// Which way an app stream goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    /// The app plays audio (`Stream/Output/Audio`): the call channel.
    Output,
    /// The app records audio (`Stream/Input/Audio`): it is using a microphone.
    Input,
}

/// One meeting app stream in the graph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamNode {
    /// `object.serial`, what `pw-record --target` takes (it is never reused, unlike ids).
    pub serial: u64,
    pub direction: Direction,
    pub app_id: &'static str,
    /// The node is processing audio (state `running`), not idle or suspended.
    pub running: bool,
}

/// A number that may be written as a JSON number or a string (pactl writes properties as
/// strings, pw-dump writes `object.serial` as a number).
fn number(value: Option<&Value>) -> Option<u64> {
    match value? {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// The meeting app a set of stream properties belongs to.
fn app_of(props: &Value) -> Option<&'static apps::MeetingApp> {
    let binary = props
        .get("application.process.binary")
        .and_then(Value::as_str);
    let name = props.get("application.name").and_then(Value::as_str);
    binary
        .and_then(apps::by_binary)
        .or_else(|| name.and_then(apps::by_binary))
}

/// The meeting app streams in a `pw-dump` snapshot. Anything that is not a meeting app's
/// stream node (devices, links, the helper's own recorders) is skipped; bad JSON gives none.
pub fn parse_pw_dump(json: &str) -> Vec<StreamNode> {
    let Ok(Value::Array(objects)) = serde_json::from_str::<Value>(json) else {
        return Vec::new();
    };
    let null = Value::Null;
    let mut nodes = Vec::new();
    for object in &objects {
        if object.get("type").and_then(Value::as_str) != Some("PipeWire:Interface:Node") {
            continue;
        }
        let Some(id) = number(object.get("id")) else {
            continue;
        };
        let Some(info) = object.get("info") else {
            continue;
        };
        let props = info.get("props").unwrap_or(&null);
        let direction = match props.get("media.class").and_then(Value::as_str) {
            Some("Stream/Output/Audio") => Direction::Output,
            Some("Stream/Input/Audio") => Direction::Input,
            _ => continue,
        };
        let Some(app) = app_of(props) else {
            continue;
        };
        nodes.push(StreamNode {
            serial: number(props.get("object.serial")).unwrap_or(id),
            direction,
            app_id: app.id,
            running: info.get("state").and_then(Value::as_str) == Some("running"),
        });
    }
    nodes
}

/// One audio output device (an `Audio/Sink` node) for `outputs` and `play`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sink {
    /// `node.name`, what `pw-play --target` and `paplay --device` take. Unlike the node id it
    /// survives a reboot.
    pub id: String,
    /// `node.description`, the name the desktop shows (the id when there is none).
    pub name: String,
    /// A best-effort hint that this is a null or virtual sink, not a sound card.
    pub is_virtual: bool,
}

/// A boolean property, written as a JSON bool or as a string.
fn flag(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => s.trim() == "true",
        _ => false,
    }
}

/// Whether a sink's properties look like a null or virtual sink: the null-audio-sink factory
/// (`pactl load-module module-null-sink`, or a `support.null-audio-sink` in the PipeWire
/// config), `node.virtual`, or a sink with no device behind it (loopbacks, combine sinks).
fn is_virtual_sink(props: &Value) -> bool {
    let text = |key: &str| props.get(key).and_then(Value::as_str).unwrap_or("");
    let no_device = text("device.api").is_empty() && props.get("device.id").is_none();
    let named_virtual = [text("node.name"), text("node.description")]
        .iter()
        .any(|s| s.to_ascii_lowercase().contains("virtual"));
    text("factory.name").contains("null-audio-sink")
        || flag(props.get("node.virtual"))
        || no_device
        || named_virtual
}

/// The audio output devices in a `pw-dump` snapshot, in graph order. Stream nodes, sources
/// and nodes without a `node.name` are skipped; bad JSON gives none.
pub fn parse_sinks(json: &str) -> Vec<Sink> {
    let Ok(Value::Array(objects)) = serde_json::from_str::<Value>(json) else {
        return Vec::new();
    };
    let mut sinks = Vec::new();
    for object in &objects {
        if object.get("type").and_then(Value::as_str) != Some("PipeWire:Interface:Node") {
            continue;
        }
        let Some(props) = object.get("info").and_then(|info| info.get("props")) else {
            continue;
        };
        if props.get("media.class").and_then(Value::as_str) != Some("Audio/Sink") {
            continue;
        }
        let Some(id) = props.get("node.name").and_then(Value::as_str) else {
            continue;
        };
        let name = props
            .get("node.description")
            .and_then(Value::as_str)
            .filter(|d| !d.trim().is_empty())
            .unwrap_or(id);
        sinks.push(Sink {
            id: id.to_string(),
            name: name.to_string(),
            is_virtual: is_virtual_sink(props),
        });
    }
    sinks
}

fn sink_json(sink: &Sink) -> Value {
    json!({
        "id": sink.id,
        "name": sink.name,
        "virtual": sink.is_virtual,
    })
}

/// The JSON array `outputs` prints (same keys as the macOS and Windows helpers).
pub fn outputs_json(sinks: &[Sink]) -> Value {
    Value::Array(sinks.iter().map(sink_json).collect())
}

/// Meeting apps that are recording (using a microphone) right now: id to hive app name.
pub fn apps_in_call(nodes: &[StreamNode]) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for node in nodes {
        if node.direction != Direction::Input || !node.running {
            continue;
        }
        if let Some(app) = apps::by_id(node.app_id) {
            out.insert(app.id.to_string(), app.app.to_string());
        }
    }
    out
}

/// Meeting apps with any stream in the graph (they are running even if `/proc` hides them,
/// e.g. in a sandbox).
pub fn apps_with_streams(nodes: &[StreamNode]) -> BTreeSet<&'static str> {
    nodes.iter().map(|n| n.app_id).collect()
}

/// The recording tools the helper itself drives; a node of theirs is the helper's own
/// recorder, never a meeting app, so it is never reported as unrecognized microphone use.
const SELF_TOOLS: &[&str] = &["pw-record", "parec"];

/// Binaries with a running recording stream (`Stream/Input/Audio` in state `running`) that
/// match no meeting-app table entry (#257): what `detect` reports as unrecognized microphone
/// use, so a vendor's binary rename surfaces in the local diagnostics log instead of making
/// the companion silently blind on that app. The helper's own recorders (the tools above, or
/// anything recording under the companion's name, as a capture running beside the detector
/// does) are excluded. Bad JSON gives none.
pub fn unrecognized_inputs(json: &str) -> BTreeSet<String> {
    let Ok(Value::Array(objects)) = serde_json::from_str::<Value>(json) else {
        return BTreeSet::new();
    };
    let null = Value::Null;
    let mut out = BTreeSet::new();
    for object in &objects {
        if object.get("type").and_then(Value::as_str) != Some("PipeWire:Interface:Node") {
            continue;
        }
        let Some(info) = object.get("info") else {
            continue;
        };
        let props = info.get("props").unwrap_or(&null);
        if props.get("media.class").and_then(Value::as_str) != Some("Stream/Input/Audio") {
            continue;
        }
        if info.get("state").and_then(Value::as_str) != Some("running") {
            continue;
        }
        let Some(binary) = props
            .get("application.process.binary")
            .and_then(Value::as_str)
        else {
            continue;
        };
        if apps::by_binary(binary).is_some()
            || SELF_TOOLS.contains(&binary)
            || props.get("application.name").and_then(Value::as_str) == Some("Quorum Companion")
        {
            continue;
        }
        out.insert(binary.to_string());
    }
    out
}

/// The app's output stream to capture: a running one first, then the newest.
pub fn best_output<'a>(nodes: &'a [StreamNode], app_id: &str) -> Option<&'a StreamNode> {
    nodes
        .iter()
        .filter(|n| is_output_of(n, app_id))
        .max_by_key(|n| (n.running, n.serial))
}

fn is_output_of(node: &StreamNode, app_id: &str) -> bool {
    node.direction == Direction::Output && node.app_id == app_id
}

/// The output stream to capture next, given the one being captured (by serial). The helper
/// stays on its stream while it exists, and moves when it is gone or when it is silent (not
/// running) while another of the app's streams plays: meeting apps open a new stream when the
/// person changes the speaker, browsers open one per tab.
pub fn next_target(current: Option<u64>, nodes: &[StreamNode], app_id: &str) -> Option<u64> {
    let best = best_output(nodes, app_id);
    let is_current = |n: &&StreamNode| Some(n.serial) == current && is_output_of(n, app_id);
    match (nodes.iter().find(is_current), best) {
        (Some(cur), Some(best)) if !cur.running && best.running => Some(best.serial),
        (Some(cur), _) => Some(cur.serial),
        (None, best) => best.map(|n| n.serial),
    }
}

/// How long a PipeWire recorder may stay silent on a stream that is playing before the helper
/// switches to the PulseAudio fallback.
pub const NO_DATA_GRACE: Duration = Duration::from_secs(6);

/// Whether to give up on `pw-record` and record through pipewire-pulse instead: it exited
/// before giving any audio (an old `pw-record` that cannot write raw audio to stdout, or a
/// session manager that refused the link), or it gave nothing for [`NO_DATA_GRACE`] while the
/// stream it targets is playing (the link was never made).
pub fn should_fall_back(bytes: u64, elapsed: Duration, exited: bool, playing: bool) -> bool {
    bytes == 0 && (exited || (playing && elapsed >= NO_DATA_GRACE))
}

/// The pipewire-pulse sink-input index of a stream, from `pactl --format=json list
/// sink-inputs`: the one with the stream's `object.serial`, else the app's newest uncorked
/// sink-input. `None` when the JSON is unusable or nothing matches.
pub fn sink_input_index(json: &str, serial: u64, app_id: &str) -> Option<u64> {
    let Ok(Value::Array(inputs)) = serde_json::from_str::<Value>(json) else {
        return None;
    };
    let props = |input: &Value| input.get("properties").cloned().unwrap_or_default();
    let exact = inputs
        .iter()
        .find(|&input| number(props(input).get("object.serial")) == Some(serial));
    if let Some(input) = exact {
        return number(input.get("index"));
    }
    inputs
        .iter()
        .filter(|&input| app_of(&props(input)).map(|a| a.id) == Some(app_id))
        .filter_map(|input| {
            let corked = input.get("corked") == Some(&Value::Bool(true));
            number(input.get("index")).map(|index| (!corked, index))
        })
        .max()
        .map(|(_, index)| index)
}

/// A change `detect` reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Started {
        id: String,
        app: String,
    },
    Ended {
        id: String,
        app: String,
    },
    /// A process is using the microphone but matches no table entry (#257): `name` is its
    /// binary. Reported once per episode of use and never ended.
    Unrecognized {
        name: String,
    },
}

impl Event {
    /// The JSON line the app reads (same keys as the macOS helper).
    pub fn to_json(&self) -> Value {
        match self {
            Event::Started { id, app } => {
                json!({ "event": "call_started", "bundle_id": id, "app": app })
            }
            Event::Ended { id, app } => {
                json!({ "event": "call_ended", "bundle_id": id, "app": app })
            }
            Event::Unrecognized { name } => {
                json!({ "event": "unrecognized_app", "bundle_id": name })
            }
        }
    }
}

/// Turns polls of the apps in a call into started / ended events. A call ends only after
/// `misses_to_end` polls in a row without the app recording, so a short mute or a device
/// switch does not end it.
pub struct Detector {
    misses_to_end: u32,
    /// App id to (hive app name, polls missed so far).
    active: BTreeMap<String, (String, u32)>,
}

impl Detector {
    pub fn new(misses_to_end: u32) -> Detector {
        Detector {
            misses_to_end: misses_to_end.max(1),
            active: BTreeMap::new(),
        }
    }

    pub fn step(&mut self, now: &BTreeMap<String, String>) -> Vec<Event> {
        let mut events = Vec::new();
        let mut ended = Vec::new();
        for (id, (_, misses)) in self.active.iter_mut() {
            if now.contains_key(id) {
                *misses = 0;
            } else {
                *misses += 1;
                if *misses >= self.misses_to_end {
                    ended.push(id.clone());
                }
            }
        }
        for id in ended {
            if let Some((app, _)) = self.active.remove(&id) {
                events.push(Event::Ended { id, app });
            }
        }
        for (id, app) in now {
            if let Entry::Vacant(slot) = self.active.entry(id.clone()) {
                slot.insert((app.clone(), 0));
                events.push(Event::Started {
                    id: id.clone(),
                    app: app.clone(),
                });
            }
        }
        events
    }
}

/// Reports microphone-using binaries that match no table entry (#257): one report per binary
/// per episode of microphone use, with the same two-poll grace as call detection, so a short
/// mute does not re-report.
pub struct Unrecognized {
    misses_to_end: u32,
    /// Binary name to polls missed so far.
    seen: BTreeMap<String, u32>,
}

impl Unrecognized {
    pub fn new(misses_to_end: u32) -> Unrecognized {
        Unrecognized {
            misses_to_end: misses_to_end.max(1),
            seen: BTreeMap::new(),
        }
    }

    /// The events to report this poll: each binary in `now` that was not reported yet (a
    /// binary stays reported until `misses_to_end` polls in a row without it).
    pub fn step(&mut self, now: &BTreeSet<String>) -> Vec<Event> {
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
                reports.push(Event::Unrecognized { name: name.clone() });
            }
        }
        reports
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A trimmed `pw-dump` snapshot: a Chrome call (one idle and one playing output stream, a
    /// recording stream), Zoom open but quiet, a sink, a link, the helper's own recorder, and
    /// a node without props.
    const DUMP: &str = r#"[
      {"id": 30, "type": "PipeWire:Interface:Node", "info": {"state": "running",
        "props": {"media.class": "Audio/Sink", "object.serial": 30, "node.name": "alsa_output"}}},
      {"id": 61, "type": "PipeWire:Interface:Node", "info": {"state": "idle",
        "props": {"media.class": "Stream/Output/Audio", "object.serial": 90,
                  "application.process.binary": "chrome", "application.name": "Google Chrome"}}},
      {"id": 62, "type": "PipeWire:Interface:Node", "info": {"state": "running",
        "props": {"media.class": "Stream/Output/Audio", "object.serial": "105",
                  "application.process.binary": "chrome"}}},
      {"id": 63, "type": "PipeWire:Interface:Node", "info": {"state": "running",
        "props": {"media.class": "Stream/Input/Audio", "object.serial": 106,
                  "application.process.binary": "chrome"}}},
      {"id": 70, "type": "PipeWire:Interface:Node", "info": {"state": "suspended",
        "props": {"media.class": "Stream/Output/Audio", "object.serial": 120,
                  "application.name": "zoom"}}},
      {"id": 71, "type": "PipeWire:Interface:Node", "info": {"state": "running",
        "props": {"media.class": "Stream/Input/Audio", "object.serial": 121,
                  "application.process.binary": "pw-record"}}},
      {"id": 72, "type": "PipeWire:Interface:Link", "info": {"state": "active", "props": {}}},
      {"id": 73, "type": "PipeWire:Interface:Node", "info": {"state": "running"}},
      {"id": 74, "type": "PipeWire:Interface:Node"}
    ]"#;

    fn node(serial: u64, direction: Direction, app_id: &'static str, running: bool) -> StreamNode {
        StreamNode {
            serial,
            direction,
            app_id,
            running,
        }
    }

    #[test]
    fn pw_dump_keeps_meeting_app_streams_only() {
        let nodes = parse_pw_dump(DUMP);
        let expected = [
            StreamNode {
                serial: 90,
                direction: Direction::Output,
                app_id: "chrome",
                running: false,
            },
            StreamNode {
                serial: 105,
                direction: Direction::Output,
                app_id: "chrome",
                running: true,
            },
            StreamNode {
                serial: 106,
                direction: Direction::Input,
                app_id: "chrome",
                running: true,
            },
            StreamNode {
                serial: 120,
                direction: Direction::Output,
                app_id: "zoom",
                running: false,
            },
        ];
        assert_eq!(nodes, expected);
    }

    #[test]
    fn bad_dumps_give_no_nodes() {
        assert!(parse_pw_dump("").is_empty());
        assert!(parse_pw_dump("{}").is_empty());
        assert!(parse_pw_dump("[1, null, \"x\"]").is_empty());
    }

    #[test]
    fn a_serial_falls_back_to_the_id() {
        let dump = r#"[{"id": 9, "type": "PipeWire:Interface:Node", "info": {"state": "idle",
          "props": {"media.class": "Stream/Output/Audio",
                    "application.process.binary": "slack"}}}]"#;
        assert_eq!(parse_pw_dump(dump)[0].serial, 9);
    }

    #[test]
    fn calls_are_apps_recording_now() {
        let nodes = parse_pw_dump(DUMP);
        let in_call = apps_in_call(&nodes);
        let expected = BTreeMap::from([("chrome".to_string(), "browser".to_string())]);
        assert_eq!(in_call, expected);
        let with_streams: Vec<&str> = apps_with_streams(&nodes).into_iter().collect();
        assert_eq!(with_streams, ["chrome", "zoom"]);
        let idle_mic = [node(5, Direction::Input, "zoom", false)];
        assert!(apps_in_call(&idle_mic).is_empty());
    }

    #[test]
    fn the_playing_stream_is_captured_first() {
        let nodes = parse_pw_dump(DUMP);
        assert_eq!(best_output(&nodes, "chrome").map(|n| n.serial), Some(105));
        assert_eq!(best_output(&nodes, "zoom").map(|n| n.serial), Some(120));
        assert_eq!(best_output(&nodes, "slack"), None);
        let quiet = [
            node(3, Direction::Output, "zoom", false),
            node(8, Direction::Output, "zoom", false),
            node(9, Direction::Input, "zoom", true),
        ];
        assert_eq!(best_output(&quiet, "zoom").map(|n| n.serial), Some(8));
    }

    #[test]
    fn the_target_stays_until_it_goes_or_another_stream_plays() {
        let both_quiet = [
            node(3, Direction::Output, "zoom", false),
            node(8, Direction::Output, "zoom", false),
        ];
        assert_eq!(next_target(None, &both_quiet, "zoom"), Some(8));
        assert_eq!(next_target(Some(3), &both_quiet, "zoom"), Some(3));
        let other_plays = [
            node(3, Direction::Output, "zoom", false),
            node(8, Direction::Output, "zoom", true),
        ];
        assert_eq!(next_target(Some(3), &other_plays, "zoom"), Some(8));
        let current_plays = [
            node(3, Direction::Output, "zoom", true),
            node(8, Direction::Output, "zoom", true),
        ];
        assert_eq!(next_target(Some(3), &current_plays, "zoom"), Some(3));
        let gone = [node(8, Direction::Output, "zoom", false)];
        assert_eq!(next_target(Some(3), &gone, "zoom"), Some(8));
        assert_eq!(next_target(Some(3), &[], "zoom"), None);
        // A serial of another app or of a recording stream is not a target.
        let mixed = [
            node(3, Direction::Input, "zoom", true),
            node(4, Direction::Output, "slack", true),
        ];
        assert_eq!(next_target(Some(3), &mixed, "zoom"), None);
        assert_eq!(next_target(Some(4), &mixed, "zoom"), None);
    }

    #[test]
    fn fallback_only_when_pw_record_gives_nothing() {
        let early = Duration::from_secs(1);
        assert!(should_fall_back(0, early, true, false));
        assert!(!should_fall_back(0, early, false, true));
        assert!(should_fall_back(0, NO_DATA_GRACE, false, true));
        // A quiet stream gives no audio even when linked: wait for it.
        assert!(!should_fall_back(0, NO_DATA_GRACE * 10, false, false));
        // Audio arrived once: the backend works, later restarts stay on it.
        assert!(!should_fall_back(4, NO_DATA_GRACE, true, true));
    }

    #[test]
    fn sink_inputs_match_by_serial_then_by_app() {
        let pactl = r#"[
          {"index": 41, "corked": false, "properties": {"object.serial": "90",
            "application.process.binary": "chrome"}},
          {"index": 42, "corked": true, "properties": {"object.serial": "95",
            "application.process.binary": "chrome"}},
          {"index": 43, "corked": false, "properties": {"application.process.binary": "chrome"}},
          {"index": 50, "corked": false, "properties": {"application.process.binary": "slack"}}
        ]"#;
        assert_eq!(sink_input_index(pactl, 95, "chrome"), Some(42));
        assert_eq!(sink_input_index(pactl, 1, "chrome"), Some(43));
        assert_eq!(sink_input_index(pactl, 1, "slack"), Some(50));
        assert_eq!(sink_input_index(pactl, 1, "zoom"), None);
        assert_eq!(sink_input_index("Failed to connect", 90, "chrome"), None);
    }

    /// A trimmed `pw-dump` snapshot with a sound card, a Bluetooth headset, a null sink made
    /// with `pactl load-module module-null-sink`, a sink marked `node.virtual`, a microphone,
    /// an app stream and a sink without a name.
    const SINKS: &str = r#"[
      {"id": 40, "type": "PipeWire:Interface:Node", "info": {"state": "running",
        "props": {"media.class": "Audio/Sink", "node.name": "alsa_output.pci-0000_00_1f.3",
                  "node.description": "Built-in Audio Analog Stereo", "device.api": "alsa",
                  "device.id": 38, "factory.name": "api.alsa.pcm.sink"}}},
      {"id": 41, "type": "PipeWire:Interface:Node", "info": {"state": "suspended",
        "props": {"media.class": "Audio/Sink", "node.name": "bluez_output.AA_BB.1",
                  "node.description": "Headset", "device.api": "bluez5"}}},
      {"id": 42, "type": "PipeWire:Interface:Node", "info": {"state": "idle",
        "props": {"media.class": "Audio/Sink", "node.name": "betty",
                  "node.description": "", "factory.name": "support.null-audio-sink",
                  "device.api": "alsa"}}},
      {"id": 43, "type": "PipeWire:Interface:Node", "info": {"state": "idle",
        "props": {"media.class": "Audio/Sink", "node.name": "mic-feed",
                  "node.description": "Mic feed", "node.virtual": "true",
                  "device.api": "alsa", "device.id": 7}}},
      {"id": 44, "type": "PipeWire:Interface:Node", "info": {"state": "running",
        "props": {"media.class": "Audio/Source", "node.name": "alsa_input.pci",
                  "device.api": "alsa"}}},
      {"id": 45, "type": "PipeWire:Interface:Node", "info": {"state": "running",
        "props": {"media.class": "Stream/Output/Audio", "node.name": "zoom",
                  "application.process.binary": "zoom"}}},
      {"id": 46, "type": "PipeWire:Interface:Node", "info": {"state": "idle",
        "props": {"media.class": "Audio/Sink", "node.description": "No name"}}},
      {"id": 47, "type": "PipeWire:Interface:Link", "info": {"props": {}}}
    ]"#;

    fn sink(id: &str, name: &str, is_virtual: bool) -> Sink {
        Sink {
            id: id.into(),
            name: name.into(),
            is_virtual,
        }
    }

    #[test]
    fn outputs_are_the_named_sinks_with_a_virtual_hint() {
        let expected = [
            sink(
                "alsa_output.pci-0000_00_1f.3",
                "Built-in Audio Analog Stereo",
                false,
            ),
            sink("bluez_output.AA_BB.1", "Headset", false),
            sink("betty", "betty", true),
            sink("mic-feed", "Mic feed", true),
        ];
        assert_eq!(parse_sinks(SINKS), expected);
        assert!(parse_sinks("").is_empty());
        assert!(parse_sinks("{}").is_empty());
        // A sink with no device behind it (a loopback or combine sink) is virtual too.
        let loopback = r#"[{"id": 1, "type": "PipeWire:Interface:Node", "info": {"props":
          {"media.class": "Audio/Sink", "node.name": "loop", "node.description": "Loop"}}}]"#;
        assert_eq!(parse_sinks(loopback), [sink("loop", "Loop", true)]);
    }

    #[test]
    fn outputs_print_the_shared_json_shape() {
        let json = outputs_json(&[sink("betty", "Betty", true)]).to_string();
        assert_eq!(json, r#"[{"id":"betty","name":"Betty","virtual":true}]"#);
        assert_eq!(outputs_json(&[]).to_string(), "[]");
    }

    fn calls(entries: &[(&str, &str)]) -> BTreeMap<String, String> {
        entries
            .iter()
            .map(|(id, app)| (id.to_string(), app.to_string()))
            .collect()
    }

    fn started(id: &str, app: &str) -> Event {
        Event::Started {
            id: id.into(),
            app: app.into(),
        }
    }

    fn ended(id: &str, app: &str) -> Event {
        Event::Ended {
            id: id.into(),
            app: app.into(),
        }
    }

    #[test]
    fn detection_has_a_one_poll_grace() {
        let mut d = Detector::new(2);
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
        let events = d.step(&both);
        assert_eq!(
            events,
            [started("chrome", "browser"), started("slack", "slack")]
        );
        let chrome = calls(&[("chrome", "browser")]);
        assert_eq!(d.step(&chrome), [ended("slack", "slack")]);
    }

    #[test]
    fn events_are_the_macos_json_lines() {
        let line = started("zoom", "zoom").to_json().to_string();
        let expected = r#"{"app":"zoom","bundle_id":"zoom","event":"call_started"}"#;
        assert_eq!(line, expected);
        let line = ended("chrome", "browser").to_json();
        assert_eq!(line["event"], "call_ended");
        assert_eq!(line["bundle_id"], "chrome");
        let line = Event::Unrecognized {
            name: "skype".into(),
        }
        .to_json();
        assert_eq!(line["event"], "unrecognized_app");
        assert_eq!(line["bundle_id"], "skype");
    }

    #[test]
    fn unrecognized_recording_binaries_are_the_running_inputs_outside_the_table() {
        // #257: detection already observes which binaries record; the ones no table entry
        // matches are the drift signal. The helper's own recorders are excluded, so a
        // capture running beside the detector is not reported.
        let dump = r#"[
          {"id": 80, "type": "PipeWire:Interface:Node", "info": {"state": "running",
            "props": {"media.class": "Stream/Input/Audio", "object.serial": 130,
                      "application.process.binary": "skype"}}},
          {"id": 81, "type": "PipeWire:Interface:Node", "info": {"state": "running",
            "props": {"media.class": "Stream/Input/Audio", "object.serial": 131,
                      "application.process.binary": "chrome"}}},
          {"id": 82, "type": "PipeWire:Interface:Node", "info": {"state": "idle",
            "props": {"media.class": "Stream/Input/Audio", "object.serial": 132,
                      "application.process.binary": "skype"}}},
          {"id": 83, "type": "PipeWire:Interface:Node", "info": {"state": "running",
            "props": {"media.class": "Stream/Input/Audio", "object.serial": 133,
                      "application.process.binary": "pw-record"}}},
          {"id": 84, "type": "PipeWire:Interface:Node", "info": {"state": "running",
            "props": {"media.class": "Stream/Input/Audio", "object.serial": 134,
                      "application.process.binary": "parec"}}},
          {"id": 85, "type": "PipeWire:Interface:Node", "info": {"state": "running",
            "props": {"media.class": "Stream/Input/Audio", "object.serial": 135,
                      "application.process.binary": "some-helper",
                      "application.name": "Quorum Companion"}}},
          {"id": 86, "type": "PipeWire:Interface:Node", "info": {"state": "running",
            "props": {"media.class": "Stream/Output/Audio", "object.serial": 136,
                      "application.process.binary": "skype"}}}
        ]"#;
        let expected = BTreeSet::from(["skype".to_string()]);
        assert_eq!(unrecognized_inputs(dump), expected);
        assert!(unrecognized_inputs("").is_empty());
        assert!(unrecognized_inputs("not json").is_empty());
    }

    #[test]
    fn unrecognized_binaries_are_reported_once_per_episode() {
        let mut u = Unrecognized::new(2);
        let skype = BTreeSet::from(["skype".to_string()]);
        let none = BTreeSet::new();
        assert_eq!(
            u.step(&skype),
            vec![Event::Unrecognized {
                name: "skype".into()
            }]
        );
        // Still recording: no re-report.
        assert!(u.step(&skype).is_empty());
        // One poll without the microphone (a mute) is not a new episode.
        assert!(u.step(&none).is_empty());
        assert!(u.step(&skype).is_empty());
        // Two polls without it end the episode, so the next use reports again.
        assert!(u.step(&none).is_empty());
        assert!(u.step(&none).is_empty());
        assert_eq!(
            u.step(&skype),
            vec![Event::Unrecognized {
                name: "skype".into()
            }]
        );
        // A second unrecognized binary alongside is its own report.
        let both = BTreeSet::from(["skype".to_string(), "discord".to_string()]);
        assert_eq!(
            u.step(&both),
            vec![Event::Unrecognized {
                name: "discord".into()
            }]
        );
    }
}
