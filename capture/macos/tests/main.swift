// Tests of capture/macos/core.swift, the platform-independent half of the macOS capture helper.
// Built with core.swift into one executable by scripts/test-macos-core.sh (no Xcode project, no
// XCTest, so it runs with the Command Line Tools alone); exits 1 if any check fails.

import Foundation

var failures = 0
var checks = 0

func check(_ condition: @autoclosure () -> Bool, _ message: String, line: Int = #line) {
    checks += 1
    if !condition() {
        failures += 1
        print("FAIL (tests/main.swift:\(line)): \(message)")
    }
}

func test(_ name: String, _ body: () -> Void) {
    let before = failures
    body()
    print("\(failures == before ? "ok  " : "FAIL") \(name)")
}

// MARK: - Meeting apps

test("appBundle maps meeting-app processes to the app to capture") {
    check(appBundle(for: "us.zoom.xos")! == ("us.zoom.xos", "zoom"), "Zoom itself")
    check(appBundle(for: "us.zoom.CptHost")! == ("us.zoom.xos", "zoom"), "a Zoom helper process captures Zoom")
    check(appBundle(for: "com.google.Chrome.helper")! == ("com.google.Chrome", "browser"), "a Chrome helper captures Chrome")
    check(appBundle(for: "com.apple.WebKit.GPU")! == ("com.apple.Safari", "browser"), "WebKit's GPU process captures Safari")
    check(appBundle(for: "com.tinyspeck.slackmacgap")! == ("com.tinyspeck.slackmacgap", "slack"), "Slack")
}

test("appBundle: the first matching prefix wins, so new Teams is not taken for classic Teams") {
    check(appBundle(for: "com.microsoft.teams2")!.bundle == "com.microsoft.teams2", "new Teams")
    check(appBundle(for: "com.microsoft.teams")!.bundle == "com.microsoft.teams", "classic Teams")
}

test("appBundle refuses everything outside the table") {
    check(appBundle(for: "com.apple.FaceTime") == nil, "FaceTime is not in the table")
    check(appBundle(for: "") == nil, "an empty bundle id")
    check(appBundle(for: "zoom") == nil, "a name, not a bundle id")
    check(appBundle(for: "US.ZOOM.XOS") == nil, "bundle ids match case-sensitively")
}

test("every table entry captures an app its own prefix matches") {
    for entry in meetingApps {
        check(!entry.prefix.isEmpty && !entry.app.isEmpty, "\(entry.bundle) has an empty prefix or app name")
        check(appBundle(for: entry.bundle) != nil, "\(entry.bundle) is not itself recognized")
    }
}

// MARK: - Command line

test("parseCommand reads every subcommand") {
    check(parseCommand(["quorum-capture", "detect"]) == .detect, "detect")
    check(parseCommand(["quorum-capture", "list"]) == .list, "list")
    check(parseCommand(["quorum-capture", "capture", "us.zoom.xos"]) == .capture(bundle: "us.zoom.xos"), "capture")
    check(parseCommand(["quorum-capture", "outputs"]) == .outputs, "outputs")
    check(parseCommand(["quorum-capture", "play", "BlackHole2ch_UID"]) == .play(uid: "BlackHole2ch_UID"), "play")
}

test("parseCommand: a missing argument or an unknown subcommand is a usage error") {
    check(parseCommand(["quorum-capture"]) == nil, "no subcommand")
    check(parseCommand([]) == nil, "no arguments at all")
    check(parseCommand(["quorum-capture", "capture"]) == nil, "capture without a bundle id")
    check(parseCommand(["quorum-capture", "play"]) == nil, "play without a device")
    check(parseCommand(["quorum-capture", "record"]) == nil, "unknown subcommand")
    check(parseCommand(["quorum-capture", "DETECT"]) == nil, "subcommands are case-sensitive")
}

// MARK: - Frames

