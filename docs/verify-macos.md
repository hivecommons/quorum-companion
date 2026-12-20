# Verify on macOS

Status of the macOS build: the v1 platform, in daily use on real calls. The features under "Unreleased" in the changelog — above all the speech filter and Betty's voice — have not been verified on a real call on macOS either: they are on `main` only, and a Releases or Homebrew install (v0.2.0) lacks them. This is the exact human procedure that verifies them, the macOS counterpart of [Verify on Windows](verify-windows.md) and [Verify on Linux](verify-linux.md). Do every step on a build of current `main`; record each result in the template at the end and paste it into a [platform verification issue](https://github.com/hivecommons/quorum-companion/issues/new?template=platform-verification.yml) (see [earlier reports](https://github.com/hivecommons/quorum-companion/issues?q=is%3Aissue+in%3Atitle+%22Platform+verification%22)). If you only want to use the companion on macOS, you need nothing from this form: macOS is the supported platform, and what a report adds is the real-call checklist for the features about to ship.

## Setup

- An Apple silicon Mac with macOS 14.2 or later (Intel Macs are not in v1). Record the exact version (`sw_vers`) and the chip (About This Mac).
- A hive with the companion feature enabled, a companion token created in its dashboard, and a second person (or a second device) to join the test call.
- Get the build: a release `QuorumCompanion-X.Y.Z-macos-arm64.dmg` and its `.zip` from Releases, checked against `SHA256SUMS` (`shasum -a 256 -c`).
- Sections D (speech filter) and E (Betty's voice) test features that are not in the current release (v0.2.0; they are under "Unreleased" in the changelog). The release workflow builds macOS only for tags, so for them use the `quorum-companion-macos-arm64` artifact of a CI run on current `main` (Actions, ci, the latest successful run on the `main` branch; a bare `.dmg` kept 14 days), or a local build (`scripts/build-macos.sh`, see [CONTRIBUTING.md](../CONTRIBUTING.md)); on a v0.2.0 build record them as n/a. The chime (D1) is in v0.2.0 and can be checked on either build.
- The app is ad-hoc signed and not notarized, so macOS asks once before it opens (below), and it asks for **Microphone** and **Screen & System Audio Recording** the first time Betty listens (the companion captures only audio; ScreenCaptureKit is the API macOS provides for one app's audio).

## A. Install and token

1. Open the `.dmg` and drag **Quorum Companion** to Applications. First launch: macOS says it cannot verify the developer. Open **System Settings, Privacy & Security**, scroll to the message about Quorum Companion and click **Open Anyway**, then confirm. The app starts.
2. Also test the `.zip` once: unzip it to a new folder, confirm the app is complete (`Quorum Companion.app/Contents/MacOS/quorum-capture` exists), and run it from there.
3. In Settings enter the hive URL, your display name and the token, and save.
4. Open Keychain Access: an item under `dev.hivecommons.quorum-companion` exists, one per hive URL (the account is the hive URL). Do not copy the secret into the issue. Restart the app: it still has the token (no re-entry).

## B. Zoom or new Teams desktop app (repeat per app)

1. Start a call with the second participant and unmute the microphone.
2. Within a few seconds the companion asks "Let Betty listen to this call?". Check that the prompt names the right app (Zoom, Microsoft Teams), not another running app.
3. The first time, macOS asks for **Microphone** and **Screen & System Audio Recording**: allow both, and reopen the app if capture does not start after granting Screen & System Audio Recording.
4. Press Let Betty listen without ticking the consent box: nothing must be captured. Then tick the box and press Let Betty listen: the red "Betty is listening" indicator appears.
5. Both channels: the other person speaks (call channel) and you speak (mic channel). Both appear in the hive transcript as the right speaker. Play a sound in another app (Music, or a browser video): it must NOT appear in the transcript.
6. Betty's consent notice and replies appear in the companion window and in the hive meeting panel. Ask Betty a question and confirm the reply shows in both.
7. Stop: press Stop, confirm the indicator goes away and no more audio reaches the hive. Start again, then say "betty leave" in the call: capture ends the same way.
8. Leave the call: the prompt does not reappear.

## C. Browser Google Meet (Chrome and Safari)

1. Join a Meet in the browser with the microphone on.
2. The prompt names the browser (Google Chrome or Safari; Arc is welcome too). Accept and run steps B4 to B7.
3. The capture filter is the whole browser app, helper processes included (Safari plays its audio in WebKit helper processes): confirm the call audio is still captured. Unlike on Windows, a second window of the same browser playing unrelated audio is part of that app's audio and is expected to be transcribed too; record what you actually see under Notes. Audio from other apps stays excluded (B5).

## D. Listening chime and speech filter (in one of the calls above)

Both are on by default; leave Settings as installed for the first pass.

1. Chime: say "Betty" and ask a question. Just before she answers you hear her short two-note chime on your speakers or headset (the default output). Ask the other participant: they must NOT hear it in the call. Then turn off "Play Betty's listening chime" in Settings, save, ask again: no chime. Turn it back on. If you never hear it, note your hive's version: a hive that does not send the chime plays nothing (record n/a, not fail).
2. Speech filter, quiet speech: with "Clean up audio on this computer before sending it" on, speak a sentence quietly, about an arm's length from the microphone. It still appears in the hive transcript.
3. Speech filter, non-speech: say nothing for about 20 seconds while making steady non-speech noise near the microphone (typing, a fan, tapping the desk), then have the other participant do the same. No transcript line appears for that stretch.
4. Optional comparison: turn the filter off, save, start a new capture and repeat 2 and 3. Note any difference (for example noise transcribed as words). Turn it back on.

## E. Betty's voice (spoken replies)

This exercises the `outputs` and `play` modes of the helper inside the app (`Quorum Companion.app/Contents/MacOS/quorum-capture`; it plays into one chosen Core Audio device by its UID and never the default output). Use one of the calls above; Zoom is enough, a second app is welcome.

1. Install [BlackHole](https://github.com/ExistentialAudio/BlackHole) (2ch is enough) and let its installer finish. In the companion's Settings, under Betty's voice, press Refresh: **BlackHole 2ch** is listed (virtual devices first). Choose it in Speak through and save. In the meeting app, choose **BlackHole 2ch** as the microphone.
2. Missing device: set Speak through back to "Nobody (Betty only writes)" and save. When the consent prompt opens, "Let Betty speak in this call" is disabled. Choose BlackHole 2ch again.
3. Unticked: accept the prompt (consent box ticked) without ticking "Let Betty speak in this call". Ask Betty a question: she answers in the window only, with no "(spoken)" mark, and nothing plays into the call. Stop.
4. Ticked: start again, this time ticking "Let Betty speak in this call" (it is never remembered; it is unticked each time the prompt opens). Ask Betty a question. The other participant hears, through your BlackHole 2ch microphone, first a short disclosure that an AI assistant is speaking through your microphone and then Betty's reply. Neither plays on your own speakers. The reply's text appears in the companion window marked "(spoken)".
5. Played, not failed: after a spoken reply, Betty does not also post the same answer as an unspoken chat line in the window or the hive panel, and `~/Library/Application Support/dev.hivecommons.quorum-companion/diagnostics.log` has no new `speech` line.
6. Failure falls back to chat: while a spoken reply is playing (ask for a long answer), press Stop. Betty's answer still reaches you as text in the window or hive panel instead, and the diagnostics log may gain a `speech` line.
7. Afterwards, choose your real microphone again in the meeting app.

## Not covered

"Verified" covers the steps above with the default settings. It does not cover the off-by-default toggles: "Detect a finished turn early (smart-turn)", "Transcribe on this computer and send text, not audio", and barge-in (`QUORUM_BARGE_IN`, tracked on [#154](https://github.com/hivecommons/quorum-companion/issues/154)), nor a "Speech detection sensitivity" other than the default 0.5. A report that also tries them is welcome under Notes.

## F. Failure notes

- If capture fails, note the exact on-screen error (the window shows the capture helper's own reason, for example a refused Screen & System Audio Recording permission) and whether `quorum-capture` is running in Activity Monitor.
- After an update macOS may ask for Screen & System Audio Recording again: an ad-hoc signature changes with every build, and macOS ties the permission to the signature. If the permission looks granted but capture fails, run `tccutil reset ScreenCapture dev.hivecommons.quorum-companion` and allow it again (see the README, "After an update").
- If Betty could not speak, the window names the reason and the reply still arrives as text; that is a playback fault, not a capture fault.

## Results template (paste into a platform verification issue)

```
macOS verification
Companion version / source: (release X.Y.Z | CI artifact, run id | local build)
macOS version (sw_vers) / chip:
Install .dmg: pass/fail   portable .zip: pass/fail
Token in keychain (dev.hivecommons.quorum-companion), survives restart: pass/fail
Permissions asked on first capture (Microphone, Screen & System Audio Recording): pass/fail
Zoom:  prompt names Zoom pass/fail | consent gate pass/fail | call channel pass/fail | mic channel pass/fail | other-app audio excluded pass/fail | Betty reply in window pass/fail | in hive panel pass/fail | Stop pass/fail | "betty leave" pass/fail
Teams: (same fields)
Meet in Chrome: (same fields)
Meet in Safari: (same fields, plus: other-window audio of the same browser transcribed yes/no)
Chime (app: ): heard before reply pass/fail/n.a. | not heard by other participant pass/fail | off in Settings silences it pass/fail
Speech filter (on): quiet speech kept pass/fail | non-speech noise not transcribed pass/fail | filter-off comparison: (optional, what changed)
Betty's voice (app: , BlackHole 2ch): BlackHole 2ch listed pass/fail | no device disables tick pass/fail | unticked answers in window only pass/fail | disclosure then reply heard by other participant pass/fail | not on own speakers pass/fail | "(spoken)" in window pass/fail | no duplicate chat line, no speech diagnostic pass/fail | Stop mid-reply falls back to text pass/fail
Notes / errors:
Verdict: verified on a real call / not verified
```
