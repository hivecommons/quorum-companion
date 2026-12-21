# Quorum Companion

A small desktop app that lets [hive](https://github.com/hivecommons/hive)'s meeting assistant, Betty, take part in a call **through your own meeting app**, after you confirm the participants were told. Nothing joins the meeting: the companion captures your meeting app's audio and your microphone on your own computer and streams them to your own hive, which transcribes them, takes notes, researches and answers. Betty's replies appear in the companion window.

It is how Betty works on Zoom without a Zoom app or bot (Zoom does not allow automated web-client bots, and the companion does not try to get around that), and it works the same for Teams, Google Meet in a browser, Webex and Slack huddles.

Design and comparison: [hivecommons/hive#18596](https://github.com/hivecommons/hive/issues/18596). Streaming contract: hive [docs/meetings.md, "Desktop companion"](https://github.com/hivecommons/hive/blob/HEAD/src/docs/meetings.md) and quorum [docs/contract.md, "Companion audio"](https://github.com/hivecommons/quorum/blob/main/docs/contract.md).

Status: **macOS v1 prototype** (Apple silicon, macOS 14.2 or later), **Windows prototype** (x64, Windows 10 version 2004 or later, WASAPI process loopback) and **Linux prototype** (x86_64, PipeWire). Windows and Linux are experimental: they build in CI but have not been verified on a real call. To help verify, follow [Verify on macOS](docs/verify-macos.md), [Verify on Windows](docs/verify-windows.md) or [Verify on Linux](docs/verify-linux.md) and paste the results into a [platform verification issue](https://github.com/hivecommons/quorum-companion/issues/new?template=platform-verification.yml). If you want to use the companion on Windows or Linux, open the same form and say so: further work on these two platforms waits for that request. If your meeting app is not in the [supported list](#supported-meeting-apps), the same form is where to ask for it. So is a machine architecture the builds do not cover — an Intel Mac, Windows on Arm or Linux on aarch64: those are recorded non-shipping architectures, and a request from one of them is what would reopen that decision (decided on [#269](https://github.com/hivecommons/quorum-companion/issues/269), see [Architecture scope decision](docs/design.md#architecture-scope-decision) in the design doc; the form asks your CPU). A platform moves to v1 prototype once a report of a verified real call lands there ([reports so far](https://github.com/hivecommons/quorum-companion/issues?q=is%3Aissue+in%3Atitle+%22Platform+verification%22)).

No real-call report has landed on any platform yet, and the companion collects
no telemetry by design (see [Diagnostics](#diagnostics)), so those reports are
the project's only real-usage signal. Until the first outside one, the
maintainers and community members dogfood: a small number of consented real
calls per release cycle on macOS (their own hive meetings), run through
[Verify on macOS](docs/verify-macos.md) and filed through the same form. At
least one real-call report per cycle is the gate for turning each
off-by-default feature on (smart-turn
[#148](https://github.com/hivecommons/quorum-companion/issues/148), barge-in
[#154](https://github.com/hivecommons/quorum-companion/issues/154)) and for
cutting the release that ships them
([#153](https://github.com/hivecommons/quorum-companion/issues/153))
([#177](https://github.com/hivecommons/quorum-companion/issues/177), decided
there as its option A). Every cycle's session is a tracked item of its own,
opened with an owner and a target date as the cycle's first act
([#237](https://github.com/hivecommons/quorum-companion/issues/237)). The
first session is scheduled on its own tracked item,
[#194](https://github.com/hivecommons/quorum-companion/issues/194),
with an owner and a target date: one consented real call on a current-`main`
macOS build, captured with the filter off, that is at once the first dogfood
report, the shared fixture recording that the
[#148](https://github.com/hivecommons/quorum-companion/issues/148),
[#154](https://github.com/hivecommons/quorum-companion/issues/154),
[#159](https://github.com/hivecommons/quorum-companion/issues/159) and
[#160](https://github.com/hivecommons/quorum-companion/issues/160) decisions
are judged on, and the
[#185](https://github.com/hivecommons/quorum-companion/issues/185)
resource-envelope measurement
([#193](https://github.com/hivecommons/quorum-companion/issues/193), decided
there as its option A). That session's consent and storage are decided in
advance
([#199](https://github.com/hivecommons/quorum-companion/issues/199), decided
there as its option A): every speaker on the recording consents to its use as
a kept, rerun test fixture before or at the call, and the fixture is stored in
the hive's private object store unless every speaker also consents to public
release (see [Real-usage signal (dogfood
loop)](docs/design.md#real-usage-signal-dogfood-loop) in the design doc). How
that call's audio becomes the fixture file is procedure too
([#228](https://github.com/hivecommons/quorum-companion/issues/228), decided
there as its option A): the companion itself keeps no copy, so a second
recorder runs alongside the capture — see section G of
[Verify on macOS](docs/verify-macos.md).

Unreleased features: the current release is v0.2.0, and the speech filter and
its settings, smart-turn, local transcription, Betty's voice, the diagnostics
log and the startup update check described below are on `main` only; they land
in the next release (see
"Unreleased" in [CHANGELOG.md](CHANGELOG.md)). Until then, a build of current
`main` (the `release-*` artifact of a dry run of the release workflow) has them
and a Releases or Homebrew install does not. That release also waits on the
dogfood gate above: at least one real-call report on macOS.

## Supported meeting apps

The companion recognizes a fixed list of meeting apps, one table per platform in each capture helper (`meetingApps` in `capture/macos/main.swift`, `MEETING_APPS` in `capture/windows/src/apps.rs` and `capture/linux/src/apps.rs`). The list is the whole story: an app outside it is invisible to the companion — it is never detected automatically and never appears in the **Ask now** picker — so a call in it cannot be captured, even by hand.

| Platform | Meeting apps |
|---|---|
| macOS | Zoom, Microsoft Teams, Slack, Webex, Google Chrome, Microsoft Edge, Arc, Safari |
| Windows | Zoom, Microsoft Teams, Microsoft Teams (classic), Slack, Webex, Webex Meetings, Google Chrome, Microsoft Edge, Firefox, Brave, Arc |
| Linux | Zoom, Microsoft Teams, Slack, Webex, Google Chrome, Chromium, Microsoft Edge, Brave, Firefox, Vivaldi |

Browsers are in the lists because a meeting played in one — Google Meet, for instance — is captured like any other app's audio.

To ask for another meeting app, open a [platform verification issue](https://github.com/hivecommons/quorum-companion/issues/new?template=platform-verification.yml) and say which app you want. It is the same form and the same rule as a platform request: additions wait for that request, and land as one more line in the platform's table. There is deliberately no setting to add an app yourself, and apps are not offered just because they use the microphone; decided on [#214](https://github.com/hivecommons/quorum-companion/issues/214), see [Supported-app list decision](docs/design.md#supported-app-list-decision) in the design doc. `scripts/ci/docs_claims.test.js` checks the table above against the three capture tables, so a new entry and its line here change in the same pull request.

An entry can also go stale without anyone asking for a change: a vendor renames its binary or bundle id and the companion is silently blind on that app — no detection, no picker entry, no capture. The only signal is one `unrecognized` line per use in the [diagnostics log](#diagnostics), naming the process that used the microphone and matched no entry (decided on [#257](https://github.com/hivecommons/quorum-companion/issues/257), see [Table-drift decision](docs/design.md#table-drift-decision) in the design doc); the repair channel is the same form as an addition.

## Language scope

The companion is documented and judged in English. What that means for each part (decided on [#256](https://github.com/hivecommons/quorum-companion/issues/256); see [Language scope decision](docs/design.md#language-scope-decision) in the design doc):

- **The voice stop is English.** Saying "betty leave" in the call is the only voice stop, and it is an English phrase: the hive ends the meeting when its transcript holds one of its leave phrases — English, Latin script — so the stop works only through a transcription path that transcribes English and only for a speaker who says the phrase. A call in a language the transcription path does not handle has no voice stop at all. The **Stop** button always works.
- **Local transcription covers 25 European languages.** "Transcribe on this computer and send text, not audio" runs Parakeet TDT 0.6B v3, whose model card documents [25 European languages](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3) (English among them), detected automatically with no way to choose one. A call in a language outside that set gets wrong or empty text with no warning — on the path chosen for privacy, where no audio leaves the computer for a wider engine to catch it.
- **The default path is transcribed by your hive.** With audio upload (the default) the hive's quorum transcribes the call with its shared Whisper service, whose language coverage is wider than the local model's and is the hive's to document, not the companion's. The two paths plausibly cover different languages, and nothing in the app says which one a given call needs.
- **Smart-turn is measured in English.** Its model is tagged multilingual by its authors, but this project's only evidence for it is the one English fixture ([#194](https://github.com/hivecommons/quorum-companion/issues/194)); its behavior in any other language is unmeasured.
- The speech filter, the echo suppression and barge-in are acoustic, not language-bound: they decide speech versus noise and one signal versus another, never which language.

Where the scope would widen: a [platform verification issue](https://github.com/hivecommons/quorum-companion/issues/new?template=platform-verification.yml). The form asks what language the call was in, and a report in a language the current scope does not cover is the trigger for widening it — a multilingual local model, or a localized or configurable stop phrase — under the same demand-gated rule as platforms and meeting apps.

## How it works

The companion can do any of this only while it is running: it does not start itself at login, so open it before a call you want Betty on — a person who has not launched it gets no detection and no prompt at all. Auto-start at login and a menu-bar-only mode are recorded v1 declines with a tracked reopen (decided on [#270](https://github.com/hivecommons/quorum-companion/issues/270), see [Residency decision](docs/design.md#residency-decision) in the design doc).

1. The companion notices a meeting app start using the microphone (macOS: Core Audio process objects; Windows: WASAPI audio sessions). Only the apps in [Supported meeting apps](#supported-meeting-apps) are recognized; a process that uses the microphone and matches no entry is never offered, and is recorded as one `unrecognized` line in the [diagnostics log](#diagnostics) ([#257](https://github.com/hivecommons/quorum-companion/issues/257)).
2. It asks **"Let Betty listen to this call?"** and shows your hive's consent notice. You tick "I told everyone in this call that Betty is listening, and they agreed" and press **Let Betty listen**. Without that, nothing is captured. **Copy notice** puts the notice on the clipboard to paste into the meeting chat. The tick covers the whole call, not the moment you press it: anyone who joins after you ticked was never told, so telling them is your responsibility for as long as the capture runs, and **Copy notice** stays in the window beside **Stop** for exactly that — whether a late arrival sees the notice you pasted into the chat is up to the meeting app's scrollback, which the companion neither controls nor relies on (see [Consent scope decision](docs/design.md#consent-scope-decision)).
3. While it captures, the window shows a red **Betty is listening** indicator. The meeting app's audio (macOS: ScreenCaptureKit; Windows: WASAPI process loopback of the app and its helper processes; no virtual audio driver either way) and your microphone are sent to your hive as 16 kHz mono PCM, one second at a time, over HTTPS.
4. Your hive transcribes both sides. Your microphone is attributed to you (the name in **Settings**), but the meeting app mixes everyone else in the call into one stream, so all of their lines are attributed to one speaker, "Call": Betty's notes cannot say which remote participant said what, and she cannot address them by name. That holds with local transcription on, too. On Discord and through Vexa she does tell people apart. See [Speaker separation decision](docs/design.md#speaker-separation-decision).
5. Betty's lines (the consent notice first, then her answers) appear in the window. **Stop**, or saying "betty leave" in the call, ends it — the only voice stop, an English phrase (see [Language scope](#language-scope)).
6. When Betty heard her name and is about to answer, the companion plays her **listening chime** on your computer's default output: the same soft two-note chime she plays on other platforms (quorum `src/tone.ts`: G5 then C6, 100 ms each, peak at 18% of full scale with a smooth attack and release). Only you hear it; it is never sent into the call (the companion captures only the meeting app's own audio). It is dropped while a chime is still playing and arrives with the next replies poll (at most about two seconds later). Turn it off in **Settings** with "Play Betty's listening chime". It needs a hive and quorum that send the chime to companion meetings (quorum `say.tone`, hive's replies route `tone` field); with an older hive the companion simply plays nothing (see [Hive compatibility](#hive-compatibility)).

What leaves your computer: only the audio of a capture you started, only to the hive URL you configured. By default the companion first cleans that audio on your computer: an 80 Hz high-pass filter and RNNoise noise suppression on the microphone, and Silero speech detection on both the microphone and the meeting app's audio, with anything that is not speech sent as digital silence instead of the captured sound. On laptop speakers it also sends as digital silence the microphone audio that only repeats the meeting app's sound, so the call is not transcribed twice (see [Echo](docs/design.md#echo)). You can turn this off in **Settings** ("Clean up audio on this computer before sending it"); see [Speech filter](docs/design.md#speech-filter). The one exception is opt-in: with **Settings**, "Transcribe on this computer and send text, not audio" turned on (off by default), no audio leaves at all and the companion sends the transcribed text of each utterance to the same hive instead, but on first use it downloads the Parakeet speech model (about 671 MB) from Hugging Face (`huggingface.co`, which redirects to its own download servers) into `models/parakeet/` in the app's data directory. See [Local transcription](docs/design.md#local-transcription-spike-b-off-by-default). Separately, once per launch, the update check ("Check for updates when the app starts", on by default, can be turned off in **Settings**) asks GitHub's releases API (`api.github.com`) which release is latest, so GitHub sees your IP address; that request carries no token, no hive URL and no meeting data, and downloads nothing. The companion token is kept in the macOS keychain or in Windows Credential Manager (a generic credential under `dev.hivecommons.quorum-companion`). Settings are in `~/Library/Application Support/dev.hivecommons.quorum-companion/` on macOS and `%APPDATA%\dev.hivecommons.quorum-companion\` on Windows.

**Settings** has the hive URL and companion token with **Test connection** (which checks that pairing with the same handshake a call starts with — using the URL and token as entered, saved or not — and starts nothing), your name in transcripts, "Offer to listen when a call starts", the listening chime, the audio cleanup above with its "Speech detection sensitivity", "Detect a finished turn early (smart-turn)", local transcription, Betty's voice and "Check for updates when the app starts". "Offer to listen when a call starts" is on by default; turn it off and the companion never asks about a call. "Speech detection sensitivity" (0 to 1, default 0.5) is how sure the speech filter must be that a moment is speech: lower keeps more quiet speech, higher cuts more background noise (see [Speech filter](docs/design.md#speech-filter)). "Detect a finished turn early (smart-turn)" is off by default; when on, the companion scores each pause with a local model and tells your hive when a speaker looks finished so Betty can answer sooner, without changing the audio sent (see [Early end-of-turn](docs/design.md#early-end-of-turn-smart-turn)). "Check for updates when the app starts" is on by default: once per launch the companion asks GitHub which release is latest and, when one is newer than yours, shows a notice with a link to it in the window — it downloads and installs nothing, and you can turn it off if you do not want GitHub to know you run the companion (see [Updates](docs/design.md#updates)).

## Diagnostics

Runtime faults (a capture helper that stopped, audio the hive refused or the companion could not send, a replies poll or a spoken reply that failed) are written as one JSON object per line to a local file, so they can still be read after the window is closed or the app restarted:

- macOS: `~/Library/Application Support/dev.hivecommons.quorum-companion/diagnostics.log`
- Windows: `%APPDATA%\dev.hivecommons.quorum-companion\diagnostics.log`
- Linux: `~/.local/share/dev.hivecommons.quorum-companion/diagnostics.log`

Each line has `at` (UTC), `component` (`capture`, `send`, `speech`, `poll`, `detect`), `kind` (`network`, `gap`, `status`, `config`, `capture`, `speech`, `internal`, `capability`, `unrecognized`), `operation`, `error`, `version`, the retry `attempt` and, for a hive answer, the HTTP `status`. The file is a bounded ring: it never grows past 256 KiB, and when it passes that it is compacted to the newest 500 entries, dropping the oldest first. It is local only and is never sent anywhere, and it holds no meeting ids, participant names, transcript or reply text, audio, URLs or tokens: hive reply text and network errors are not copied, and any URL is replaced with `[url]`. The window keeps showing the same warnings as before. The app also exposes a `recent_diagnostics` command (the newest 50 entries) for support tooling. The verification procedures ([macOS](docs/verify-macos.md), [Windows](docs/verify-windows.md), [Linux](docs/verify-linux.md)) end by collecting the log's newest lines into their reports, so a fault reaches a report even after the window is closed.

A `capability` line is not a fault: it records, once per session, that the hive (or its quorum) lacks an optional feature the companion was about to use (see [Hive compatibility](#hive-compatibility)), which degrades silently in the window by design.

An `unrecognized` line is not a fault either: it records, once per use, that a process used the microphone without matching any app in [Supported meeting apps](#supported-meeting-apps) — most often an ordinary app that simply is not supported, but it is also the only signal that a vendor renamed a binary or bundle id and a table entry went stale, since the companion collects no telemetry and a stale entry is otherwise silent (no detection, no picker entry, no capture). Nothing is offered, captured or sent because of the line. If the app it names is one you expected to be supported, say so on a [platform verification issue](https://github.com/hivecommons/quorum-companion/issues/new?template=platform-verification.yml) — the same form that repairs a stale entry (decided on [#257](https://github.com/hivecommons/quorum-companion/issues/257)).

## Hive compatibility

Several features need the hive (and sometimes its quorum) to be new enough, or configured to allow them. With one that is not, the feature is simply absent — the chime never plays, Betty only writes — and the call itself is unaffected. The companion cannot ask the hive which features it has: the only handshake, `GET /api/companion/info`, carries the consent notice and audio parameters, not a version or capability list. So it records what it can detect — a request it was making anyway answering "no such route" writes one `capability` line to the [diagnostics log](#diagnostics) — and the rest of this table says what each feature needs and what its absence looks like. The hive versions below are releases on the hive's v6 line — the line its `stable` image channel publishes — and each is the first release that contains the change, so any later hive release has it too; a hive reporting a v5-line version reaches them by upgrading.

| Feature | Needs | When the hive lacks it |
|---|---|---|
| Listening chime | hive v6.71.0 or later with Quorum v0.6.0 or later — v6.71.0 is the first hive release that passes the chime to the companion and bundles Quorum v0.6.0 ([hivecommons/hive#19116](https://github.com/hivecommons/hive/pull/19116), [#19121](https://github.com/hivecommons/hive/pull/19121)) | no chime; nothing is recorded, because a missing `tone` in the replies cannot be told apart from the hive's `meetings.listening_tone` being off |
| Betty's voice (spoken replies) | hive v6.103.1 or later with Quorum v0.7.0 or later — through hive v6.103.0 the replies poll dropped Quorum's spoken clips, and Quorum v0.7.0 is the first that speaks on companion meetings ([hivecommons/hive#20615](https://github.com/hivecommons/hive/issues/20615), relay fixed in [hivecommons/hive#21916](https://github.com/hivecommons/hive/pull/21916)) | Betty answers in the window only; nothing is recorded, because a missing `speech` in the replies cannot be told apart from the hive's voice settings |
| Barge-in | nothing from the hive for the companion's own trigger ([#154](https://github.com/hivecommons/quorum-companion/issues/154)), which runs on the companion's `QUORUM_BARGE_IN` flag alone. Quorum's older `cancel_speech` path needs hive v6.103.1 or later (it relays the cancel) with `QUORUM_BARGE_IN` set on the hive's quorum too. That path also needs a quorum that has the trigger, and the quorum side ([hivecommons/quorum#162](https://github.com/hivecommons/quorum/pull/162), [#163](https://github.com/hivecommons/quorum/pull/163)) is in no tagged quorum release yet, the newest being v0.7.4 ([hivecommons/hive#21473](https://github.com/hivecommons/hive/issues/21473)) | the companion's trigger is unaffected by the hive; without the quorum flag, quorum never sends `cancel_speech` |
| Early end of turn (smart-turn) | hive v6.103.0 or later, which serves the turn route ([hivecommons/hive#22308](https://github.com/hivecommons/hive/issues/22308)) | one `capability` line (`report turn`) per session; turns end at the usual pause |
| Local transcription (text segments) | a hive that serves the text-segment route on a quorum with `QUORUM_COMPANION_TEXT_SEGMENTS` on (off by default) — no hive release serves the route yet (every hive answers "no such route"), and the quorum side ([hivecommons/quorum#176](https://github.com/hivecommons/quorum/pull/176)) is in no tagged quorum release either, so this feature cannot work through any released hive yet ([hivecommons/hive#21410](https://github.com/hivecommons/hive/issues/21410)) | one `capability` line (`text segment`) per session, and each segment is refused with a warning; the meeting gets nothing from this person |

For support, [runbooks/feature-missing.md](runbooks/feature-missing.md) turns "Betty doesn't chime or speak" into a lookup.

## Betty's voice (virtual microphone)

Betty can also speak in a call, but only when you allow it for that meeting and only through a virtual microphone you installed yourself. The companion never installs, bundles or configures an audio driver.

1. Install a virtual audio device: on macOS [BlackHole](https://github.com/ExistentialAudio/BlackHole) (2ch is enough), on Windows [VB-CABLE](https://vb-audio.com/Cable/), on Linux a PipeWire virtual sink, for example `pactl load-module module-null-sink sink_name=betty sink_properties=device.description=Betty` (its monitor is the microphone side).
2. In the companion's **Settings**, under **Betty's voice**, choose that device in **Speak through** (virtual devices are listed first; **Refresh** lists them again). The choice is stored as `speech_device` in the settings file.
3. Route your own microphone into the same device, and pick the result as your microphone in the meeting app, as in [Wiring your microphone and Betty together](#wiring-your-microphone-and-betty-together) below. Without this step the meeting hears Betty but no longer hears you.
4. In the consent prompt, tick **Let Betty speak in this call**. It is off every time the prompt opens and is never remembered; without a chosen device it is disabled. Only then does the companion tell the hive that speech is allowed for this meeting (`speech_allowed: true`).

The hive speaks a short disclosure that an AI assistant is speaking through your microphone before Betty's first spoken line, and the companion always plays clips strictly one at a time in the order they arrive, so the disclosure comes first. Each clip is played only into the chosen device (never on your speakers), its text appears in the window marked "(spoken)", and it is reported to the hive as played or failed. When a person starts talking over Betty, the hive can cancel the clip that is playing (`cancel_speech` in the replies poll): the companion stops it at once, drops it if it is still queued, ignores a clip that already finished, and does not report a cancelled clip as played or failed. The companion learns of a cancel with its next replies poll, so playback stops within about two seconds (the poll interval) plus the request time. The companion can also stop the clip itself, without waiting for the poll — see "Barge-in (off by default)" below. Anything not played (no tick, no device, the device is gone, playback failed, or you pressed **Stop**) is reported failed and Betty answers in the window instead. It needs capture helpers with the `outputs` and `play` modes and a hive that sends spoken replies; with older ones the device list stays empty and Betty only writes (see [Hive compatibility](#hive-compatibility)).

**Barge-in (off by default).** When a person talks over Betty, the clip she is playing stops and the rest of the reply arrives in the companion window as text. The companion detects it itself ([#154](https://github.com/hivecommons/quorum-companion/issues/154), decided as its option A): set `QUORUM_BARGE_IN=1` (or `true`) in the companion's environment, and while a clip plays, Silero speech detection — the same on-device model the speech filter uses — watches the meeting app's audio, the `call` channel, which carries the other participants and never Betty's own voice, so her playback cannot echo into it. It takes confirmed speech (a quarter of a second of it, gaps bridged, counted only while a clip is playing) to stop the clip, so a cough or a door closing does not cut her off, and the stopped clip is reported as cut short so the hive falls back to text — the same thing that happens when you press **Stop**. Nothing is needed from the hive. Quorum's own `cancel_speech` cancel still works beside it with `QUORUM_BARGE_IN` set on both sides, but the companion's trigger does not need it: quorum's energy-based trigger was the one that false-fired on echo and noise, which is why the feature stayed off. Off by default until the consented real-fixture scorecard ([#148](https://github.com/hivecommons/quorum-companion/issues/148)) and a dogfood real-call report judge the trigger; see "Barge-in (off by default)" in [docs/design.md](docs/design.md).

### Wiring your microphone and Betty together

A meeting app takes one microphone. Once that is the virtual device, the meeting hears only what is played into the device, so your real microphone has to reach it as well. The companion does not do this for you: it plays Betty's clips into the device and nothing else, and it never changes your audio setup. Each recipe below uses only the operating system's own tools and the device from step 1.

Keep your real microphone as the system's **default** input on every platform. The companion records your voice for Betty from the default input, so if the virtual device (or the macOS aggregate device) became the default, the companion would also hear Betty's own clips. Change only the meeting app's microphone.

- **macOS: an aggregate device.** Open **Audio MIDI Setup**, press **+**, choose **Create Aggregate Device**, and tick your real microphone first, then **BlackHole 2ch**. Set **Clock Source** to your microphone and tick **Drift Correction** for BlackHole. Rename it, for example "Me + Betty", and pick it as the microphone in the meeting app. Meeting apps differ in which input channels of a multi-channel device they use. So before a real call, check in the meeting app's own microphone test that it still hears you through "Me + Betty" (**Test Betty's voice**, below, plays a clip for this). Then check that the other participant hears Betty's first spoken line (the disclosure). If an app hears you but never Betty, it reads only the first channel, and this recipe does not work with it yet: say so on [#176](https://github.com/hivecommons/quorum-companion/issues/176).
- **Windows: "Listen to this device".** Open the classic Sound control panel (`mmsys.cpl`), go to **Recording**, open your real microphone's **Properties**, then on the **Listen** tab tick **Listen to this device** and set **Playback through this device** to **CABLE Input (VB-Audio Virtual Cable)**. In the meeting app pick **CABLE Output** as the microphone. VB-CABLE's installer can make CABLE Input or CABLE Output a default device: on **Playback** and **Recording**, check that your speakers and your real microphone are still the default device and the default communications device.
- **Linux: a PipeWire loopback.** Feed the default source into the `betty` sink: `pactl load-module module-loopback source=$(pactl get-default-source) sink=betty latency_msec=20` (keep the module number it prints). In the meeting app pick **Monitor of Betty** as the microphone. The null sink plays nowhere, so you do not hear yourself.

The meeting app now hears you and Betty through one microphone, so its mute button mutes both of you. To undo the wiring, pick your real microphone in the meeting app again. Then delete the aggregate device on macOS, untick **Listen to this device** on Windows, or on Linux run `pactl unload-module` with the loopback's and then the sink's module numbers (the loopback first, so your microphone is never moved to your speakers).

**Test Betty's voice.** Before a call that matters, open your meeting app's own microphone test, then press **Test Betty's voice** in **Settings**, under **Betty's voice**. It plays Betty's listening chime three times into the device picked in **Speak through** (saved or not), and nothing else: not on your speakers, and nothing is sent to your hive. The meeting app's microphone meter should move for the three chimes and for your own voice. If it moves only for your voice, the meeting app is not using the virtual device (or, on macOS, reads only the aggregate device's first channel); if it moves only for the chimes, your microphone is not routed into the device. The test is refused while Betty is listening to a call, so it never plays into a meeting where you did not tick **Let Betty speak in this call**. The meter shows that the route works on this computer; a short test call with someone else is still the only way to hear what the other side hears. A guided setup is not built; see "Betty's voice setup" in [docs/design.md](docs/design.md#bettys-voice-setup).

## Install (macOS)

The app is **ad-hoc signed, not notarized** (the project has no Apple Developer ID), so macOS asks once before it opens it.

- Homebrew: `brew install --cask hivecommons/hive/quorum-companion`
- Or download the `.dmg` (or `.zip`) from [Releases](https://github.com/hivecommons/quorum-companion/releases) and drag **Quorum Companion** to Applications.

First launch:

1. Open the app. macOS says it cannot verify the developer. Open **System Settings, Privacy & Security**, scroll to the message about Quorum Companion and click **Open Anyway**, then confirm.
2. When you first let Betty listen, macOS asks for **Microphone** and **Screen & System Audio Recording** (the companion captures only audio; ScreenCaptureKit is the API macOS provides for one app's audio). Allow both; you may need to reopen the app after granting Screen & System Audio Recording.
3. In the dashboard of your hive, create a companion token, then paste the hive URL and the token into the companion's **Settings**.
4. Still in **Settings**, press **Test connection** under the hive URL and token: it should answer **Connected** with your hive's consent-notice version. It asks your hive the same question a call starts with (and starts nothing), so a wrong URL or a refused token says so there, before it can fail a call.
5. The companion notices a call only while it is running, and it does not start itself at login: launch it before a call you want Betty on (see [Residency decision](docs/design.md#residency-decision) in the design doc).

**After an update** macOS may ask for Screen & System Audio Recording again: an ad-hoc signature changes with every build, and macOS ties the permission to the signature. Releases signed with the project's stable self-signed certificate keep the permission; see [docs/design.md](docs/design.md#signing-and-permissions). If the permission looks granted but capture fails, run `tccutil reset ScreenCapture dev.hivecommons.quorum-companion` and allow it again.

## Install (Windows)

The app is **unsigned** (the project has no code-signing certificate), so Windows SmartScreen warns once.

- Download `QuorumCompanion-X.Y.Z-windows-x64.msi` from [Releases](https://github.com/hivecommons/quorum-companion/releases) and run it, or unzip the portable `.zip` anywhere and run `Quorum Companion.exe` (keep `quorum-capture.exe` next to it). It needs the WebView2 runtime, which Windows 10 and 11 normally have.
- SmartScreen says "Windows protected your PC": click **More info**, then **Run anyway**.
- Microphone: **Settings, Privacy & security, Microphone** must allow **Let desktop apps access your microphone**. Capturing the meeting app's audio needs no permission (process loopback is limited to that app's process tree), but it needs Windows 10 version 2004 (build 19041) or later.
- In the dashboard of your hive, create a companion token, then paste the hive URL and the token into the companion's **Settings**. Press **Test connection** there: it should answer **Connected** with your hive's consent-notice version. It asks your hive the same question a call starts with (and starts nothing), so a wrong URL or a refused token says so there, before it can fail a call.
- The companion notices a call only while it is running, and it does not start itself at login: launch it before a call you want Betty on (see [Residency decision](docs/design.md#residency-decision) in the design doc).

On Windows the app id the companion shows and passes to the capture helper is the meeting app's executable (`zoom.exe`, `ms-teams.exe`, `chrome.exe`, ...). The helper captures the top-level process of that executable with its whole process tree, so a browser's audio service and new Teams' WebView2 processes are included. If you run two separate instances of a browser, the one using the microphone is chosen.

## Building

CI builds every pull request on macOS (`scripts/build-macos.sh`: the Swift capture helper with `swiftc`, the icons, then `tauri build`) and uploads the `.dmg`, and on Windows (`scripts/build-windows.sh`: the Rust capture helper in `capture/windows`, the icons, then `tauri build --bundles msi`) and uploads the `.msi`. The Windows helper's pure logic (resampler, PCM conversion, process-tree selection, call detection) is unit-tested on both runners with `cargo test` in `capture/windows`. Tags `v*` publish one release (`release.yml`) with the macOS `.dmg`/`.zip`, the Windows `.msi`/`.zip`, the Linux `.deb`/AppImage and a single `SHA256SUMS`; a failed Windows or Linux job does not block the macOS assets. To exercise the packaging without publishing anything, run the release workflow by hand (Actions, release, Run workflow) or open a PR touching it. A hand run builds every platform, macOS included — it is where the `release-macos` artifact for unreleased features comes from — while a PR dry run builds only the Windows and Linux jobs; both keep their files as 7-day workflow artifacts. To cut one, follow [runbooks/release-cut.md](runbooks/release-cut.md); if a published release turns out to be bad, follow [runbooks/release-rollback.md](runbooks/release-rollback.md). If a call is captured but the hive gets no audio, follow [runbooks/capture-not-streaming.md](runbooks/capture-not-streaming.md).

## Linux (prototype)

Status: **experimental prototype, not yet verified on a real call** (see [Verify on Linux](docs/verify-linux.md) and report results or ask for it in a [platform verification issue](https://github.com/hivecommons/quorum-companion/issues/new?template=platform-verification.yml); x86_64; any desktop running PipeWire with WirePlumber, e.g. Ubuntu 22.10+, Debian 12+, Fedora 34+). The window, the consent prompt, the "Betty is listening" indicator, **Copy notice** and **Stop** are the same as on macOS.

- Install the `.deb` from [Releases](https://github.com/hivecommons/quorum-companion/releases) (`sudo apt install ./QuorumCompanion-X.Y.Z-linux-x64.deb`, which pulls in `pipewire-bin` and `pulseaudio-utils`), or make the AppImage executable and run it (it needs `pw-dump`, `pw-record` and, for the fallback, `parec` and `pactl` from the system).
- Call audio: the companion records **only the meeting app's own output stream** (PipeWire per-node capture: `pw-record --target <the app's stream node>`), never the whole speaker mix and with no virtual device. Where `pw-record` cannot do that (an older PipeWire such as 0.3.48, or a session manager that refuses the link) it records the same stream through pipewire-pulse (`parec --monitor-stream=<the app's sink-input>`). The microphone is the default source.
- Call detection: a meeting app (see [Supported meeting apps](#supported-meeting-apps)) has a running PipeWire recording stream, i.e. it uses the microphone. The app id the window shows is the executable name (`zoom`, `teams-for-linux`, `chrome`, ...).
- The companion token is kept in the **Secret Service** keyring (GNOME Keyring, KWallet with its Secret Service enabled, or KeePassXC), one entry per hive URL under the service `dev.hivecommons.quorum-companion`. Without a Secret Service provider (some minimal window-manager setups), saving the token fails with an error; install and unlock one (for example `gnome-keyring`) first. Settings are in `~/.config/dev.hivecommons.quorum-companion/`.
- CI builds the `.deb` and the AppImage on Ubuntu 22.04 (`scripts/build-linux.sh`: the Rust helper in `capture/linux`, the icons, then `tauri build --bundles deb,appimage`) and unit-tests the helper's platform-independent logic (resampler, framing, app lookup, stream choice, detection). Design notes: [docs/design.md](docs/design.md#linux-capture-module).

## License

Apache-2.0. Every commit needs a DCO sign-off (`git commit -s`); see [CONTRIBUTING.md](CONTRIBUTING.md).
