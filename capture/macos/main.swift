// quorum-capture: the macOS capture module of the Quorum companion.
//
// The Tauri app runs this helper as a child process. It never talks to the
// network; it only reads audio on this Mac and writes to stdout.
//
//   quorum-capture detect          JSON lines on stdout when a meeting app starts or stops using
//                                  the microphone (Core Audio process objects, macOS 14.2+). A
//                                  process using the microphone that matches no table entry is
//                                  reported once per use as {"event": "unrecognized_app",
//                                  "bundle_id": ...} (#257): the app records it as one line in
//                                  the local diagnostics log, the project's only signal that a
//                                  vendor renamed a bundle id.
//   quorum-capture list            One JSON array of the meeting apps that are running.
//   quorum-capture capture <bundle-id>
//                                  Captures that app's audio (ScreenCaptureKit, no virtual driver)
//                                  and the microphone (AVAudioEngine) as 16 kHz mono s16le PCM.
//                                  Frames on stdout: 1 byte channel (0 = call, 1 = mic),
//                                  4 bytes little-endian length, then the PCM bytes.
//   quorum-capture outputs         One JSON array of the audio output devices,
//                                  [{"id": <Core Audio device UID>, "name": ..., "virtual": bool}].
//   quorum-capture play <device-uid>
//                                  Reads one WAV (RIFF, PCM, 16-bit, mono, 24 kHz) from stdin until
//                                  EOF and plays it on that output device only, then exits 0 once
//                                  the last sample was rendered. Never falls back to the default
//                                  output. Exits 2 when the device is missing, 65 when the WAV is
//                                  unreadable and 3 on a playback error, with one line on stderr.
//
// detect and capture exit when their stdin closes, so they never outlive the app. Logs go to stderr.
// With QUORUM_VOICE_PROCESSING set (1, true, yes or on), capture also enables AVAudioEngine voice
// processing on the microphone input — the #201 experiment alongside the companion's own duplicate
// suppression. Off unless set; a refusal to enable it is logged and capture continues unchanged.
//
// The platform-independent logic (the meeting-app table, the command line, the frame header, the
// two-poll grace, the dropped-buffer log, the WAV parser) lives in core.swift, which is compiled
// with this file and has its own tests (capture/macos/tests, run by scripts/test-macos-core.sh).

import AudioToolbox
import AVFoundation
import CoreAudio
import Foundation
import ScreenCaptureKit

func log(_ message: String) {
    FileHandle.standardError.write(Data(("quorum-capture: " + message + "\n").utf8))
}

let outputQueue = DispatchQueue(label: "quorum-capture.stdout")

func emitJSON(_ object: [String: Any]) {
    guard let data = try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys]) else { return }
    outputQueue.sync {
        FileHandle.standardOutput.write(data)
        FileHandle.standardOutput.write(Data("\n".utf8))
    }
}

/// Exits when the parent closes stdin (or dies), so the helper never keeps capturing alone.
func exitWhenStdinCloses() {
    Thread.detachNewThread {
        while true {
            let data = FileHandle.standardInput.availableData
            if data.isEmpty { exit(0) }
        }
    }
}

// MARK: - Core Audio process objects (detection)

func propertyAddress(_ selector: AudioObjectPropertySelector) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress(mSelector: selector, mScope: kAudioObjectPropertyScopeGlobal, mElement: kAudioObjectPropertyElementMain)
}

func processObjects() -> [AudioObjectID] {
    var address = propertyAddress(kAudioHardwarePropertyProcessObjectList)
    var size: UInt32 = 0
    let system = AudioObjectID(kAudioObjectSystemObject)
    guard AudioObjectGetPropertyDataSize(system, &address, 0, nil, &size) == noErr, size > 0 else { return [] }
    var ids = [AudioObjectID](repeating: 0, count: Int(size) / MemoryLayout<AudioObjectID>.size)
    guard AudioObjectGetPropertyData(system, &address, 0, nil, &size, &ids) == noErr else { return [] }
    return ids
}

func bundleID(of process: AudioObjectID) -> String? {
    var address = propertyAddress(kAudioProcessPropertyBundleID)
    var value: Unmanaged<CFString>?
    var size = UInt32(MemoryLayout<Unmanaged<CFString>?>.size)
    guard AudioObjectGetPropertyData(process, &address, 0, nil, &size, &value) == noErr, let v = value else { return nil }
    return v.takeRetainedValue() as String
}

