# Changelog

## Unreleased

- With "Offer to listen when a call starts" off, a detected call no longer contacts the hive or shows the consent prompt. Manual start still works ([#30](https://github.com/hivecommons/quorum-companion/issues/30)).
- The companion no longer follows redirects from the hive, so a 3xx cannot send the companion token to another host; it shows as a hive error instead ([#32](https://github.com/hivecommons/quorum-companion/issues/32)).
- Starting to listen twice in quick succession (for example re-ticking "everyone was told" while a start is still in progress) is now refused instead of leaving one capture recording after Stop ([#35](https://github.com/hivecommons/quorum-companion/issues/35)).
- The Linux capture helper has two new modes for spoken replies: `outputs` lists the PipeWire output devices (null and virtual sinks marked), and `play <device>` plays one 24 kHz mono WAV from stdin into that sink only, never the default output ([#46](https://github.com/hivecommons/quorum-companion/issues/46)).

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
