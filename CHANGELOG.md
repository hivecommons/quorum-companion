# Changelog

## Unreleased

- Smart-turn can now run inside the companion: ONNX Runtime 1.24.4 (through `ort` 2.0.0-rc.12, loaded at runtime) and the smart-turn v3.2 CPU model ship in the macOS `.app`, the Windows `.msi` and portable `.zip`, and the Linux `.deb` and AppImage, and score the log-mel features into a turn-completion probability that matches the quorum sidecar. Dormant: nothing in the capture path calls it yet, so capture and the upload contract are unchanged; the bundles grow by roughly 30 MB (macOS), 20 MB (Windows) and 30 MB (Linux). CI loads the bundled runtime from each installed bundle and scores a known input. The macOS app gains the `com.apple.security.cs.disable-library-validation` entitlement so its ad-hoc or self-signed build can load the bundled runtime ([#91](https://github.com/hivecommons/quorum-companion/issues/91), refs [hivecommons/hive#21472](https://github.com/hivecommons/hive/issues/21472)).

- The diagnostics log now stays readable and bounded after a crash cut an append inside a multibyte character. Before, the invalid UTF-8 made the whole file unreadable: `recent_diagnostics` returned nothing and compaction failed on every append, so the file grew without bound. The torn line is now skipped and compacted away like any other corrupt line ([#87](https://github.com/hivecommons/quorum-companion/issues/87)).

- Barge-in on the companion side: a replies poll's `cancel_speech:<clip id>` (quorum's barge-in) now stops that clip if it is playing and keeps it from starting if it is still queued behind an earlier one, so a person talking over Betty cuts her off instead of being talked over. Additive and off by default: the field is absent unless quorum has `QUORUM_BARGE_IN` set, and the companion only acts on it with `QUORUM_BARGE_IN` set on its own side too; without the field nothing changes and only the named clip is touched. Refs [hivecommons/hive#21473](https://github.com/hivecommons/hive/issues/21473).

- Capture and send faults are now also kept in a durable local diagnostics log (`diagnostics.log` in the app data directory), so they can be read after the window is closed or the app restarted. Each line records the UTC time, component, kind, operation, error, version, retry attempt and HTTP status, and the file is a bounded ring (never past 256 KiB; compacted to the newest 500 entries when it passes that). It is local only and holds no meeting ids, transcript or reply text, audio, URLs or tokens; the window still shows the same warnings, and a `recent_diagnostics` command returns the newest entries. The runbook now points at the file ([#82](https://github.com/hivecommons/quorum-companion/issues/82)).

- A replies poll still in flight when you press Stop is now ignored when it answers late. Before, a late "meeting ended" answer could end a newly started session; late lines, the listening chime or a poll error could also still reach the window after Stop.

- The consent prompt now stays open when a different meeting app stops using the microphone. Before, any app's call ending closed the prompt, and the call it was asking about was not offered again.

- Ending a capture with the speech filter on no longer crashes the audio reader when the leftover audio is longer than one 32 ms speech-detection window. Before, the last partial chunk of each channel was never sent, and a capture helper that stopped on its own could leave the session open ([#76](https://github.com/hivecommons/quorum-companion/issues/76)).

- The companion now cleans up captured audio on the laptop before sending it: a high-pass filter and RNNoise noise suppression on the microphone, and Silero speech detection on both channels. Windows without speech go out as digital silence, so the upload contract and the hive's segmenter are unchanged. This fixes the noisy-room case where background noise held an utterance open and merged separate speakers into one segment; in the synthetic Spike A fixture the energy-only baselines merged all five utterances into one and the new stage recovered all five. On by default, with a switch and a speech-detection sensitivity under Settings; it fails open if the model cannot load (no audio is silenced; the microphone high-pass and noise suppression still run) ([hivecommons/hive#21409](https://github.com/hivecommons/hive/issues/21409), [SPIKE-A.md](SPIKE-A.md)).

- A spoken reply whose `duration_ms` is out of range (longer than an hour, or too large to time) is now reported failed with `unplayable_duration`, so the hive falls back to chat for it. Before, it could crash Betty's voice for the rest of the meeting: that clip and every later one were neither played nor reported, and none fell back to chat ([#61](https://github.com/hivecommons/quorum-companion/issues/61)).
- When the capture helper stops on its own (the meeting app quit, capture was refused, the helper crashed), the session now ends like Stop: the meeting is ended on the hive, replies and spoken replies stop, the window returns to idle with the reason still shown, and a new start is accepted. Before, the meeting stayed live and the window kept saying Betty was listening ([#57](https://github.com/hivecommons/quorum-companion/issues/57)).
- When a capture stops or loses the microphone, the window now shows the capture helper's own reason (for example a refused Screen & System Audio Recording permission, or "capturing the call audio only") instead of only "the capture stopped". Packaged builds have no terminal, so these lines were lost before ([#54](https://github.com/hivecommons/quorum-companion/issues/54)).
- The Windows capture helper's `play` mode now accepts a streamed WAV (data size unset or running past the end, RIFF size not matching), as the macOS and Linux helpers already did. The play WAV rule now lives once in `capture/common` (`parse_play_wav`) for the Linux and Windows helpers ([#51](https://github.com/hivecommons/quorum-companion/issues/51)).
- Betty can speak in a call, opt-in per meeting. Choose a virtual microphone you installed yourself (BlackHole on macOS, VB-CABLE on Windows, a PipeWire virtual sink on Linux) under Settings, "Betty's voice", then tick "Let Betty speak in this call" in the consent prompt (off every time, never remembered). The meeting starts with `speech_allowed: true` only then; spoken replies (`speech` in the replies) are played into that device one at a time in order, and each is reported played or failed so the hive falls back to chat. Needs capture helpers with the `outputs` and `play` modes (#44, #45, #46) and a hive that sends spoken replies (hivecommons/hive#20615); until then the picker stays empty and nothing changes ([#43](https://github.com/hivecommons/quorum-companion/issues/43)).
- With "Offer to listen when a call starts" off, a detected call no longer contacts the hive or shows the consent prompt. Manual start still works ([#30](https://github.com/hivecommons/quorum-companion/issues/30)).
- The companion no longer follows redirects from the hive, so a 3xx cannot send the companion token to another host; it shows as a hive error instead ([#32](https://github.com/hivecommons/quorum-companion/issues/32)).
- Starting to listen twice in quick succession (for example re-ticking "everyone was told" while a start is still in progress) is now refused instead of leaving one capture recording after Stop ([#35](https://github.com/hivecommons/quorum-companion/issues/35)).
- The Linux capture helper has two new modes for spoken replies: `outputs` lists the PipeWire output devices (null and virtual sinks marked), and `play <device>` plays one 24 kHz mono WAV from stdin into that sink only, never the default output ([#46](https://github.com/hivecommons/quorum-companion/issues/46)).
- The macOS helper lists output devices (`quorum-capture outputs`) and plays a 24 kHz mono WAV from stdin on a chosen device only (`quorum-capture play <device-uid>`), never on the default output ([#44](https://github.com/hivecommons/quorum-companion/issues/44)).

## 0.2.0

- Betty's listening chime: when the hive's replies say `tone`, the companion plays the same soft two-note chime as quorum (`src/tone.ts`) on this computer's default output, never into the call. A new setting, "Play Betty's listening chime" (on by default), turns it off. Needs a hive with Quorum v0.6.0 or later (hive PRs hivecommons/hive#19116 and #19121 on v5) ([#12](https://github.com/hivecommons/quorum-companion/issues/12)).

## 0.1.1

First release with Windows and Linux assets.

- Windows (x64): unsigned `.msi` and portable `.zip`.
- Linux (x86_64, PipeWire with WirePlumber): `.deb` and AppImage.
- A single `SHA256SUMS` covers every attached file.
- EXPERIMENTAL: the Windows and Linux builds have not yet been verified on a real call. Expect problems and use macOS for real meetings. To help verify, follow [docs/verify-windows.md](docs/verify-windows.md) or [docs/verify-linux.md](docs/verify-linux.md).
- macOS is unchanged from 0.1.0.

## 0.1.0

First release: macOS (Apple silicon) call detection, consent prompt, capture and streaming to the hive.