func isRunningInput(_ process: AudioObjectID) -> Bool {
    var address = propertyAddress(kAudioProcessPropertyIsRunningInput)
    var value: UInt32 = 0
    var size = UInt32(MemoryLayout<UInt32>.size)
    guard AudioObjectGetPropertyData(process, &address, 0, nil, &size, &value) == noErr else { return false }
    return value != 0
}

/// Meeting apps currently using the microphone, keyed by the app bundle id to capture.
func appsInCall() -> [String: String] {
    var out: [String: String] = [:]
    for process in processObjects() where isRunningInput(process) {
        if let bundle = bundleID(of: process), let app = appBundle(for: bundle) {
            out[app.bundle] = app.app
        }
    }
    return out
}

/// Bundle ids of processes using the microphone that match no table entry (#257): what detect
/// reports as unrecognized microphone use, so a vendor's bundle-id rename surfaces in the local
/// diagnostics log instead of making the companion silently blind on that app. The helper's own
/// process is excluded (its capture mode uses the microphone), and a process without a bundle id
/// cannot be named, so it is not reported.
func unrecognizedInputApps() -> Set<String> {
    let own = Bundle.main.bundleIdentifier
    var out = Set<String>()
    for process in processObjects() where isRunningInput(process) {
        guard let bundle = bundleID(of: process), !bundle.isEmpty, bundle != own else { continue }
        if appBundle(for: bundle) == nil {
            out.insert(bundle)
        }
    }
    return out
}

/// Polls every two seconds; CallTracker (core.swift) decides what each poll reports: a call ends
/// after two polls without microphone use, and each unrecognized microphone user is reported once
/// per episode of use.
func runDetect() -> Never {
    exitWhenStdinCloses()
    let pollSeconds: UInt32 = 2
    var tracker = CallTracker()
    while true {
        for event in tracker.poll(inCall: appsInCall(), stray: unrecognizedInputApps()) {
            emitJSON(event.json)
        }
        sleep(pollSeconds)
    }
}

func runList() -> Never {
    let inCall = appsInCall()
    var seen = Set<String>()
    var apps: [[String: Any]] = []
    for running in NSWorkspace.shared.runningApplications {
        guard let bundle = running.bundleIdentifier, let app = appBundle(for: bundle), !seen.contains(app.bundle) else { continue }
        seen.insert(app.bundle)
        apps.append(["bundle_id": app.bundle, "app": app.app, "name": running.localizedName ?? app.app, "in_call": inCall[app.bundle] != nil])
    }
    if let data = try? JSONSerialization.data(withJSONObject: apps, options: [.sortedKeys]) {
        FileHandle.standardOutput.write(data)
        FileHandle.standardOutput.write(Data("\n".utf8))
    }
    exit(0)
}

// MARK: - Capture

func writeFrame(channel: UInt8, _ pcm: Data) {
    guard !pcm.isEmpty else { return }
    let header = frameHeader(channel: channel, length: pcm.count)
    outputQueue.sync {
        FileHandle.standardOutput.write(header)
        FileHandle.standardOutput.write(pcm)
    }
}

/// Converts any PCM buffer to 16 kHz mono s16le, the format hive and Quorum take.
final class Resampler {
    let target = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 16000, channels: 1, interleaved: true)!
    private var converter: AVAudioConverter?
    private var source: AVAudioFormat?

    /// Why the last `convert` dropped a buffer it should have converted; nil after a success or an
    /// empty buffer.
    private(set) var failure: String?

    func convert(_ input: AVAudioPCMBuffer) -> Data? {
        failure = nil
        if converter == nil || source != input.format {
            converter = AVAudioConverter(from: input.format, to: target)
            source = input.format
        }
        guard input.frameLength > 0 else { return nil }
        guard let converter else {
            failure = "no converter from \(input.format)"
            return nil
        }
        let capacity = AVAudioFrameCount(resampledCapacity(frames: input.frameLength, inputRate: input.format.sampleRate, outputRate: target.sampleRate))
        guard let out = AVAudioPCMBuffer(pcmFormat: target, frameCapacity: capacity) else {
            failure = "cannot allocate the output buffer"
            return nil
        }
        var fed = false
        var error: NSError?
        let status = converter.convert(to: out, error: &error) { _, inputStatus in
            if fed {
                inputStatus.pointee = .noDataNow
                return nil
            }
            fed = true
            inputStatus.pointee = .haveData
            return input
        }
        if status == .error {
            failure = error?.localizedDescription ?? "the converter reported an error"
            return nil
        }
        guard out.frameLength > 0, let samples = out.int16ChannelData else { return nil }
        return Data(bytes: samples[0], count: Int(out.frameLength) * MemoryLayout<Int16>.size)
    }
}