test("frameHeader is the channel byte then the length, 4 bytes little-endian") {
    check([UInt8](frameHeader(channel: channelCall, length: 640)) == [0, 0x80, 0x02, 0, 0], "call, 640 bytes")
    check([UInt8](frameHeader(channel: channelMic, length: 0x0102_0304)) == [1, 4, 3, 2, 1], "mic, byte order")
    check(frameHeader(channel: channelMic, length: 2).count == 5, "header is 5 bytes")
}

test("resampledCapacity covers the converted frames with headroom") {
    check(resampledCapacity(frames: 4800, inputRate: 48000, outputRate: 16000) == 1600 + 64, "48 kHz to 16 kHz")
    check(resampledCapacity(frames: 441, inputRate: 44100, outputRate: 16000) == 160 + 64, "44.1 kHz to 16 kHz")
    check(resampledCapacity(frames: 0, inputRate: 48000, outputRate: 16000) == 64, "empty input")
}

// MARK: - Call detection

test("a call starts on the first poll with microphone use") {
    var tracker = CallTracker()
    let events = tracker.poll(inCall: ["us.zoom.xos": "zoom"], stray: [])
    check(events == [DetectEvent(event: "call_started", bundle: "us.zoom.xos", app: "zoom")], "one call_started: \(events)")
    check(tracker.poll(inCall: ["us.zoom.xos": "zoom"], stray: []).isEmpty, "no repeat while the call goes on")
}

test("a call ends only after two polls without microphone use") {
    var tracker = CallTracker()
    _ = tracker.poll(inCall: ["us.zoom.xos": "zoom"], stray: [])
    check(tracker.poll(inCall: [:], stray: []).isEmpty, "one missed poll (a mute, a device switch) does not end it")
    let events = tracker.poll(inCall: [:], stray: [])
    check(events == [DetectEvent(event: "call_ended", bundle: "us.zoom.xos", app: "zoom")], "the second miss ends it: \(events)")
    check(tracker.poll(inCall: [:], stray: []).isEmpty, "nothing more once ended")
}

test("microphone use within the grace resets it") {
    var tracker = CallTracker()
    _ = tracker.poll(inCall: ["us.zoom.xos": "zoom"], stray: [])
    check(tracker.poll(inCall: [:], stray: []).isEmpty, "miss 1")
    check(tracker.poll(inCall: ["us.zoom.xos": "zoom"], stray: []).isEmpty, "back in use: no second call_started")
    check(tracker.poll(inCall: [:], stray: []).isEmpty, "miss 1 again: the earlier miss was forgotten")
    check(tracker.poll(inCall: [:], stray: []).count == 1, "miss 2 ends it")
}

test("a call that ends and comes back is a new call") {
    var tracker = CallTracker()
    _ = tracker.poll(inCall: ["com.tinyspeck.slackmacgap": "slack"], stray: [])
    _ = tracker.poll(inCall: [:], stray: [])
    _ = tracker.poll(inCall: [:], stray: [])
    let events = tracker.poll(inCall: ["com.tinyspeck.slackmacgap": "slack"], stray: [])
    check(events.map(\.event) == ["call_started"], "started again: \(events)")
}

test("two apps are tracked apart, and events come in a stable order") {
    var tracker = CallTracker()
    let started = tracker.poll(inCall: ["us.zoom.xos": "zoom", "com.google.Chrome": "browser"], stray: [])
    check(started.map(\.bundle) == ["com.google.Chrome", "us.zoom.xos"], "starts sorted by bundle id: \(started)")
    check(tracker.poll(inCall: ["com.google.Chrome": "browser"], stray: []).isEmpty, "Zoom miss 1")
    let ended = tracker.poll(inCall: ["com.google.Chrome": "browser"], stray: [])
    check(ended == [DetectEvent(event: "call_ended", bundle: "us.zoom.xos", app: "zoom")], "only Zoom ends: \(ended)")
}

