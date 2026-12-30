// The platform-independent logic of the macOS capture helper (quorum-capture), kept apart from
// main.swift so it compiles and is tested without Core Audio, ScreenCaptureKit or AVFoundation:
// the meeting-app table, the command line, the frame header, call detection's two-poll grace,
// the dropped-buffer log, the play WAV parser and the small rules the device and
// voice-processing code apply. It needs only Foundation. scripts/test-macos-core.sh builds it
// with capture/macos/tests/main.swift and runs the tests; CI runs that on every pull request
// (ci.yml, macos job). This file plays the role capture/common plays for the two Rust helpers.

import Foundation

// MARK: - Meeting apps

/// Meeting apps the companion offers to listen to: a process bundle id prefix (helper processes
/// such as "com.google.Chrome.helper" match their app), the app bundle id to capture, and the
/// name hive records. Order matters: the first matching prefix wins.
let meetingApps: [(prefix: String, bundle: String, app: String)] = [
    ("us.zoom.", "us.zoom.xos", "zoom"),
    ("com.microsoft.teams2", "com.microsoft.teams2", "teams"),
    ("com.microsoft.teams", "com.microsoft.teams", "teams"),
    ("com.tinyspeck.slackmacgap", "com.tinyspeck.slackmacgap", "slack"),
    ("Cisco-Systems.Spark", "Cisco-Systems.Spark", "webex"),
    ("com.cisco.webexmeetingsapp", "com.cisco.webexmeetingsapp", "webex"),
    ("com.google.Chrome", "com.google.Chrome", "browser"),
    ("com.microsoft.edgemac", "com.microsoft.edgemac", "browser"),
    ("company.thebrowser.Browser", "company.thebrowser.Browser", "browser"),
    ("com.apple.Safari", "com.apple.Safari", "browser"),
    ("com.apple.WebKit", "com.apple.Safari", "browser"),
]

/// The app to capture for a process bundle id, or nil when it is not a meeting app.
func appBundle(for bundle: String) -> (bundle: String, app: String)? {
    for entry in meetingApps where bundle.hasPrefix(entry.prefix) {
        return (entry.bundle, entry.app)
    }
    return nil
}

// MARK: - Command line

/// What the helper was asked to do. nil from parseCommand means a usage error (exit 64).
enum Command: Equatable {
    case detect
    case list
    case capture(bundle: String)
    case outputs
    case play(uid: String)
}

let usage = "usage: quorum-capture detect | list | capture <bundle-id> | outputs | play <device-uid>"

/// Parses CommandLine.arguments (the program name first).
func parseCommand(_ args: [String]) -> Command? {
    switch args.count > 1 ? args[1] : "" {
    case "detect":
        return .detect
    case "list":
        return .list
    case "capture" where args.count > 2:
        return .capture(bundle: args[2])
    case "outputs":
        return .outputs
    case "play" where args.count > 2:
        return .play(uid: args[2])
    default:
        return nil
    }
}

// MARK: - Frames

let channelCall: UInt8 = 0
let channelMic: UInt8 = 1

/// The 5-byte header of one frame on stdout: 1 byte channel (0 = call, 1 = mic), then the PCM
/// length as 4 bytes little-endian. The host's reader is src-tauri/src/audio.rs.
func frameHeader(channel: UInt8, length: Int) -> Data {
    var header = Data([channel])
    var le = UInt32(length).littleEndian
    header.append(Data(bytes: &le, count: MemoryLayout<UInt32>.size))
    return header
}

/// Frame capacity for converting `frames` input frames at `inputRate` Hz to `outputRate` Hz,
/// with headroom for the converter's own buffering.
func resampledCapacity(frames: UInt32, inputRate: Double, outputRate: Double) -> UInt32 {
    UInt32(Double(frames) * (outputRate / inputRate)) + 64
}

// MARK: - Call detection

/// One line detect writes on stdout.
struct DetectEvent: Equatable {
    let event: String
    let bundle: String
    let app: String?

    var json: [String: Any] {
        var object: [String: Any] = ["event": event, "bundle_id": bundle]
        if let app { object["app"] = app }
        return object
    }
}

/// detect's state between polls. A call ends after two polls without microphone use, so a short
/// mute or device switch does not end it. Each unrecognized microphone user (#257) is reported
/// once per episode of use, with the same two polls of grace before a re-report.
struct CallTracker {
    static let missesToEnd = 2
    private var active: [String: (app: String, misses: Int)] = [:]
    private var unrecognized: [String: Int] = [:]

    /// One poll: `inCall` maps the app bundle ids of meeting apps using the microphone to their
    /// app names, `stray` holds the bundle ids of other processes using it. Returns the events to
    /// emit, in a stable order: ends, then starts, then unrecognized apps, each sorted by bundle
    /// id — the order `Detector::step` states for the shared rule (capture/common/src/detect.rs),
    /// kept in step by scripts/ci/macos_shared_rules.test.js.
    mutating func poll(inCall now: [String: String], stray: Set<String>) -> [DetectEvent] {
        var events: [DetectEvent] = []
        for bundle in active.keys.sorted() {
            guard let state = active[bundle] else { continue }
            if now[bundle] != nil {
                active[bundle] = (state.app, 0)
            } else if state.misses + 1 >= Self.missesToEnd {
                active[bundle] = nil
                events.append(DetectEvent(event: "call_ended", bundle: bundle, app: state.app))
            } else {
                active[bundle] = (state.app, state.misses + 1)
            }
        }
        for bundle in now.keys.sorted() where active[bundle] == nil {
            events.append(DetectEvent(event: "call_started", bundle: bundle, app: now[bundle]))
        }
        for (bundle, app) in now where active[bundle] == nil {
            active[bundle] = (app, 0)
        }
        for bundle in stray.sorted() where unrecognized[bundle] == nil {
            events.append(DetectEvent(event: "unrecognized_app", bundle: bundle, app: nil))
        }
        var kept: [String: Int] = [:]
        for (bundle, misses) in unrecognized {
            if stray.contains(bundle) {
                kept[bundle] = 0
            } else if misses + 1 < Self.missesToEnd {
                kept[bundle] = misses + 1
            }
        }
        for bundle in stray where kept[bundle] == nil {
            kept[bundle] = 0
        }
        unrecognized = kept
        return events
    }
}