struct SampleBufferError: Error {
    let reason: String
}

/// The PCM in a sample buffer; nil for an empty one, an error naming the step that failed otherwise.
func pcmBuffer(from sample: CMSampleBuffer) throws -> AVAudioPCMBuffer? {
    guard let description = CMSampleBufferGetFormatDescription(sample),
          let asbd = CMAudioFormatDescriptionGetStreamBasicDescription(description),
          let format = AVAudioFormat(streamDescription: asbd) else {
        throw SampleBufferError(reason: "unreadable format description")
    }
    let frames = AVAudioFrameCount(CMSampleBufferGetNumSamples(sample))
    guard frames > 0 else { return nil }
    guard let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: frames) else {
        throw SampleBufferError(reason: "cannot allocate the PCM buffer")
    }
    buffer.frameLength = frames
    let status = CMSampleBufferCopyPCMDataIntoAudioBufferList(sample, at: 0, frameCount: Int32(frames), into: buffer.mutableAudioBufferList)
    guard status == noErr else { throw SampleBufferError(reason: "copying the samples failed (OSStatus \(status))") }
    return buffer
}

var dropLog = DropLog()
let dropLogLock = NSLock()

/// Logs a buffer the helper could not convert, coalesced by `DropLog`; called from the capture
/// callbacks of both channels.
func noteDrop(channel: String, step: String, reason: String) {
    dropLogLock.lock()
    let line = dropLog.note(channel: channel, step: step, reason: reason)
    dropLogLock.unlock()
    if let line { log(line) }
}

final class CallAudio: NSObject, SCStreamOutput, SCStreamDelegate {
    let resampler = Resampler()

    func stream(_ stream: SCStream, didOutputSampleBuffer sampleBuffer: CMSampleBuffer, of type: SCStreamOutputType) {
        guard type == .audio, sampleBuffer.isValid else { return }
        let buffer: AVAudioPCMBuffer
        do {
            guard let decoded = try pcmBuffer(from: sampleBuffer) else { return }
            buffer = decoded
        } catch let error as SampleBufferError {
            noteDrop(channel: "call", step: "sample buffer", reason: error.reason)
            return
        } catch {
            noteDrop(channel: "call", step: "sample buffer", reason: error.localizedDescription)
            return
        }
        guard let pcm = resampler.convert(buffer) else {
            if let reason = resampler.failure { noteDrop(channel: "call", step: "resample", reason: reason) }
            return
        }
        writeFrame(channel: channelCall, pcm)
    }

    func stream(_ stream: SCStream, didStopWithError error: Error) {
        log("call audio stopped: \(error.localizedDescription)")
        exit(3)
    }
}

let callAudio = CallAudio()
let micEngine = AVAudioEngine()
let micResampler = Resampler()
var callStream: SCStream?

/// Whether `QUORUM_VOICE_PROCESSING` asks for the macOS voice-processing experiment (#201): set to
/// 1, true, yes or on, read the way the app reads `QUORUM_BARGE_IN`. Anything else is off.
func voiceProcessingWanted() -> Bool {
    flagIsOn(ProcessInfo.processInfo.environment["QUORUM_VOICE_PROCESSING"])
}

func startMicrophone() {
    let input = micEngine.inputNode
    // The macOS voice-processing experiment (#201, decided on #159): with QUORUM_VOICE_PROCESSING
    // set, echo cancellation runs on the microphone input before the speech filter sees it, to be
    // compared with the companion's own cross-channel duplicate suppression on the consented
    // fixture. It reshapes the person's own microphone audio, so it is opt-in; a refusal only logs
    // and capture continues without it. The format is read after enabling it, because voice
    // processing changes the input node's format.
    if voiceProcessingWanted() {
        do {
            try input.setVoiceProcessingEnabled(true)
        } catch {
            log("voice processing unavailable: \(error.localizedDescription)")
        }
    }
    let format = input.outputFormat(forBus: 0)
    let tapFrames: AVAudioFrameCount = 4096
    input.installTap(onBus: 0, bufferSize: tapFrames, format: format) { buffer, _ in
        if let pcm = micResampler.convert(buffer) {
            writeFrame(channel: channelMic, pcm)
        } else if let reason = micResampler.failure {
            noteDrop(channel: "mic", step: "resample", reason: reason)
        }
    }
    do {
        try micEngine.start()
    } catch {
        log("microphone unavailable: \(error.localizedDescription)")
    }
}