test("a poll's ended calls come before its started ones, as in capture/common") {
    var tracker = CallTracker()
    _ = tracker.poll(inCall: ["us.zoom.xos": "zoom"], stray: [])
    _ = tracker.poll(inCall: [:], stray: [])
    let events = tracker.poll(inCall: ["com.tinyspeck.slackmacgap": "slack"], stray: [])
    check(events == [
        DetectEvent(event: "call_ended", bundle: "us.zoom.xos", app: "zoom"),
        DetectEvent(event: "call_started", bundle: "com.tinyspeck.slackmacgap", app: "slack"),
    ], "ended, then started: \(events)")
}

test("an unrecognized microphone user is reported once per episode of use (#257)") {
    var tracker = CallTracker()
    let first = tracker.poll(inCall: [:], stray: ["com.example.recorder"])
    check(first == [DetectEvent(event: "unrecognized_app", bundle: "com.example.recorder", app: nil)], "reported: \(first)")
    check(tracker.poll(inCall: [:], stray: ["com.example.recorder"]).isEmpty, "not again while in use")
    check(tracker.poll(inCall: [:], stray: []).isEmpty, "miss 1")
    check(tracker.poll(inCall: [:], stray: ["com.example.recorder"]).isEmpty, "back within the grace: not re-reported")
    _ = tracker.poll(inCall: [:], stray: [])
    _ = tracker.poll(inCall: [:], stray: [])
    check(tracker.poll(inCall: [:], stray: ["com.example.recorder"]).count == 1, "a new episode is reported again")
}

test("detect's JSON lines carry the fields the app reads") {
    let started = DetectEvent(event: "call_started", bundle: "us.zoom.xos", app: "zoom").json
    check(started["event"] as? String == "call_started", "event")
    check(started["bundle_id"] as? String == "us.zoom.xos", "bundle_id")
    check(started["app"] as? String == "zoom", "app")
    let stray = DetectEvent(event: "unrecognized_app", bundle: "com.example.recorder", app: nil).json
    check(stray.count == 2 && stray["app"] == nil, "unrecognized_app has no app field: \(stray)")
    check(JSONSerialization.isValidJSONObject(started) && JSONSerialization.isValidJSONObject(stray), "valid JSON")
}

// MARK: - Settings and device hints

test("flagIsOn reads 1, true, yes and on, case and spaces ignored") {
    for on in ["1", "true", "TRUE", "Yes", "on", " on "] {
        check(flagIsOn(on), "\"\(on)\" is on")
    }
    for off in [nil, "", "0", "false", "off", "no", "enabled", "2"] as [String?] {
        check(!flagIsOn(off), "\"\(off ?? "nil")\" is off")
    }
}

test("nameLooksVirtual spots the usual virtual devices") {
    for name in ["BlackHole 2ch", "Loopback Audio", "VB-Cable", "CABLE Input (VB-Audio Virtual Cable)", "Soundflower (2ch)"] {
        check(nameLooksVirtual(name), "\(name) looks virtual")
    }
    for name in ["MacBook Pro Speakers", "External Headphones", "AirPods Pro"] {
        check(!nameLooksVirtual(name), "\(name) does not look virtual")
    }
}

// MARK: - Play WAV (the same rules as parse_play_wav in capture/common)

func le16(_ v: UInt16) -> [UInt8] { [UInt8(v & 0xFF), UInt8(v >> 8)] }
func le32(_ v: UInt32) -> [UInt8] { le16(UInt16(v & 0xFFFF)) + le16(UInt16(v >> 16)) }

func wav(format: UInt16 = 1, channels: UInt16 = 1, rate: UInt32 = 24000, bits: UInt16 = 16,
         samples: [Int16] = [0, 1000, -1000, 32767], dataSize: UInt32? = nil,
         extraChunk: Bool = false, dataFirst: Bool = false) -> Data {
    let byteRate: UInt32 = rate * UInt32(channels) * UInt32(bits / 8)
    let blockAlign: UInt16 = channels * bits / 8
    var fmt: [UInt8] = Array("fmt ".utf8)
    for part in [le32(16), le16(format), le16(channels), le32(rate), le32(byteRate), le16(blockAlign), le16(bits)] {
        fmt += part
    }
    let pcm: [UInt8] = samples.flatMap { le16(UInt16(bitPattern: $0)) }
    var data: [UInt8] = Array("data".utf8)
    data += le32(dataSize ?? UInt32(pcm.count))
    data += pcm
    // An odd-sized chunk is padded to an even size.
    var extra: [UInt8] = []
    if extraChunk {
        extra = Array("LIST".utf8)
        extra += le32(3)
        extra += [1, 2, 3, 0]
    }
    let body: [UInt8] = dataFirst ? data + fmt : fmt + extra + data
    return riff(body)
}

