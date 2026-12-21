# Verify on macOS

Status of the macOS build: the v1 platform, the one every feature is built for, but never verified through a written procedure — its quality gates so far rest on synthetic fixtures, and no report of a verified real call has landed on any platform ([reports so far](https://github.com/hivecommons/quorum-companion/issues?q=is%3Aissue+in%3Atitle+%22Platform+verification%22)). The companion collects no telemetry by design, so these reports are the only way the project learns how it behaves on real calls. Until the first outside report, the maintainers and community members dogfood it: a small number of consented real calls per release cycle on their own hive meetings, run through this procedure and filed as a [platform verification issue](https://github.com/hivecommons/quorum-companion/issues/new?template=platform-verification.yml). One dogfood report per cycle is also the gate the off-by-default features (smart-turn [#148](https://github.com/hivecommons/quorum-companion/issues/148), barge-in [#154](https://github.com/hivecommons/quorum-companion/issues/154)) and the release that ships them ([#153](https://github.com/hivecommons/quorum-companion/issues/153)) wait for ([#177](https://github.com/hivecommons/quorum-companion/issues/177), decided there as its option A). The first session — the one consented call that also records the shared fixture and takes the resource-envelope measurement — is tracked with an owner and a target date on [#194](https://github.com/hivecommons/quorum-companion/issues/194) ([#193](https://github.com/hivecommons/quorum-companion/issues/193)).

This is the exact human procedure. Do every step; record each result in the template at the end and paste it into a [platform verification issue](https://github.com/hivecommons/quorum-companion/issues/new?template=platform-verification.yml). If you only want to use the companion on Windows or Linux, open the same form and say so: that request is what the maintainers wait for before investing further.

## Setup

- An Apple silicon Mac with macOS 14.2 or later. Record the exact version (`sw_vers`).
- A hive with the companion feature enabled, a companion token created in its dashboard, and a second person (or a second device) to join the test call.
- Get the build: the `.dmg` (or `.zip`) from Releases, or, for features not yet released, the `release-macos` artifact of a dry-run of the release workflow. Check the file against `SHA256SUMS` (`shasum -a 256 <file>`).
- Sections D (speech filter) and E (Betty's voice) test features that are not in the current release (v0.2.0; they are under "Unreleased" in the changelog). For them use the `release-macos` artifact of a dry run of the release workflow on current `main`, not a Releases build; on a v0.2.0 build record them as n/a.
- The app is ad-hoc signed and not notarized (the project has no Apple Developer ID), so Gatekeeper asks once per install. Nothing to prepare for that.

## A. Install

1. Homebrew: `brew install --cask hivecommons/hive/quorum-companion`; or download the `.dmg` from Releases and drag **Quorum Companion** to Applications. Either way macOS says once that it cannot verify the developer: **System Settings, Privacy & Security**, scroll to the message about Quorum Companion and click **Open Anyway**, then confirm.
2. In Settings enter the hive URL, your display name and the token, press **Test connection** (it should answer **Connected** with the consent-notice version; record the answer if it fails), and save.
3. Open Keychain Access and search for `dev.hivecommons.quorum-companion`: an entry exists whose account is the hive URL (one token per hive URL). Do not copy the secret into the issue. Restart the app: it still has the token (no re-entry).

## B. Zoom, Teams, Slack or Webex desktop app (repeat per app)

1. Start a call with the second participant, microphone unmuted.
2. Within a few seconds the companion asks "Let Betty listen to this call?" and names the right app (Zoom, Microsoft Teams, Slack or Webex; the hive records `zoom`, `teams`, `slack` or `webex`).
3. First capture only: macOS asks for **Microphone** and **Screen & System Audio Recording**. Allow both. If capture fails right after granting Screen & System Audio Recording, reopen the app and start again (record that under Notes, not as a fail).
4. Consent gate: press Let Betty listen without ticking the consent box: nothing must be captured. Then tick the box and press Let Betty listen: the red "Betty is listening" indicator appears.
5. Both channels: the other person speaks (call channel) and you speak (mic channel). Both appear in the hive transcript as the right speaker. Play a sound in another app (a different browser than the one in section C, or Music): it must NOT appear in the transcript.
6. Betty's consent notice and replies appear in the companion window and in the hive meeting panel. Ask Betty a question and confirm the reply shows in both.
7. Stop: press Stop, confirm the indicator goes away and no more audio reaches the hive. Start again, then say "betty leave" in the call: capture ends the same way.
8. Leave the call: the prompt does not reappear.

## C. Browser Google Meet (Safari, Chrome, Edge or Arc; at least one)

1. Join a Meet in the browser with the microphone on.
2. The prompt names the browser. Accept and run steps B4 to B7 (the hive records `browser`).
3. The capture filter is the whole browser app, not one tab: keep other tabs quiet during the call, and record under Notes whether audio from another tab appeared in the transcript anyway.

## D. Listening chime and speech filter (in one of the calls above)

Both are on by default; leave Settings as installed for the first pass.

1. Chime: say "Betty" and ask a question. Just before she answers you hear her short two-note chime on your speakers or headset (the default output). Ask the other participant: they must NOT hear it in the call. Then turn off "Play Betty's listening chime" in Settings, save, ask again: no chime. Turn it back on. If you never hear it, note your hive's version: a hive that does not send the chime plays nothing (record n/a, not fail).
2. Speech filter, quiet speech: with "Clean up audio on this computer before sending it" on, speak a sentence quietly, about an arm's length from the microphone. It still appears in the hive transcript.
3. Speech filter, non-speech: say nothing for about 20 seconds while making steady non-speech noise near the microphone (typing, a fan, tapping the desk), then have the other participant do the same. No transcript line appears for that stretch.
4. Optional comparison: turn the filter off, save, start a new capture and repeat 2 and 3. Note any difference (for example noise transcribed as words). Turn it back on.

## E. Betty's voice (spoken replies)

This exercises the `outputs` and `play` modes of `quorum-capture` (Core Audio playback into one device). Use one of the calls above; Zoom is enough, a second app is welcome.

1. Install [BlackHole 2ch](https://github.com/ExistentialAudio/BlackHole) (2ch is enough). In the companion's Settings, under Betty's voice, press Refresh: **BlackHole 2ch** is listed (virtual devices first). Choose it in Speak through and save. In the meeting app, choose **BlackHole 2ch** as the microphone.
2. Missing device: set Speak through back to "Nobody (Betty only writes)" and save. When the consent prompt opens, "Let Betty speak in this call" is disabled. Choose BlackHole 2ch again.
3. Unticked: accept the prompt (consent box ticked) without ticking "Let Betty speak in this call". Ask Betty a question: she answers in the window only, with no "(spoken)" mark, and nothing plays into the call. Stop.
4. Ticked: start again, this time ticking "Let Betty speak in this call" (it is never remembered; it is unticked each time the prompt opens). Ask Betty a question. The other participant hears, through the BlackHole 2ch microphone, first a short disclosure that an AI assistant is speaking through your microphone and then Betty's reply. Neither plays on your own speakers. The reply's text appears in the companion window marked "(spoken)".
5. Played, not failed: after a spoken reply, Betty does not also post the same answer as an unspoken chat line in the window or the hive panel, and `~/Library/Application Support/dev.hivecommons.quorum-companion/diagnostics.log` has no new `speech` line.
6. Failure falls back to chat: while a spoken reply is playing (ask for a long answer), press Stop. Betty's answer still reaches you as text in the window or hive panel instead, and the diagnostics log may gain a `speech` line. Optionally, in a new capture with speech ticked, remove the BlackHole driver before asking: the reply arrives as text, not silence.
7. Afterwards, choose your real microphone again in the meeting app.

## Not covered

"Verified" covers the steps above with the default settings. It does not cover the off-by-default toggles: "Detect a finished turn early (smart-turn)", "Transcribe on this computer and send text, not audio", and barge-in (`QUORUM_BARGE_IN`, tracked on [#154](https://github.com/hivecommons/quorum-companion/issues/154)), nor a "Speech detection sensitivity" other than the default 0.5. A report that also tries them is welcome under Notes: [Trying the off-by-default toggles](verify-toggles.md) gives the steps for each, what success and failure look like, and any hive settings they need (barge-in needs none).

## F. Failure notes

- If capture fails, note the exact on-screen error (the window shows the capture helper's own reason, for example a refused Screen & System Audio Recording permission) and whether `quorum-capture` appears in Activity Monitor.
- If a permission looks granted but capture still fails, run `tccutil reset ScreenCapture dev.hivecommons.quorum-companion` (and `tccutil reset Microphone dev.hivecommons.quorum-companion`), then allow it again.
- After an update macOS may ask for Screen & System Audio Recording again (an ad-hoc signature changes with every build); record it if it happens — it is known, not a fail.

## Results template (paste into a platform verification issue)

```
macOS verification
Companion version / source: (release X.Y.Z | dry-run artifact, run id)
macOS version (sw_vers) / Mac model:
Hive URL host (no token):
Install: brew cask / .dmg (which): pass/fail   Gatekeeper Open Anyway: pass/fail
Token in keychain (dev.hivecommons.quorum-companion), survives restart: pass/fail
App 1 (name): prompt names right app pass/fail | permissions asked (Microphone, Screen & System Audio) pass/fail | consent gate pass/fail | call channel pass/fail | mic channel pass/fail | other-app audio excluded pass/fail | Betty reply in window pass/fail | in hive panel pass/fail | Stop pass/fail | "betty leave" pass/fail
App 2 (name): (same fields)
Browser Meet (which browser): (same fields) | other-tab audio: (what happened)
Chime (app: ): heard before reply pass/fail/n.a. | not heard by other participant pass/fail | off in Settings silences it pass/fail
Speech filter (on): quiet speech kept pass/fail | non-speech noise not transcribed pass/fail | filter-off comparison: (optional, what changed)
Betty's voice (app: ): BlackHole 2ch listed pass/fail | no device disables tick pass/fail | unticked answers in window only pass/fail | disclosure then reply heard by other participant pass/fail | not on own speakers pass/fail | "(spoken)" in window pass/fail | no duplicate chat line, no speech diagnostic pass/fail | Stop mid-reply falls back to text pass/fail
Permission re-asked after update: yes/no/did not update
Notes / errors:
Verdict: verified on a real call / not verified
```