func startCallAudio(bundle: String) async throws {
    let content = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: false)
    guard let app = content.applications.first(where: { $0.bundleIdentifier == bundle }) else {
        throw NSError(domain: "quorum-capture", code: 2, userInfo: [NSLocalizedDescriptionKey: "\(bundle) is not running"])
    }
    guard let display = content.displays.first else {
        throw NSError(domain: "quorum-capture", code: 2, userInfo: [NSLocalizedDescriptionKey: "no display to anchor the capture filter"])
    }
    let filter = SCContentFilter(display: display, including: [app], exceptingWindows: [])
    let config = SCStreamConfiguration()
    config.capturesAudio = true
    config.excludesCurrentProcessAudio = true
    config.sampleRate = 48000
    config.channelCount = 1
    // Audio only: the smallest video the stream allows, at one frame per second, never read.
    config.width = 2
    config.height = 2
    config.minimumFrameInterval = CMTime(value: 1, timescale: 1)
    let stream = SCStream(filter: filter, configuration: config, delegate: callAudio)
    try stream.addStreamOutput(callAudio, type: .audio, sampleHandlerQueue: DispatchQueue(label: "quorum-capture.call"))
    try await stream.startCapture()
    callStream = stream
}

func runCapture(bundle: String) -> Never {
    exitWhenStdinCloses()
    AVCaptureDevice.requestAccess(for: .audio) { granted in
        if granted {
            startMicrophone()
        } else {
            log("microphone access denied: capturing the call audio only")
        }
    }
    Task {
        do {
            try await startCallAudio(bundle: bundle)
            emitJSONToStderr(["event": "capturing", "bundle_id": bundle])
        } catch {
            log("cannot capture \(bundle): \(error.localizedDescription) (System Settings, Privacy & Security, Screen & System Audio Recording)")
            exit(2)
        }
    }
    dispatchMain()
}

func emitJSONToStderr(_ object: [String: Any]) {
    guard let data = try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys]) else { return }
    FileHandle.standardError.write(data)
    FileHandle.standardError.write(Data("\n".utf8))
}

// MARK: - Output devices and playback

func allAudioDevices() -> [AudioDeviceID] {
    var address = propertyAddress(kAudioHardwarePropertyDevices)
    var size: UInt32 = 0
    let system = AudioObjectID(kAudioObjectSystemObject)
    guard AudioObjectGetPropertyDataSize(system, &address, 0, nil, &size) == noErr, size > 0 else { return [] }
    var ids = [AudioDeviceID](repeating: 0, count: Int(size) / MemoryLayout<AudioDeviceID>.size)
    guard AudioObjectGetPropertyData(system, &address, 0, nil, &size, &ids) == noErr else { return [] }
    return ids
}

func stringProperty(of object: AudioObjectID, _ selector: AudioObjectPropertySelector) -> String? {
    var address = propertyAddress(selector)
    var value: Unmanaged<CFString>?
    var size = UInt32(MemoryLayout<Unmanaged<CFString>?>.size)
    guard AudioObjectGetPropertyData(object, &address, 0, nil, &size, &value) == noErr, let v = value else { return nil }
    return v.takeRetainedValue() as String
}

/// True when the device has at least one output (render) stream.
func hasOutputStreams(_ device: AudioDeviceID) -> Bool {
    var address = AudioObjectPropertyAddress(mSelector: kAudioDevicePropertyStreams, mScope: kAudioObjectPropertyScopeOutput, mElement: kAudioObjectPropertyElementMain)
    var size: UInt32 = 0
    guard AudioObjectGetPropertyDataSize(device, &address, 0, nil, &size) == noErr else { return false }
    return size >= UInt32(MemoryLayout<AudioStreamID>.size)
}

func isVirtualDevice(_ device: AudioDeviceID, name: String) -> Bool {
    var address = propertyAddress(kAudioDevicePropertyTransportType)
    var transport: UInt32 = 0
    var size = UInt32(MemoryLayout<UInt32>.size)
    if AudioObjectGetPropertyData(device, &address, 0, nil, &size, &transport) == noErr, transport == kAudioDeviceTransportTypeVirtual {
        return true
    }
    return nameLooksVirtual(name)
}

