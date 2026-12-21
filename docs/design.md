# Quorum Companion design (v1, macOS, Windows and Linux)

Recommendation and comparison: [hivecommons/hive#18596](https://github.com/hivecommons/hive/issues/18596). Reference product pattern: Plaud Desktop (detects a call, offers to capture it on the host's machine, no bot).

## Goals and limits

- Betty takes part in a call through the person's own meeting app. Nothing joins the meeting; no platform's bot detection is involved or bypassed.
- Consent first: no capture before the person confirms the participants were told (the hive refuses a start without the current notice version and that confirmation, and records who confirmed, when, and which version). A red "Betty is listening" indicator stays on for the whole capture.
- Audio leaves the machine only while a capture the person started runs, only to their own hive, over TLS (plain HTTP is accepted only for a hive on `localhost`).
- Listen and answer in the companion window. Spoken replies are opt-in per meeting: only through a virtual microphone the person installed and chose, only when they ticked "Let Betty speak in this call" (never remembered), and after the hive's spoken AI disclosure (see the README, "Betty's voice").

## Parts

```
capture/macos/main.swift     quorum-capture helper (Swift): detect | list | capture <bundle-id> | outputs | play <device-uid>
capture/windows/             quorum-capture.exe helper (Rust, WASAPI): detect | list | capture <exe> | outputs | play <id>
capture/linux/               quorum-capture helper (Rust, PipeWire command line tools): detect | list | capture <app> | outputs | play <device>
capture/common/              quorum-capture-common: resampler, PCM conversion, framing and stdio plumbing shared by the two Rust helpers and the host's frame reader (`src-tauri`)
src-tauri/src/main.rs        Tauri app: commands, detection, consent prompt
src-tauri/src/audio.rs       helper frame protocol, 1 s chunker
src-tauri/src/barge.rs       companion-side barge-in trigger: Silero VAD on the call channel while a spoken reply plays
src-tauri/src/denoise.rs     capture speech filter: high-pass, RNNoise, Silero VAD
src-tauri/src/echo.rs        cross-channel duplicate suppression: `mic` windows that only repeat the `call` sent as digital silence
src-tauri/src/diagnostics.rs bounded local diagnostics log (ring buffer) for runtime faults and absent hive capabilities
src-tauri/src/hive.rs        hive companion API client
src-tauri/src/session.rs     capture session: start, reader/sender/turn/speaker/replies threads, stop
src-tauri/src/settings.rs    hive URL (file) and companion token (keychain)
src-tauri/src/ort_runtime.rs the process's one ONNX Runtime environment, shared by smart_turn.rs and parakeet/
src-tauri/src/smart_turn.rs  Smart-turn v3.2: log-mel front end and ONNX inference for turn-completion probability, and the bundled ONNX Runtime location
src-tauri/src/turn.rs        early end-of-turn hook: pause rule per channel, scored by smart_turn.rs (behind the `smart_turn` setting)
src-tauri/src/parakeet/      on-device transcription (Parakeet TDT, behind the `transcribe_locally` setting): model download, segmenter, engine
src-tauri/src/tone.rs        Betty's listening chime, played locally
src-tauri/src/speech.rs      spoken replies: output list, play-or-report gate, helper `play`
src-tauri/src/update.rs      startup update check: GitHub releases/latest, notice only, nothing installed
ui/                          the window (plain HTML/JS, no remote content)
```

One codebase (Tauri) with per-OS capture helpers that speak the same stdout protocol:

| OS | Call audio | Microphone | Call detection | Status |
|---|---|---|---|---|
| macOS 14.2+ | ScreenCaptureKit, filter = the meeting app | AVAudioEngine input | Core Audio process objects: `kAudioProcessPropertyIsRunningInput` for the app's bundle id | v1 |
| Windows 10 2004+ | WASAPI process loopback (`AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK`, include the process tree) | WASAPI capture, default communications microphone | active audio sessions on the capture endpoints, mapped to the app through the parent process chain | v1 prototype |
| Linux | PipeWire: capture the app's output node | PipeWire source | PipeWire node metadata (`application.process.binary`) | prototype |

### Frame protocol (helper stdout)

`[1 byte channel: 0 = call, 1 = mic][4 bytes little-endian length][16 kHz mono s16le PCM]`. Logs go to stderr. The helper exits when its stdin closes, so it never outlives the app.

### Speech filter

Before the chunker, each channel runs through `denoise.rs`, on by default and switchable off in Settings ("Clean up audio on this computer before sending it"):

- **`mic`**: a first-order high-pass at 80 Hz (rumble and DC offset), then RNNoise at its native 48 kHz (upsampled from 16 kHz and back), then Silero VAD.
- **`call`**: Silero VAD only. The meeting app has already denoised the far end.

Silero decides per 32 ms window whether it is speech; a window it rejects, and any window outside a two-window hangover after speech, is sent as **digital silence**. This is additive: the frame protocol, the sample count and the upload contract do not change, and quorum's segmenter (`src/companion/segmenter.ts`, RMS 500 with a 500 ms silence window) keeps working exactly as before, because digital silence is silence to it. The stage never drops audio; if the model cannot load it fails open (high-pass and RNNoise still run, every window is kept). `vad_threshold` in Settings (default 0.5) trades quiet speech against background noise.

Neither part cancels echo: on laptop speakers the microphone still hears the call, and Silero keeps it because it is speech. The same switch also runs cross-channel duplicate suppression (`echo.rs`) ahead of the filter, which sends `mic` windows that only repeat the call as digital silence. See "Echo".

#### Cost to transcription (unmeasured)

The filter's evidence (`SPIKE-A.md`) is synthetic and stops at segmentation: it recovers the five utterances that the energy segmenter merges into one in the noisy and soft-speaker cases, but it trims speech frames to do it (frame recall inside the truth intervals falls from 100.0% to 66.6% for the soft speaker, 100.0% to 77.7% in the noisy room, 85.5% to 81.1% in the quiet one). What that costs in what Betty transcribes has never been measured, and the default is already on in every capture. "betty leave" is detected from the transcript, so a trimmed hotword is a missed stop, not only a worse line. The measurement is tracked on [#160](https://github.com/hivecommons/quorum-companion/issues/160) and uses the recording #148 asks for (see "Enablement decision" under "Early end-of-turn"):

1. `scripts/spike-b/score.sh --filter-ab <fixture-dir>` transcribes every phrase of the shared fixture twice with the bundled Parakeet engine: as recorded (filter off) and through `denoise::CaptureFilter` (filter on: the mic chain at `vad_threshold` 0.5). `QUORUM_SPIKE_B_VAD_THRESHOLD` reruns the filter-on path at a lower threshold, and `QUORUM_SPIKE_B_CHANNEL=call` runs the call chain (Silero only). Quorum's shared Whisper service can score the same two sets of phrases; either engine compares the paths, since only the difference between them is the filter's cost.
2. The judged bar is written next to the result before the numbers are read. The proposed bar: the filter-on path loses no "betty leave" that the filter-off path transcribes, and its "Betty" recall and word error rate are within a few points of filter off on every case of the recording, the soft and quiet speakers included.
3. A decision from the numbers, recorded on #160 and here: keep the default as it is; keep it on with a lower default `vad_threshold` (or a longer hangover for the soft-speaker case); or make the filter opt-in.

Until then the default stays on: its segmentation gain is measured, its cost is not, and Settings switches it off or lowers the threshold per person.

### Early end-of-turn (smart-turn)

Off by default. The Settings toggle "Detect a finished turn early" (`smart_turn` in `src-tauri/src/settings.rs`) is the switch, and the default stays off until a consented real-fixture scorecard decides it (see "Enablement decision" below). When on, `turn.rs` watches each channel's outgoing audio (exactly the bytes the hive receives, after the speech filter) with quorum's own pause rule: 20 ms frames, a frame RMS of 500 on the int16 scale is speech, an utterance is speech plus its pauses until 500 ms of silence close it, and an utterance with at least 300 ms of speech that has been quiet for `QUORUM_COMPANION_EARLY_MS` (100 ms) has reached the early pause. At that moment the trailing 8 s of the channel go to a worker thread that scores them with the in-process model (`smart_turn.rs`); the reader only feeds bytes and never blocks, and the audio sent is untouched.

When the model scores the turn complete (at or above the sidecar's default threshold 0.5; `QUORUM_COMPANION_SMART_TURN_THRESHOLD` overrides it for a run), the companion posts the additive turn signal:

`POST /api/companion/meetings/{id}/turn?channel=call|mic&seq=N&probability=P`

`seq` is the number of chunks the companion had pushed on that channel when the pause was detected, so the hive can place the hint against its own chunk sequence. The signal is additive (`quorum.contract/v1.x`): a hive that predates it answers 404, the companion stops sending it for that session, and nothing else changes for that hive beyond one `capability` line in the diagnostics log (#168). The same fallback holds whenever the model or its ONNX Runtime cannot load, a scoring call fails, or the report cannot be sent: no signal, and the turn ends at the usual pause, exactly as with the toggle off, so the previous RMS/silence behavior is both the default and the fallback. A hive that accepts the signal may finalize the speaker's line early; the hive accepts it at that route since hivecommons/hive#22308.

#### Enablement decision

hivecommons/hive#21472 named the consented real-fixture scorecard as the gate for this default, but it closed on 2026-12-08 once its tracked children did, without the scorecard being recorded. Its synthetic run (quorum's C1, hivecommons/quorum#111) gave 5 false early ends out of 15 at every sensible threshold. The decision is now tracked in this repository, on [#148](https://github.com/hivecommons/quorum-companion/issues/148). It needs:

1. One consented real recording covering quiet speech, a noisy room, laptop speakers, overlapping speakers and requests addressed to Betty, prepared into the shared fixture (`phrase-NN.raw` plus `transcript.jsonl`) by quorum's `tools/smart-turn/fixture/prepare.sh`. Synthetic audio (`scripts/spike-a/make-fixture.sh`, `scripts/spike-b/make-test-audio.sh`) never stands in for it.
2. The false-early-end scorecard on that fixture (quorum's `tools/smart-turn/score.py` plus live `persona_timings` for the addressed phrases), with the bar it is judged against written down next to the result.
3. A decision from the numbers: turn `smart_turn` on by default, with the operating threshold the scorecard found (`COMPLETE_THRESHOLD` in `turn.rs`), or keep it off as an experimental toggle. Either way, the outcome is recorded on #148 and here.

The same fixture also feeds the local transcription scorecard (`scripts/spike-b/score.sh`) and the speech filter's filter-off/filter-on transcription row (`score.sh --filter-ab`, tracked on [#160](https://github.com/hivecommons/quorum-companion/issues/160); see "Speech filter"), so one recording decides all three defaults. The session that produces requirement 1 — one consented real call on a current-`main` macOS build, run by a maintainer and captured with the filter off — is itself tracked, with an owner and a target date, on [#194](https://github.com/hivecommons/quorum-companion/issues/194) (#193): the same call is the first dogfood report of the loop below and the filter-off stretch of #185's measurement. Independently of the scorecard, the default does not flip before at least one dogfood real-call report exists (see "Real-usage signal (dogfood loop)"; #177).

### Local transcription (spike B, off by default)

"Transcribe on this computer and send text, not audio" in Settings (`transcribe_locally`, default false) switches a capture session from uploading PCM to transcribing on the laptop: `parakeet/` runs the speech filter as always, then a Silero segmenter cuts utterances the way quorum's energy segmenter would (500 ms silence ends an utterance, 300 ms of speech is the floor, 20 s the cap; `src/parakeet/segment.rs`), and Parakeet TDT 0.6B v3 int8 ONNX (CC-BY-4.0, code adapted from Meetily, MIT) transcribes each utterance through the ONNX Runtime library the bundle already ships for smart-turn. The text, with the utterance's times on the channel's audio clock, goes to `POST /api/companion/meetings/{id}/segments` (quorum's `QUORUM_COMPANION_TEXT_SEGMENTS`, also off by default), and no audio leaves the computer.

The model (about 671 MB) is downloaded on first use into the app's data directory and never bundled. Each of its four files is pinned by SHA-256 (`src/parakeet/engine.rs`), checked after the download and again before the model is loaded; a file whose digest does not match is deleted and fetched again on the next try, and the pinned exact sizes only decide whether a partial download is resumed. The download and load run at session start, so a failure ends the start with the reason instead of mid-call, and a session never silently falls back to uploading audio the person asked to keep local. Attribution is CC-BY-4.0 in the About box and NOTICE. The measurement harness behind the scorecard is `scripts/spike-b/` (SPIKE-B.md on the spike branch, hivecommons/hive#21410). That issue is closed, so the default stays off until the shared consented fixture is scored. That decision is tracked together with smart-turn's on [#148](https://github.com/hivecommons/quorum-companion/issues/148) (see "Enablement decision" above).

### Resource envelope

What the capture path costs the computer it runs on has never been measured: no issue, doc or verification step records CPU, memory or battery during a capture. The speech filter is on by default and runs for the whole call — RNNoise at its native 48 kHz plus Silero on `mic`, Silero on `call`, every 32 ms window (see "Speech filter"); smart-turn, when on, scores the trailing 8 s of each pause with in-process ONNX inference; local transcription, when on, downloads about 671 MB and transcribes every utterance through the same runtime. The companion runs alongside a meeting app on a person's laptop, frequently on battery and often fanless, so this is a cost the person feels and the project could not currently answer for. The filter's accuracy cost is tracked on [#160](https://github.com/hivecommons/quorum-companion/issues/160); its runtime cost is tracked on [#185](https://github.com/hivecommons/quorum-companion/issues/185), decided there as its option A: the measurement rides the one consented real session #148 already needs (see "Enablement decision" under "Early end-of-turn"), the session that decides the smart-turn, local-transcription and filter defaults, so a single recording decides a fourth question. That session is tracked, with an owner and a target date, on [#194](https://github.com/hivecommons/quorum-companion/issues/194) (#193); the filter-off stretch below is its fixture-recording pass. It needs:

1. During the session's real call, on battery, with the meeting app running as it would be, a fixed stretch of live capture (ten minutes is enough) in each configuration: filter off, filter on, and filter on with smart-turn on — local transcription too, if it is tried. The filter-off stretch can be the fixture-recording pass itself, which runs with the filter off so the fixture holds raw audio. In each stretch, sample the companion's processes (the app and its `quorum-capture` helper: CPU percent and resident memory, for example from Activity Monitor or `ps -eo pid,pcpu,rss,comm` every few seconds) and read the battery percentage at the start and the end (`pmset -g batt`). The machine model, macOS version, meeting app and stretch length are recorded with the numbers.
2. The accepted envelope written next to the numbers before they are read, on #185 and here, the way #148's scorecard and #160's transcription row record their bars. Proposed: with the filter on (the shipping default) the companion's processes average single-digit CPU percent and stay in the low hundreds of MB resident, and the filter-on stretch's battery drain is within a couple of percentage points per hour of the filter-off stretch on the same machine; smart-turn on top keeps the same envelope (it scores only at pauses, on a worker thread); local transcription may exceed it — its model is the largest thing the app loads and its per-utterance inference the heaviest thing it does — but must keep the meeting usable (no sustained fan, no dropped capture).
3. A decision from the numbers, recorded on #185 and here: accept the envelope as measured, or record which configuration breaks it and what changes — the filter's default joins #160's decision with the runtime numbers attached, and smart-turn's and local transcription's defaults stay off for cost on #148.

Option B of #185 — a rough CPU and battery reading in every platform verification report — is the follow-up once the verification procedures are actually being run (see "Real-usage signal (dogfood loop)"), not a substitute for the first measurement. Option C — recording the runtime cost as accepted unmeasured — was not taken: until the numbers land, "what does the companion cost my computer" is answered with "not yet measured".

Until the numbers land, nothing changes: the filter keeps its default and its fail-open behavior, Settings switches it off per person, and the optional toggles cost nothing until they are turned on.

### Windows capture module

`capture/windows` is a small Rust binary (the `windows` crate), built for `x86_64-pc-windows-msvc` and bundled as the Tauri sidecar `quorum-capture.exe`. It speaks the same CLI and frame protocol as the macOS helper; the app id is the meeting app's executable name in lower case (`zoom.exe`, `ms-teams.exe`, `chrome.exe`).

- **Detection**: every 2 s it lists the active audio sessions of every active capture endpoint (`IAudioSessionManager2`), maps each session's process to a meeting app by walking the parent process chain (a Chrome renderer belongs to `chrome.exe`, a WebView2 child to `ms-teams.exe`), and reports `call_started` / `call_ended` with the same two-poll grace as macOS.
- **Call channel**: `ActivateAudioInterfaceAsync` on `VAD\Process_Loopback` with `AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK` and `PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE`. The target is the top-level process of the executable (its parent is a different executable); with several top-level instances, the one whose tree holds an active microphone session wins. The stream is 48 kHz stereo s16 (the virtual device converts), event-driven.
- **Mic channel**: the default communications capture endpoint in its mix format (usually float32), event-driven.
- **Conversion**: each packet is downmixed to mono, resampled to 16 kHz with an area-averaging (box) filter that keeps state across packets, and written as s16le frames. This logic is platform-independent and unit-tested on both CI runners.
- **Playback (`outputs`, `play <id>`)**: `outputs` prints one JSON array of the active render endpoints (`eRender`, `DEVICE_STATE_ACTIVE`): the endpoint id as `id`, the friendly name as `name`, and `virtual` when the name contains "VB-Audio", "CABLE Input" or "virtual" (case-insensitive), a hint used only to sort and label the picker. `play <id>` reads one WAV from stdin until EOF and parses it by the shared rule in `capture/common` (`parse_play_wav`: PCM, 16-bit, mono, 24 kHz), then opens that endpoint in shared mode (`AUDCLNT_SHAREMODE_SHARED`) in its mix format, resamples and converts the clip to it, renders it and exits 0 once the buffer has drained. A missing endpoint, an unreadable WAV, an unsupported mix format or a playback error (including no buffer progress for 10 s) all exit 2 with one line on stderr (unlike the macOS helper's 2/65/3); a usage error exits 64. It never falls back to the default output.
- **Consent, indicator, notice, stop and token** are the app's (shared with macOS): the token is stored with the `keyring` crate's `windows-native` backend, i.e. a generic credential in Windows Credential Manager.
- **Known limits**: a meeting app launched by a browser and still its child (rare) is part of the browser's tree; process loopback needs Windows 10 2004+; the build is unsigned (SmartScreen asks once).

### Playback helper modes (macOS)

For spoken replies (#42) the macOS helper has two more modes. `quorum-capture outputs` prints one JSON array of the Core Audio output devices (`kAudioHardwarePropertyDevices` with output streams): `[{"id": "BlackHole2ch_UID", "name": "BlackHole 2ch", "virtual": true}]`, where `id` is the device UID (stable across reboots) and `virtual` is a hint from the virtual transport type or the name (BlackHole, Loopback, ...) used only to sort and label the picker. `quorum-capture play <device-uid>` reads one WAV from stdin until EOF (RIFF, PCM, 16-bit, mono, 24 kHz, as Quorum sends in `speech.audio`), plays it with an AVAudioEngine whose output unit is set to that device (`kAudioOutputUnitProperty_CurrentDevice`), and exits 0 once the last sample was rendered. A missing device exits 2, an unreadable WAV 65 and a playback error (including the device going away mid-clip) 3, each with one line on stderr. It never falls back to the default output, never touches the network and never installs an audio driver; the person installs BlackHole or similar themselves (see "Betty's voice setup").

### Betty's voice setup

The companion never installs, bundles or configures an audio driver (hivecommons/hive#19091, restated in #43). So spoken replies depend on a setup that happens outside the app: the person installs a virtual device, chooses it in **Speak through**, and makes it the meeting app's microphone. That last step takes the person's real microphone out of the meeting unless it is routed into the same device. The companion does not route it. It plays Betty's clips into the device and nothing else, and it records the person's voice for Betty from the system's default input (`micEngine.inputNode` on macOS, the default communications capture endpoint on Windows, the default source on Linux), so the virtual device must not become that default.

The README, "Wiring your microphone and Betty together", gives the recipe for each platform with the operating system's own tools only: an aggregate device of the real microphone and BlackHole on macOS, "Listen to this device" into CABLE Input on Windows, and `module-loopback` from the default source into the `betty` sink on Linux. The macOS recipe depends on which channels of a multi-channel input the meeting app reads, and it has not been checked against every app yet; reports go to #176. The Windows and Linux verification docs check that the other participant still hears the person through the virtual device.

#### Setup path decision

The decision is tracked on [#176](https://github.com/hivecommons/quorum-companion/issues/176). There are three paths:

1. **Keep the no-driver stance and complete the wiring story.** This means the documented recipe above, plus a way to tell a broken setup from a working one before a real call, for example an in-app "test Betty's voice" clip played into the chosen device that the person checks on the meeting app's microphone meter. Both are done: the recipe, and **Test Betty's voice** in Settings, a change to the window and the `play` path only, with no change to the hive contract (see "Test Betty's voice" below).
2. **A guided setup on top of path 1.** A first-run "Set up Betty's voice" flow walks through the steps for the platform and checks the loop end to end. It still installs nothing itself.
3. **Revisit the stance for one platform** where bundling a driver is legally clean. This takes on the maintenance, signing and trust cost the original decision avoided, and on macOS it depends on the signing identity decided on #153.

Path 1 is built: the issue recommended it, and it is the prerequisite for path 2. Path 2 waits for reports that real setups still struggle with the recipe and the test (open a new issue for that); path 3 is not taken.

#### Test Betty's voice

**Test Betty's voice** (Settings, Betty's voice) runs the `test_speech` command (`src-tauri/src/main.rs`), which plays `speech::test_clip` into the device picked in **Speak through** through the same helper `play <device>` mode and `speech::play_cancellable` deadline as a spoken reply. The clip is the listening chime (`tone::render`, the same samples as quorum `src/tone.ts`) three times with 300 ms of silence between, about 1.2 s, written as the WAV `play` accepts (RIFF, PCM, 16-bit, mono, 24 kHz). The person checks it on the meeting app's own microphone meter: three bumps plus their own voice mean the device is the meeting's microphone and the real microphone is routed into it. The companion cannot read the meeting app's input, so it cannot confirm that itself. `speech::test_gate` refuses the test without a device and while a capture is starting or running, because a meeting with the "Let Betty speak" tick off must never get audio from the companion and a test clip must not overlap Betty's own. A second press while the clip plays is refused, and `start_capture` waits for the clip to finish. Nothing is sent to the hive, nothing is recorded in the diagnostics log, and nothing plays on the default output.

### Detection

On macOS, `quorum-capture detect` polls Core Audio's process list every 2 s and reports `call_started` when a known meeting app (or its helper process, e.g. Chrome's renderer) is using the microphone, `call_ended` after two polls without. The window comes forward with the prompt; the person can also pick a running app and press **Ask now**.

#### Supported-app list decision

Which apps count as meeting apps is decided per platform by a fixed table in each capture helper (`meetingApps` in `capture/macos/main.swift`, `MEETING_APPS` in `capture/windows/src/apps.rs` and `capture/linux/src/apps.rs`), and that table is the supported-app list: an app outside it is never detected and never offered in **Ask now**, so a call in it cannot be captured at all. The decision is recorded on [#214](https://github.com/hivecommons/quorum-companion/issues/214) (its option A): the README documents the three lists, and the way an app gets supported is a request through the platform-verification form — the same demand-gated rule as platform support (see "Real-usage signal (dogfood loop)") — with an addition landing as one more line in the platform's table. The README's table is checked against the three capture tables by `scripts/ci/docs_claims.test.js`, so an entry and its documentation change in the same PR. Not taken: a user-extensible list (option B; configuration surface and misdetection risk before anyone has asked) and offering every app that starts using the microphone (option C; it would change what the consent prompt offers, naming arbitrary apps, with no evidence it is wanted).

### Streaming to the hive

Hive API (owner or read-write; a companion meeting is usable only by its starter or an owner):

1. `GET /api/companion/info`: the consent notice, its version, sample rate, chunk limit.
2. `POST /api/companion/meetings {title, app, host_name, consent_version, consent_attested: true}`.
3. `POST /api/companion/meetings/{id}/audio?channel=call|mic&seq=N`: one-second chunks, per channel in order from 0. A 409 with `expected_seq` moves the channel to that seq (the audio in between is lost, never resent out of order). Network errors are retried three times.
4. `GET /api/companion/meetings/{id}/replies?after=N` every 2 s: Betty's lines, the meeting state and `tone`; a state other than `live` (for example after "betty leave") stops the capture, and `tone: true` plays the listening chime locally (`src-tauri/src/tone.rs`, the same samples as quorum `src/tone.ts`, through the window's Web Audio on the default output; never into the call).
5. `POST /api/companion/meetings/{id}/end` on Stop, when the app quits, or when the capture helper stops on its own (the meeting app quit, capture was refused, the helper crashed); the window then returns to idle and keeps showing why the capture stopped.

Hive relays the PCM to Quorum's `companion` platform, which cuts each channel at silences, transcribes it with the shared Whisper service and feeds Betty's normal live pipeline. Speaker attribution: the `mic` channel is the person, the `call` channel is "Call" (the meeting app mixes everyone else). Neither side separates the voices on the `call` channel, so with PCM upload and with local transcription alike every remote participant is one speaker, "Call"; see "Speaker separation decision" below.

Auth: a per-user companion token minted in the hive dashboard, sent as `X-Hive-Companion-Token`, admitted on `/api/companion/*` only, acting as the minting user at their current role (revoking the user or the token stops it at once). On hosted hives the hub lets `/api/companion/` through to the hive, which does the check. The token lives in the macOS keychain, one per hive URL.

When smart-turn is on (see "Early end-of-turn (smart-turn)"), the companion also posts `POST /api/companion/meetings/{id}/turn` after a scored pause; hives that predate the signal answer 404, the companion stops sending it and writes one `capability` line to the diagnostics log. The same line is written for the first text segment a hive without the segments route refuses (the README's "Hive compatibility" table names what each feature needs; #168).

For spoken replies (opt-in per meeting; see "Playback helper modes (macOS)" and the README, "Betty's voice"), the companion also reports every clip the replies poll hands over in `speech`, exactly once each — played once the helper's `play` mode has rendered it, or failed with the reason it was not played (no tick for the meeting, no output device, unreadable audio, a playback timeout, the person pressed Stop; kept to the first 200 characters): `POST /api/companion/meetings/{id}/speech?id=<clip>&status=played|failed&reason=<text>` (`src-tauri/src/hive.rs` `speech`, the play-or-report gate in `src-tauri/src/speech.rs`). The `reason` parameter is sent only with `failed`, so the hive settles its `say` and falls back to chat for every clip not played. A clip the hive cancelled (barge-in, below) is reported neither played nor failed; one the companion's own barge-in trigger stopped is reported failed with reason `barge_in`, so that line settles too.

### Test connection

**Test connection** (Settings, Your hive) runs the `test_connection` command (`src-tauri/src/main.rs`), which performs route 1 above — the `GET /api/companion/info` handshake every capture starts with — through the same `Hive` client (https-only outside localhost, no redirects) and the same error paths, using the hive URL and token as entered in Settings (saved or not: an empty token field falls back to the token saved for that URL, so a freshly pasted token is checked before it is even saved). The window reports what came back: the consent notice's version and the audio parameters on success, the exact failure — an invalid URL, an unreachable host, a refused token — on error. The check starts no meeting, changes no contract and writes nothing to the diagnostics log. It is the hive-pairing counterpart of **Test Betty's voice** (#176): the install path's last documented step is pasting the URL and token, and until this check nothing exercised that pairing before a real call. Decided on [#220](https://github.com/hivecommons/quorum-companion/issues/220) as its option A, with option B's "check your setup" step riding along in the README's install sections and the verify docs.

### Barge-in (off by default)

A replies poll may carry `cancel_speech:<clip id>` (quorum's barge-in, quorum `docs/contract.md` "Companion audio"). With `QUORUM_BARGE_IN` set on the companion too (`speech::barge_in_enabled`), `speech::Barge` stops that clip if it is playing and drops it if it is still queued; a hive-cancelled clip is never reported back. Quorum sends the field only with its own `QUORUM_BARGE_IN` set.

The companion also has its own trigger (`src-tauri/src/barge.rs`), the path decided on [#154](https://github.com/hivecommons/quorum-companion/issues/154) on 2026-12-21 (its option A): while one of Betty's clips is playing, Silero VAD — the same embedded model the speech filter uses, in its own instance on the reader thread, fed the raw `call` frames before the filter so it also runs with the filter off — watches for a person talking over her. The `call` channel is what makes this the better trigger: it carries the other participants and never Betty's own playback (her clips go into the virtual microphone; see "Betty's voice setup"), so her voice cannot echo into it the way it does into quorum's energy gate, which watches the `mic` stream and there hears the call itself on laptop speakers (see "Echo"). The `mic` channel is not used.

Because a false cancel makes Betty go silent mid-sentence, the trigger needs confirmed speech: a run of `MIN_SPEECH_MS` (256 ms) of it — speech windows and the speech filter's two-window hangover windows bridging the gaps inside an utterance both count, so slightly less than 256 ms of actual speech can fire it — while the clip is playing, and the confirmation restarts with each clip, so speech from before a clip began never counts toward stopping it. `QUORUM_COMPANION_BARGE_IN_MS` and `QUORUM_COMPANION_BARGE_IN_THRESHOLD` override the window and the Silero threshold for a run, so the fixture scorecard can tune them without a rebuild. When it fires, the trigger stops the playing clip through the same `speech::Barge` the hive's `cancel_speech` uses, and the speaker reports that clip failed with reason `barge_in` on the report route every clip already uses, so the hive settles the line and falls back to chat exactly as when the person pressed Stop — no contract change (a "person talking" event the hive could act on would be one; that stays quorum's `cancel_speech` to send). If someone is already talking when the clip starts, the trigger stops it just the same: Betty yields the floor rather than talk over them. The trigger scores the `call` audio continuously (so the model's state is current when a clip begins) but counts toward a stop only while a clip is playing, and the confirmation is keyed to the clip, so back-to-back clips each start fresh; it never blocks the reader and never touches the captured audio or the upload; when the model cannot load it stays silent for the whole meeting (a clip is never cut short on a guess) and one line goes to the diagnostics log.

The companion's trigger runs behind the companion's own `QUORUM_BARGE_IN` flag alone. Quorum's flag gates only quorum's energy-based `cancel_speech`, which the companion's trigger neither needs nor recommends: that energy gate is the false-firing trigger the decision replaced. Both flags stay off by default.

#### Enablement decision

Both sides of the `cancel_speech` path are merged (companion PRs #85 and #86), and the governing hivecommons/hive#21473 closed on 2026-12-06 once its children did, so nothing tracked whether the feature was ever turned on. The path was decided on [#154](https://github.com/hivecommons/quorum-companion/issues/154) on 2026-12-21: option A, the companion-side trigger above. What still gates the default:

1. The same consented real fixture #148 asks for (laptop speakers and overlapping speakers are already on its list), judging the trigger the way the paths were to be judged — false cancels as well as missed ones — with the env overrides above for tuning. The session that produces the fixture is tracked on [#194](https://github.com/hivecommons/quorum-companion/issues/194) (#193).
2. At least one dogfood real-call report (see "Real-usage signal (dogfood loop)"; #177).

Until both land, the flags stay off by default. Option B (fixing quorum's energy trigger in place) was not taken; quorum's `cancel_speech` path keeps working behind its own flag for anyone who prefers it.

### Echo

Without headphones the microphone also hears the speakers, so the call can be transcribed twice. Headphones still give the cleanest result. Since [#201](https://github.com/hivecommons/quorum-companion/issues/201) (option B of the decision below), `echo.rs` suppresses the duplicate on the companion:

- Each 100 ms `mic` window is compared with the `call` audio at every speaker-to-microphone delay up to 500 ms (and up to 50 ms the other way, for channels that start a little apart), at 4 kHz. When its normalized correlation with the call reaches 0.6 at some delay, by magnitude, the window only repeats the call and is sent as digital silence. A window quieter than RMS 100 is left alone.
- It is a similarity test, not time overlap: when the person talks over someone in the call, their own voice lowers the correlation and the window is kept, echo included. Speech that is much quieter than the echo can still be lost, which is what the fixture judges.
- It runs on the raw frames, ahead of the speech filter, and is switched with it ("Clean up audio on this computer before sending it"): with the filter off every byte passes through. `call` audio is never changed. `mic` audio waits for the call audio that covers it, at most one second, and is never dropped, so the frame protocol, the sample count and the upload contract stay the same.
- With PCM upload, quorum's segmenter sees the silenced windows as silence. With local transcription on, the parakeet segmenter cuts no utterance from them, so a duplicated `mic` utterance is never sent to `POST .../segments`.

The 0.6 threshold and the delay range are first values, to be judged on the laptop-speakers case of the consented fixture (#148, #194) as described below.

The macOS voice-processing experiment (option A, kept alongside the path rather than taken as it) is in the helper, off by default: with `QUORUM_VOICE_PROCESSING` set (read the way the app reads `QUORUM_BARGE_IN`: 1, true, yes or on), the macOS capture helper enables AVAudioEngine voice processing on the microphone input, so the echo is removed before the speech filter sees the mic. It reshapes the person's own microphone audio (gain and the RNNoise input), which is why it is opt-in and not the path; a refusal to enable it is one line on the helper's stderr and capture continues unchanged. Whether removing the echo before the filter beats suppressing the duplicates after it is judged on the same fixture case ([#201](https://github.com/hivecommons/quorum-companion/issues/201)).

#### Echo decision

The speech filter does not remove echo (see "Speech filter"). In SPIKE-A's laptop-speakers case (a copy delayed by 250 ms at 0.5 gain), today's pipeline, quorum-gate and the companion pipeline all give the same result. The same echo is why quorum's own barge-in trigger false-fires (#154): it watches the `mic` stream and hears the call there. The companion's own barge-in trigger (see "Barge-in (off by default)") does not have the problem — it scores the `call` channel, which never carries Betty's playback.

The decision is recorded on [#159](https://github.com/hivecommons/quorum-companion/issues/159) (its option B, approved 2026-12-21): cross-channel duplicate suppression is the post-v1 echo path, and the implementation is tracked on [#201](https://github.com/hivecommons/quorum-companion/issues/201). The companion compares the `mic` channel against the `call` channel and stops counting mic audio that only repeats the call. This works the same on every platform, and it leaves the frame protocol unchanged. Where it applies depends on the mode:

- With local transcription on, the companion already cuts utterances (`src/parakeet/segment.rs`), so it drops a `mic` utterance that duplicates a `call` one before `POST .../segments`.
- With PCM upload (the default), utterances are cut in quorum (`src/companion/segmenter.ts`), not in the companion. So the companion-side form sends the matching `mic` windows as digital silence, exactly as the speech filter does, and the upload contract stays the same. The other way is to do the check in quorum's segmenter, which is a contract change, and a contract change goes to the hive and quorum docs first.

A plain time-overlap rule would also drop the person's real speech whenever they talk over someone in the call. So the match needs a similarity test between the two channels (for example, correlation at the speaker-to-microphone delay), not just overlapping times.

Voice processing at capture — echo cancellation on the microphone input in each capture helper (AVAudioEngine `setVoiceProcessingEnabled` on macOS, and the WASAPI and PipeWire counterparts on Windows and Linux) — was not taken as the path: the three platforms share no single API, so it is three separate pieces of work behind the same frame protocol, and it changes the person's own microphone audio (gain and the RNNoise input), so the speech-filter numbers would need measuring again. It stays open as one cheap macOS-only experiment alongside the implementation, since it is one call on the v1 platform (now in the helper behind `QUORUM_VOICE_PROCESSING`, see "Echo" above). Staying headphones-only on purpose was not taken either: headphones remained the documented answer until the suppression shipped, and nothing in the capture or upload path changed before then.

Both the suppression and the experiment are judged on the consented real fixture that #148 asks for; the session that produces the fixture is tracked on [#194](https://github.com/hivecommons/quorum-companion/issues/194) (#193). Its laptop-speakers case is already on that list (see "Early end-of-turn (smart-turn)", "Enablement decision"). The fixture counts duplicated `call` speech that is left in `mic`, and the person's own speech that is wrongly removed.

The suppression is built (see "Echo" above, [#201](https://github.com/hivecommons/quorum-companion/issues/201)) and its numbers wait for that fixture.

## Linux capture module

`capture/linux` is a small Rust binary (no libpipewire binding), bundled as the Tauri sidecar `quorum-capture`. It speaks the same CLI and frame protocol as the macOS helper (`detect | list | capture <app>`, `[channel][len][16 kHz mono s16le]`); the app id is a short executable name (`zoom`, `teams-for-linux`, `chrome`, `firefox`, ...), matched against PipeWire's `application.process.binary` and `/proc`.

- **Why the command line tools**: the helper drives `pw-dump`, `pw-record` and, as a fallback, `pactl` and `parec`, which every PipeWire desktop ships (`pipewire-bin`, `pulseaudio-utils`; the `.deb` depends on both). The helper stays a plain binary that builds without PipeWire headers, and WirePlumber makes the links as it does for any recorder, so the helper never edits the graph itself.
- **Detection**: every 2 s `pw-dump` lists the stream nodes; a meeting app with a `Stream/Input/Audio` node in state `running` is in a call. Same two-poll grace as macOS.
- **Call channel (per-node capture)**: the app's `Stream/Output/Audio` node (a playing one first, then the newest), recorded with `pw-record --target <object.serial>` and `node.dont-fallback`, `node.dont-reconnect`, `node.dont-move`, so the session manager can never link the recorder to the default microphone or another app instead. The helper follows the app to a new stream when its stream goes away or another of its streams plays while it is silent (meeting apps reopen their stream when the speaker changes, browsers have one per tab). Only one stream is recorded at a time.
- **Fallback**: if `pw-record` exits before giving audio (an older PipeWire such as 0.3.48 cannot write raw audio to stdout) or gives none for 6 s while its stream is playing (the link was refused), the helper records the same stream through pipewire-pulse: `parec --monitor-stream=<sink-input>`, the sink-input found by `object.serial` in `pactl --format=json list sink-inputs`.
- **Mic channel**: the default source (`pw-record` without a target, or `parec --device=@DEFAULT_SOURCE@`).
- **Playback (`outputs`, `play <device>`)**: `outputs` lists the `Audio/Sink` nodes of `pw-dump` (`node.name` as id, `node.description` as name; null-audio-sink, `node.virtual` and device-less sinks marked virtual). `play` checks the WAV on stdin (PCM, 16-bit, mono, 24 kHz) and that the sink is in the graph, then plays it with `pw-play --target <node.name>` and `node.dont-fallback`, falling back to `paplay --device=<node.name>`. It never plays on the default output; the usual target is a null sink (`pactl load-module module-null-sink sink_name=betty`) whose monitor the person picks as the microphone in the meeting app, with a `module-loopback` from the default source into it so the meeting still hears the person (see "Betty's voice setup").
- **Conversion**: the recorders deliver 48 kHz s16le (stereo for the call, mono for the mic); the helper downmixes and resamples to 16 kHz with the same area-averaging filter as the Windows module, keeping state across reads. Platform-independent and unit-tested.
- **Lifetime**: the recorders are the helper's children with `PR_SET_PDEATHSIG`; the helper kills them when its stdin closes, and they get SIGTERM if it dies. It exits with status 3 when the meeting app quits.
- **Token**: the `keyring` crate's `sync-secret-service` backend (with `crypto-rust`, so the secret is encrypted on the bus), i.e. the desktop's Secret Service keyring. The previous `linux-native` (kernel keyutils) store would have lost the token at every reboot.
- **Known limits**: a browser playing the call in one tab and something else in another is captured stream by stream (the playing one), not mixed; a Flatpak or Snap app is matched by the binary PipeWire reports for it; there is no aarch64 build yet; nothing is signed.

## Signing and permissions

There is no Apple Developer ID, so builds are **ad-hoc signed** (`codesign -s -`, Tauri `signingIdentity: "-"`) with the hardened runtime and the `com.apple.security.device.audio-input` and `com.apple.security.cs.disable-library-validation` entitlements, and are not notarized. Gatekeeper therefore blocks the first launch until the person clicks **Open Anyway** in System Settings, Privacy & Security. Homebrew 5 removed `--no-quarantine`, so the cask cannot skip that step.

The `com.apple.security.cs.disable-library-validation` entitlement allows the app to load the bundled ONNX Runtime library (`Contents/Frameworks/libonnxruntime.dylib`) at runtime. Without it the hardened runtime's library validation would refuse that library because the app is ad-hoc or self-signed and has no Apple Team ID.

macOS ties privacy grants (Screen & System Audio Recording, Microphone) to the app's **designated requirement**. An ad-hoc signature has no stable designated requirement (it is the code hash), so every new build looks like a new app and macOS may ask again after an update.

Mitigation:

- The bundle id (`dev.hivecommons.quorum-companion`) and the install path (`/Applications/Quorum Companion.app`) never change.
- Releases can be signed with **one self-signed code-signing certificate** kept as repository secrets (`MACOS_SIGNING_P12` base64, `MACOS_SIGNING_P12_PASSWORD`, `MACOS_SIGNING_IDENTITY` = the certificate's common name). A certificate gives a designated requirement of `identifier "dev.hivecommons.quorum-companion" and certificate leaf = H"<hash>"`, which stays the same across builds, so grants survive updates. Gatekeeper still asks for Open Anyway once per install (the certificate is not Apple-issued). The release workflow uses the certificate when the secrets exist and falls back to ad-hoc when none of the three exist.
- To create it (owner, once): Keychain Access, Certificate Assistant, Create a Certificate, type **Code Signing**, name it (for example "Hive Commons Companion"), export it as .p12 with a password, then add the three secrets to the repository. Never commit the .p12. The step-by-step commands, and how to check that a release used it, are in [runbooks/macos-signing.md](../runbooks/macos-signing.md).
- The release workflow checks the signature after the build: it fails a tag build when only some of the three secrets are set, or when the secrets are set but the app's designated requirement has no `certificate leaf`, and the release notes say which signature shipped.
- If a grant is stale, `tccutil reset ScreenCapture dev.hivecommons.quorum-companion` (and `Microphone`) clears it.

Decision ([#153](https://github.com/hivecommons/quorum-companion/issues/153), its option A): releases sign with the stable self-signed identity — the owner adds the three secrets once and the privacy grants survive every later release signed with the same certificate. Buying an Apple Developer ID and notarizing stays the stated direction once adoption justifies the fee; until then the self-signed certificate above is the answer. The procedure that carries this gate into a release is [runbooks/release-cut.md](../runbooks/release-cut.md).

## Distribution

- GitHub Release per tag `vX.Y.Z`: `QuorumCompanion-X.Y.Z-macos-arm64.dmg`, `.zip`, `QuorumCompanion-X.Y.Z-windows-x64.msi`, `.zip` (portable: the app, `quorum-capture.exe`, and a `smart-turn/` folder containing `onnxruntime.dll`, `smart-turn-v3.2-cpu.onnx`, `onnxruntime-LICENSE.txt`, and `onnxruntime-ThirdPartyNotices.txt`), `QuorumCompanion-X.Y.Z-linux-x64.deb`, `QuorumCompanion-X.Y.Z-linux-x64.AppImage` and `SHA256SUMS`. Windows and Linux builds are unsigned.
- Homebrew cask `quorum-companion` in `hivecommons/homebrew-hive`, pointing at the release zip with its sha256, `depends_on macos: ">= :sonoma"`, with caveats describing Open Anyway and the two permissions.

How a release is cut — the gates it waits on, the version bump, the tag, the checks and the Homebrew cask update — is [runbooks/release-cut.md](../runbooks/release-cut.md).

### Updates

There is no in-app updater: an installed copy changes only when the person installs a new release — `brew upgrade --cask hivecommons/hive/quorum-companion`, or a new `.dmg`, `.zip`, `.msi`, `.deb` or AppImage from Releases. What the app does have is the startup version check (`update.rs`), decided on [#165](https://github.com/hivecommons/quorum-companion/issues/165) as its option A and on by default: at most once per launch, with "Check for updates when the app starts" on in **Settings** (`check_for_updates`), the app asks GitHub's releases API for the latest release (`GET /repos/hivecommons/quorum-companion/releases/latest`), compares that tag with its own `version` from `src-tauri/tauri.conf.json`, and when the tag is newer the window shows "a new version is available" with a link to the release, pointing Homebrew users at `brew upgrade`. It never downloads or installs anything. So the security and privacy fixes under "Unreleased" in `CHANGELOG.md` (no redirect-following on hive requests #32, the Parakeet model checked by SHA-256 #113/#114) and a dependency CVE Dependabot (#64) fixed now reach installed copies as a notice instead of not at all.

- The request goes to GitHub, not to the hive, so GitHub sees the person's IP address and a User-Agent naming the companion and its version. That is why the check is a visible Settings toggle, easy to turn off.
- It uses the same no-redirect HTTPS client shape as the hive requests (#32) and sends no companion token and no hive URL.
- `releases/latest` skips pre-releases. So the runbook's containment step (demote the bad release to pre-release, mark the last good one Latest) also stops the notice from offering the bad version (`runbooks/release-rollback.md`).
- It stays silent when it is offline or the request fails: no error in the window, no diagnostics line.
- GitHub allows unauthenticated clients 60 requests an hour per IP address, which is far more than one check per launch needs.

#### Update path decision

Decided on [#165](https://github.com/hivecommons/quorum-companion/issues/165) (2026-12-20, the maintainer took the issue's recommendation): option A, the version check and notice above, is shipped. The two paths not taken:

1. **Full auto-updater.** The Tauri updater plugin with a signed update manifest and update artifacts for each platform (`createUpdaterArtifacts`). The plugin's own update-signing key is separate from OS code signing, and losing it strands every installed copy. So it needs key custody and a rollback plan for the updater itself.
   - On macOS, an update that replaces an ad-hoc-signed app looks like a new app, so the person would have to grant the permissions again after every silent update (see "Signing and permissions"). This path therefore depends on the signing identity decided on #153.
   - The Homebrew cask would need `auto_updates true`.
   - On Linux the plugin updates the AppImage but not the `.deb`.
2. **Manual updates only, on purpose.** The README's install sections would say how to update (`brew upgrade`, or reinstall from Releases) and the rollback runbook would say containment reaches only new installs.

The auto-updater stays the natural follow-up once #153's signing identity is settled and adoption justifies it; until then nothing is installed for the person, who stays in control of what the app does.

### Real-usage signal (dogfood loop)

The project learns it has users only through filed reports: the companion collects no telemetry (the diagnostics log is local only and is never sent anywhere), so until someone files a platform verification issue there is no signal at all — and none has arrived; every issue in the tracker so far is a project agent's. The decision is recorded on [#177](https://github.com/hivecommons/quorum-companion/issues/177) (its option A): a dogfood loop, not a usage ping.

- **Who runs it**: the maintainers and community members, on their own hive meetings — a small number of consented real calls per release cycle on macOS, the v1 platform. The first session, the one consented call that also records the shared fixture, is tracked with an owner and a target date on [#194](https://github.com/hivecommons/quorum-companion/issues/194) (#193): its report is the loop's first dogfood report and satisfies the release gate below.
- **What the recorded speakers are told, and where the fixture lives** ([#199](https://github.com/hivecommons/quorum-companion/issues/199), decided there as its option A): the session that records the shared fixture gets its consent for that use **before the audio exists**, not at preparation time. The in-app notice and the "I told everyone in this call that Betty is listening" confirmation cover listening during the call only, not keeping and reusing the audio afterwards, so every speaker whose voice the recording holds — the runner on the `mic` channel and the second participant on the `call` channel — signs or voice-records quorum's fixture `CONSENT.md` (in [hivecommons/quorum](https://github.com/hivecommons/quorum), `tools/smart-turn/fixture/CONSENT-template.md`: use of the recording as a CC BY 4.0 test fixture, name removed) before or at the start of the call. It is the same statement the fixture tooling's `prepare.sh` refuses to run without, moved ahead of the recording so a consent refused after the call cannot waste the session that #148, #154, #159, #160 and #185 wait on, and it names what the fixture is: kept and rerun, because the scorecards (#148) and the filter A/B (#160) rerun it and the speaker-separation revisit (#184) waits on it. Storage is decided with it, in advance: the fixture lives in the hive's private object store behind a maintainer-accessible link, identities scrubbed, never attached to a public issue, and is released publicly under CC BY 4.0 only if every speaker separately consents to public release. A consent-notice version that names the recording would carry the same promise on every session; that is a hive-side change (the notice comes from the hive, `GET /api/companion/info`), not a companion one, and this session does not wait for it.
- **Where the fixture's audio comes from** ([#228](https://github.com/hivecommons/quorum-companion/issues/228), decided there as its option A): the companion streams both channels to the hive in one-second chunks and keeps no local copy, so the session records the fixture with a second recorder running alongside the capture — the Mac's built-in microphone (the same default input the `mic` channel reads) at 48 kHz, plus, for the echo (#159/#201) and barge-in (#154) judgments that compare the channels, a BlackHole tap of the default output standing in for the `call` channel — and cuts the continuous recording into quorum's five per-case WAVs with their manifest and transcript after the call. The procedure, the channel mapping and the known mismatches between such a recording and the companion's own channels are [Verify on macOS](verify-macos.md), section G. A consent-gated capture-to-file toggle in the app (option B) was not taken — it would write meeting audio to disk in an app whose stated posture is that nothing is kept locally — and is to be revisited only if the external recording proves not to represent the companion's channels well enough for the echo and barge-in judgments.
- **How it is filed**: through the platform-verification form, as a verification result of [Verify on macOS](verify-macos.md), written with the loop because macOS was the one platform with no procedure at all (Windows and Linux got theirs with the intake, #147/#149). The form gains a macOS section and a "dogfood report" kind, so an internal report is distinguishable from an outside one.
- **What a report gates**: at least one real-call report per cycle is the gate for turning each off-by-default feature on (smart-turn and local transcription, #148; barge-in, #154) and for cutting the release that ships them (#153). The report is a gate, not the quality bar: #148's scorecard and barge-in's judgment on the same fixture (#154, whose trigger path is decided) still decide, from their own evidence, whether a default flips at all.
- **What it does not add**: no telemetry, no opt-in usage signal, nothing sent anywhere that is not already sent. Option C (a "tell the project this install exists" ping tied to the version check) was not taken; now that #165's version check has landed, that tension can be revisited there.

Windows and Linux keep their existing ask: the intake waits for someone who wants to use the companion there. When the first outside report lands on any platform, the loop stops being the only signal and becomes the early one; revisit then.

### Speaker separation decision

On Discord and Vexa, quorum attributes each line to the person who said it (the Discord user, the Vexa display name), so Betty's notes say who said what and she can address people by name. On the companion she cannot: the meeting app mixes every remote participant into its one output stream, the companion sends that stream as the `call` channel, and quorum's contract ("Companion audio") attributes the whole channel to `{id:"call", name:"Call"}`. Local transcription keeps the same attribution (`host` for `mic`, `Call` for `call`), so it does not change this either. Only the person running the companion is named.

The decision is recorded on [#184](https://github.com/hivecommons/quorum-companion/issues/184) (its option A): speaker separation on the `call` channel is out of v1 on purpose, and the README says so where it describes what Betty does. Two paths stay open there:

- **Companion-side clustering**: with local transcription on, the companion already cuts the `call` channel into utterances; it would cluster them by voice and send a speaker label with each text segment. That is an additive change to the segments route, so the contract changes in hive and quorum first. PCM upload is unaffected.
- **Quorum-side diarization**: the companion and the contract stay as they are, and quorum's segmenter or transcriber splits the `call` channel's utterances by voice.

Revisit when there is evidence to judge either path on: the shared consented fixture's overlapping-speakers case (#148) and real-call reports from the dogfood loop (#177, above) that show unattributed call lines hurting the notes.

## Not in v1

Linux on aarch64, Windows on Arm, Intel Macs, echo cancellation at capture (voice processing; the macOS experiment stays open on [#159](https://github.com/hivecommons/quorum-companion/issues/159), see "Echo decision"), auto-start at login, a menu-bar-only mode, an in-app auto-updater (tracked on [#165](https://github.com/hivecommons/quorum-companion/issues/165), see "Update path decision"; the startup version check is in), a guided setup for Betty's voice (path 2 of [#176](https://github.com/hivecommons/quorum-companion/issues/176), see "Setup path decision"), telling apart the people on the other end of the call (decided on [#184](https://github.com/hivecommons/quorum-companion/issues/184), see "Speaker separation decision"), a user-extensible meeting-app list or offering every app that uses the microphone (decided on [#214](https://github.com/hivecommons/quorum-companion/issues/214), see "Supported-app list decision").