/// A RIFF/WAVE file around the given chunks.
func riff(_ chunks: [UInt8]) -> Data {
    var file: [UInt8] = Array("RIFF".utf8)
    file += le32(UInt32(4 + chunks.count))
    file += Array("WAVE".utf8)
    file += chunks
    return Data(file)
}

func wavError(_ data: Data) -> String? {
    do {
        _ = try parseWAV(data)
        return nil
    } catch let error as WAVError {
        return error.reason
    } catch {
        return "\(error)"
    }
}

test("parseWAV accepts what Quorum sends: PCM, 16-bit, mono, 24 kHz") {
    check((try? parseWAV(wav())) == [0, 1000, -1000, 32767], "samples read back")
    check((try? parseWAV(wav(extraChunk: true))) == [0, 1000, -1000, 32767], "an odd-sized chunk before data is skipped")
}

test("parseWAV reads a streamed WAV with an unset or overlong data size to the end") {
    check((try? parseWAV(wav(dataSize: 0))) == [0, 1000, -1000, 32767], "size 0")
    check((try? parseWAV(wav(dataSize: 0xFFFF_FFFF))) == [0, 1000, -1000, 32767], "size 0xFFFFFFFF")
    check((try? parseWAV(wav(dataSize: 1000))) == [0, 1000, -1000, 32767], "size past the end")
}

test("parseWAV refuses every other WAV with a reason") {
    check(wavError(Data("not a wav at all".utf8)) == "not a RIFF/WAVE file", "not RIFF")
    check(wavError(Data()) == "not a RIFF/WAVE file", "empty input")
    check(wavError(wav(format: 3)) != nil, "float WAV")
    check(wavError(wav(channels: 2)) != nil, "stereo")
    check(wavError(wav(rate: 16000)) != nil, "16 kHz")
    check(wavError(wav(bits: 8)) != nil, "8-bit")
    check(wavError(wav(samples: [])) == "WAV has no samples", "no samples")
    check(wavError(wav(dataFirst: true)) == "WAV data chunk before fmt chunk", "data before fmt")
    check(wavError(riff([])) == "WAV has no fmt chunk", "no chunks")
    var truncated: [UInt8] = Array("fmt ".utf8)
    truncated += le32(16)
    truncated += [1, 0]
    check(wavError(riff(truncated)) == "truncated fmt chunk", "truncated fmt")
}

// MARK: - Dropped buffers

test("DropLog logs the first drop with its reason, counts the repeats and summarizes them (#556)") {
    var drops = DropLog()
    let first = drops.note(channel: "call", step: "resample", reason: "bad format")
    check(first == "dropping call audio: resample failed: bad format", "the first drop is logged with the reason")
    check(drops.note(channel: "call", step: "resample", reason: "bad format") == nil, "a repeat is counted, not logged")
    check(drops.note(channel: "mic", step: "resample", reason: "x") != nil, "another channel logs its own first drop")
    check(drops.note(channel: "call", step: "sample buffer", reason: "y") != nil, "another step logs its own first drop")
    var summary: String?
    for _ in 0..<DropLog.summaryEvery - 1 {
        if let line = drops.note(channel: "call", step: "resample", reason: "bad format") { summary = line }
    }
    check(summary == "dropped \(DropLog.summaryEvery + 1) call audio buffers so far (resample failed)", "a summary every summaryEvery repeats")
}

print("\(checks - failures)/\(checks) checks passed")
exit(failures == 0 ? 0 : 1)