/// Output devices with a UID, in Core Audio's order.
func outputDevices() -> [(device: AudioDeviceID, id: String, name: String, virtual: Bool)] {
    var out: [(device: AudioDeviceID, id: String, name: String, virtual: Bool)] = []
    for device in allAudioDevices() where hasOutputStreams(device) {
        guard let uid = stringProperty(of: device, kAudioDevicePropertyDeviceUID), !uid.isEmpty else { continue }
        let name = stringProperty(of: device, kAudioObjectPropertyName) ?? uid
        out.append((device, uid, name, isVirtualDevice(device, name: name)))
    }
    return out
}

func runOutputs() -> Never {
    let devices: [[String: Any]] = outputDevices().map { ["id": $0.id, "name": $0.name, "virtual": $0.virtual] }
    if let data = try? JSONSerialization.data(withJSONObject: devices, options: [.sortedKeys]) {
        FileHandle.standardOutput.write(data)
        FileHandle.standardOutput.write(Data("\n".utf8))
    }
    exit(0)
}

let playEngine = AVAudioEngine()
let playerNode = AVAudioPlayerNode()

/// Plays the samples on the device and exits; never touches the default output.
func startPlayback(device: AudioDeviceID, samples: [Int16]) {
    guard let outputUnit = playEngine.outputNode.audioUnit else {
        log("playback failed: no output unit")
        exit(3)
    }
    var target = device
    let status = AudioUnitSetProperty(outputUnit, kAudioOutputUnitProperty_CurrentDevice, kAudioUnitScope_Global, 0, &target, UInt32(MemoryLayout<AudioDeviceID>.size))
    guard status == noErr else {
        log("playback failed: cannot select the output device (OSStatus \(status))")
        exit(3)
    }
    // Refuse to play unless the output unit really is on the chosen device.
    var current: AudioDeviceID = 0
    var currentSize = UInt32(MemoryLayout<AudioDeviceID>.size)
    guard AudioUnitGetProperty(outputUnit, kAudioOutputUnitProperty_CurrentDevice, kAudioUnitScope_Global, 0, &current, &currentSize) == noErr, current == device else {
        log("playback failed: the output unit did not switch to the chosen device")
        exit(3)
    }
    guard let format = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: Double(playSampleRate), channels: 1, interleaved: false),
          let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(samples.count)),
          let channel = buffer.floatChannelData?[0] else {
        log("playback failed: cannot allocate the audio buffer")
        exit(3)
    }
    for (i, sample) in samples.enumerated() {
        channel[i] = Float(sample) / 32768
    }
    buffer.frameLength = AVAudioFrameCount(samples.count)
    playEngine.attach(playerNode)
    playEngine.connect(playerNode, to: playEngine.mainMixerNode, format: format)
    playerNode.scheduleBuffer(buffer, at: nil, options: [], completionCallbackType: .dataPlayedBack) { _ in
        playEngine.stop()
        exit(0)
    }
    do {
        try playEngine.start()
    } catch {
        log("playback failed: \(error.localizedDescription)")
        exit(3)
    }
    // A device that goes away or changes format mid-clip is a playback error, never a reason to
    // move to another output.
    NotificationCenter.default.addObserver(forName: .AVAudioEngineConfigurationChange, object: playEngine, queue: nil) { _ in
        log("playback failed: the output device changed or went away")
        exit(3)
    }
    playerNode.play()
    // Watchdog: a clip that never reports its end is a playback error.
    let seconds = Double(samples.count) / Double(playSampleRate) + 10
    DispatchQueue.main.asyncAfter(deadline: .now() + seconds) {
        log("playback failed: the clip did not finish within \(Int(seconds)) s")
        exit(3)
    }
}

func runPlay(uid: String) -> Never {
    guard let device = outputDevices().first(where: { $0.id == uid }) else {
        log("no output device with id \(uid)")
        exit(2)
    }
    let samples: [Int16]
    do {
        samples = try parseWAV(FileHandle.standardInput.readDataToEndOfFile())
    } catch let error as WAVError {
        log("unreadable WAV: \(error.reason)")
        exit(65)
    } catch {
        log("unreadable WAV: \(error.localizedDescription)")
        exit(65)
    }
    startPlayback(device: device.device, samples: samples)
    dispatchMain()
}

// MARK: - Main

switch parseCommand(CommandLine.arguments) {
case .detect:
    runDetect()
case .list:
    runList()
case .capture(let bundle):
    runCapture(bundle: bundle)
case .outputs:
    runOutputs()
case .play(let uid):
    runPlay(uid: uid)
case nil:
    log(usage)
    exit(64)
}