// MARK: - Settings and device hints

/// Whether an environment value turns a flag on: 1, true, yes or on, read the way the app reads
/// `QUORUM_BARGE_IN`. Anything else, or no value, is off.
func flagIsOn(_ value: String?) -> Bool {
    guard let value = value?.trimmingCharacters(in: .whitespaces).lowercased() else { return false }
    return ["1", "true", "yes", "on"].contains(value)
}

/// Name fragments of virtual audio devices people install to route audio into a meeting app.
/// Only a hint to sort and label the picker: the person may pick any device.
let virtualDeviceHints = ["blackhole", "loopback", "soundflower", "vb-cable", "vb-audio", "cable input", "virtual"]

/// Whether a device name looks like a virtual device (the name half of isVirtualDevice).
func nameLooksVirtual(_ name: String) -> Bool {
    let lower = name.lowercased()
    return virtualDeviceHints.contains { lower.contains($0) }
}

// MARK: - Dropped buffers

/// Coalesces the log lines for audio buffers the helper could not convert (#556), the way the
/// Linux helper's `MicRestarts` coalesces microphone restarts (#530). The first drop of a channel
/// and step is logged with the reason; the repeats are counted and summarized every
/// `summaryEvery` drops, so a persistent failure cannot flood the host's bounded diagnostics log.
struct DropLog {
    static let summaryEvery = 500
    private var counts: [String: Int] = [:]

    /// Notes one dropped buffer; the line to log, if any.
    mutating func note(channel: String, step: String, reason: String) -> String? {
        let key = channel + "/" + step
        let count = (counts[key] ?? 0) + 1
        counts[key] = count
        if count == 1 {
            return "dropping \(channel) audio: \(step) failed: \(reason)"
        }
        if (count - 1) % DropLog.summaryEvery == 0 {
            return "dropped \(count) \(channel) audio buffers so far (\(step) failed)"
        }
        return nil
    }
}

// MARK: - Play WAV

/// The only WAV format play accepts: what Quorum sends in speech.audio.
let playSampleRate: UInt32 = 24000

struct WAVError: Error {
    let reason: String
}

/// Parses a RIFF/WAVE file holding PCM, 16-bit, mono, 24 kHz and returns its samples.
/// A data chunk whose size is unset (0 or 0xFFFFFFFF) or runs past the end (a streamed WAV) is
/// read to the end of the input.
/// The reference rule is `parse_play_wav` in capture/common (src/lib.rs), shared by the Linux and
/// Windows helpers; keep this function in step with it.
func parseWAV(_ data: Data) throws -> [Int16] {
    let bytes = [UInt8](data)
    func u16(_ at: Int) -> UInt16 { UInt16(bytes[at]) | UInt16(bytes[at + 1]) << 8 }
    func u32(_ at: Int) -> UInt32 { UInt32(u16(at)) | UInt32(u16(at + 2)) << 16 }
    func tag(_ at: Int) -> String { String(decoding: bytes[at..<at + 4], as: UTF8.self) }
    guard bytes.count >= 12, tag(0) == "RIFF", tag(8) == "WAVE" else {
        throw WAVError(reason: "not a RIFF/WAVE file")
    }
    var offset = 12
    var sawFormat = false
    while offset + 8 <= bytes.count {
        let id = tag(offset)
        let size = Int(u32(offset + 4))
        let body = offset + 8
        if id == "fmt " {
            guard size >= 16, body + 16 <= bytes.count else { throw WAVError(reason: "truncated fmt chunk") }
            let format = u16(body)
            let channels = u16(body + 2)
            let rate = u32(body + 4)
            let bits = u16(body + 14)
            guard format == 1 else { throw WAVError(reason: "WAV is not PCM (format \(format))") }
            guard channels == 1 else { throw WAVError(reason: "WAV has \(channels) channels, need mono") }
            guard rate == playSampleRate else { throw WAVError(reason: "WAV is \(rate) Hz, need \(playSampleRate) Hz") }
            guard bits == 16 else { throw WAVError(reason: "WAV is \(bits)-bit, need 16-bit") }
            sawFormat = true
        } else if id == "data" {
            guard sawFormat else { throw WAVError(reason: "WAV data chunk before fmt chunk") }
            // Streamed WAVs may leave the size unset (0 or 0xFFFFFFFF): read to the end of the
            // input, as capture/common parse_play_wav does.
            let sizeUnset = size == 0 || size == 0xFFFF_FFFF
            let end = sizeUnset ? bytes.count : min(body + size, bytes.count)
            let count = (end - body) / 2
            guard count > 0 else { throw WAVError(reason: "WAV has no samples") }
            var samples = [Int16](repeating: 0, count: count)
            for i in 0..<count {
                samples[i] = Int16(bitPattern: u16(body + 2 * i))
            }
            return samples
        }
        // Chunks are padded to an even size.
        offset = body + size + (size & 1)
    }
    throw WAVError(reason: sawFormat ? "WAV has no data chunk" : "WAV has no fmt chunk")
}
