# Verify on Windows

Status of the Windows build: prototype, built in CI and shipped in every release, never run on a real call. This is the exact human procedure that verifies it. Do every step; record each result in the template at the end and paste it into a [platform verification issue](https://github.com/hivecommons/quorum-companion/issues/new?template=platform-verification.yml) (see [earlier reports](https://github.com/hivecommons/quorum-companion/issues?q=is%3Aissue+in%3Atitle+%22Platform+verification%22)). If you only want to use the companion on Windows, open the same form and say so: that request is what the maintainers wait for before investing further (the earlier tracker, [hivecommons/hive#18660](https://github.com/hivecommons/hive/issues/18660), was closed until someone asks).

## Setup

- A Windows 10 version 2004 (build 19041) or later, or Windows 11, x64 machine. Record the exact build (`winver`).
- A hive with the companion feature enabled, a companion token created in its dashboard, and a second person (or a second device) to join the test call.
- Get the build: a release `QuorumCompanion-X.Y.Z-windows-x64.msi` and its `.zip` from Releases, or, before a release exists, the `release-windows` artifact of a dry-run of the release workflow. Check the file against `SHA256SUMS` (`certutil -hashfile <file> SHA256`).
- Sections D (speech filter) and E (Betty's voice) test features that are not in the current release (v0.2.0; they are under "Unreleased" in the changelog). For them use the `release-windows` artifact of a dry run of the release workflow on current `main`, not a Releases build; on a v0.2.0 build record them as n/a. Three things outside those sections are unreleased too and are n/a on a v0.2.0 build: **Test connection** (step A3), the network outage (step B10 — the two-minute hold, gap notice and bounded Stop it tests) and the diagnostics log (step B9 and section G).
- Settings, Privacy & security, Microphone: "Let desktop apps access your microphone" is On.

## A. Install

1. Run the `.msi`. SmartScreen warns once: More info, Run anyway. The app installs and starts.
2. Also test the portable `.zip` once: unzip to a new folder, confirm `Quorum Companion.exe` and `quorum-capture.exe` sit together, run it.
3. In Settings enter the hive URL, your display name and the token, press **Test connection** (not in v0.2.0: on that build record n/a and just save; otherwise it should answer **Connected** with the consent-notice version; record the answer if it fails — a `cannot trust the hive's certificate` answer is its own finding, not a wrong URL: the hive was reached and its certificate is not from a public authority the companion trusts ([#282](https://github.com/hivecommons/quorum-companion/issues/282))); so is a `this hive cannot take this companion's audio` answer, a hive reporting a sample rate or chunk limit that does not match what the companion sends ([#365](https://github.com/hivecommons/quorum-companion/issues/365))), and save.
4. Open Credential Manager, Windows Credentials, Generic Credentials: an entry under `dev.hivecommons.quorum-companion` exists. Do not copy the secret into the issue. Restart the app: it still has the token (no re-entry).

## B. Zoom or new Teams desktop app (repeat per app)

1. Start a call with the second participant and unmute the microphone.
2. Within a few seconds the companion asks "Let Betty listen to this call?". Check that the prompt names the right app (`zoom.exe` or `ms-teams.exe`), not another running app.
3. Press Let Betty listen without ticking the consent box: nothing must be captured. Then, in the prompt's optional **Title** field, type a distinctive title (a capture with the field empty starts the same way — try that once in a later capture), tick the box and press Let Betty listen: the red "Betty is listening" indicator appears, and the hive's meeting panel shows the meeting under the title you typed.
4. Mid-call arrival: with the capture still running, have the second participant leave and rejoin the call. The capture continues and the indicator stays on — and telling the rejoiner is on you: the tick at the start covers the whole call, not the moment you pressed it, so tell them Betty is listening (**Copy notice** stays in the window beside Stop for exactly that; chat scrollback does not count). Record in the template's mid-call row that someone joined and was told ([#260](https://github.com/hivecommons/quorum-companion/issues/260)).
5. Both channels: the other person speaks (call channel) and you speak (mic channel). Both appear in the hive transcript as the right speaker. Play a sound in another app (a browser video): it must NOT appear in the transcript.
6. Betty's consent notice and replies appear in the companion window and in the hive meeting panel. Ask a question without saying her name and confirm the reply shows in both: on a current hive every line is answered directly, no wake word (a hive older than the README's "Direct answers and pause/resume (1:1 mode)" compatibility row keeps the name-gated contract and answers only lines that named her — record that under Notes, not as a fail). Time that question with a stopwatch, from finishing the spoken question to the reply appearing in the window, and record the seconds in the template's reply-latency row — the live loop's proposed bar ([#323](https://github.com/hivecommons/quorum-companion/issues/323); [design.md](design.md), "Live reply latency") is five seconds on the dogfood machine, amendable by the owners. Then the pause round-trip, still in the same capture: say "just listen" as a whole line — her acknowledgement "Got it, I'm listening." appears in the window and she goes quiet for the rest of the meeting, the transcript still recording and the window showing no pause state — until her name, "resume" or "I'm back" brings her back; ask again and she answers. Any participant can say the phrases; on an older hive they do nothing.
7. Stop: press Stop, confirm the indicator goes away and no more audio reaches the hive. Start again, then say "betty leave" in the call: capture ends the same way.
8. Leave the call: the prompt does not reappear.
9. Unrecognized app: with the app still running, let any app outside the supported list use the microphone briefly (a short Voice Recorder recording, for example; note which app). It is never offered as a call, and the diagnostics log (section G) gains one `unrecognized` line naming its executable — the only signal by which a supported app's renamed executable would surface, there being no telemetry ([#257](https://github.com/hivecommons/quorum-companion/issues/257)).
10. Network outage (once is enough, not per app): with a capture running and the other participant speaking, turn off Wi-Fi (or unplug the network) for two and a half minutes — past the two-minute hold ([#266](https://github.com/hivecommons/quorum-companion/issues/266)) — then reconnect. During the outage the window shows `cannot reach the hive; audio is held and sent in order when it is back` and, past the hold, `cannot reach the hive: <reason>`, while the capture keeps running. After the reconnect the backlog is sent, the window keeps a gap notice under the listening line for the rest of the call ("This call's record has a gap of …: audio lost while the hive could not be reached, sent as silence in its place"), and the hive's transcript is silent for the outage's span: the participant's words during it are missing, but the lines after the reconnect carry times about the outage's length after the last line before it — the timeline stays true — instead of following it at once ([#285](https://github.com/hivecommons/quorum-companion/issues/285)). The diagnostics log gains one `gap` summary line per channel (`N s of audio lost to a network outage sent as digital silence`). If you can pull the network a second time, also check Stop during the outage: with a capture running and the network still off, press **Stop** — the window returns to idle and says `Stopped. Nothing more is sent to your hive.` within a few seconds of the press, because the meeting-end request Stop waits on carries its own short deadline, not the 30 s request timeout every other request allows ([#376](https://github.com/hivecommons/quorum-companion/issues/376)); the diagnostics log gains one `end meeting` line, and the end is then retried in the background, so the meeting ends on the hive once the network is back ([#368](https://github.com/hivecommons/quorum-companion/issues/368)). If you cannot pull the network for that long, record n/a.
11. Detector death (once is enough, not per app; do it last, with no capture running): end the detect helper while the app runs, from Task Manager (**Details**, select `quorum-capture.exe`, **End task**) or `taskkill /F /IM quorum-capture.exe` in a terminal — with no capture running, the only `quorum-capture.exe` is the detect helper. The window shows `call detection stopped` with the helper's exit code (or `was stopped`), and the diagnostics log (section G) gains one `detector stopped` line (component `detect`, kind `internal`); a call started afterwards is not offered until the app is quit and reopened — reopen it before going on ([#361](https://github.com/hivecommons/quorum-companion/issues/361)). Not in v0.2.0: there the window stays silent.

## C. Browser Google Meet (Chrome and Edge)

1. Join a Meet in the browser with the microphone on.
2. The prompt names the browser executable (`chrome.exe` or `msedge.exe`). Accept and run steps B3 to B7.
3. Browsers use an audio helper process: confirm the call audio is still captured (process-tree capture), and a second browser window playing unrelated audio is not transcribed if it is a separate instance.

## D. Listening chime and speech filter (in one of the calls above)

Both are on by default; leave Settings as installed for the first pass.

1. Chime: ask a question — no wake word on a current hive, where any line is answered directly; on an older, name-gated hive say "Betty" in the line (the README's Hive compatibility). Just before she answers you hear her short two-note chime on your speakers or headset (the default output). Ask the other participant: they must NOT hear it in the call. Then turn off "Play Betty's listening chime" in Settings, save, ask again: no chime. Turn it back on. If you never hear it, note your hive's version: a hive that does not send the chime plays nothing (record n/a, not fail).
2. Speech filter, quiet speech: with "Clean up audio on this computer before sending it" on, speak a sentence quietly, about an arm's length from the microphone. It still appears in the hive transcript.
3. Speech filter, non-speech: say nothing for about 20 seconds while making steady non-speech noise near the microphone (typing, a fan, tapping the desk), then have the other participant do the same. No transcript line appears for that stretch.
4. Echo suppression, laptop speakers: still with "Clean up audio on this computer before sending it" on, take off any headset and play the call through the computer's speakers, so the microphone hears the other participant's voice as well as yours. Their lines appear in the hive transcript once, not twice, the microphone's repeat of the call is sent as digital silence ahead of the speech filter, switched with the same setting (built for [#201](https://github.com/hivecommons/quorum-companion/issues/201), decided on [#159](https://github.com/hivecommons/quorum-companion/issues/159)). Then say a sentence of your own while they are speaking, over that echo: your words still appear, your voice mixed with the echo is not a repeat of the call, so the window is kept. Speech much quieter than the echo can still be lost; record what you see either way. If you cannot run the call on speakers, record n/a.
5. Optional comparison: turn the filter off, save, start a new capture and repeat 2 and 3. Note any difference (for example noise transcribed as words). Turn it back on. The same switch also turns the echo suppression off, so with the call on speakers the other participant's lines may now appear twice, that is the unsuppressed echo, not a new defect; repeating step 4 here is its comparison.

## E. Betty's voice (spoken replies)

This exercises the `outputs` and `play` modes of `quorum-capture.exe` (WASAPI shared-mode playback into one endpoint). Use one of the calls above; Zoom is enough, a second app is welcome.

1. Install [VB-CABLE](https://vb-audio.com/Cable/) and reboot if its installer asks. In the companion's Settings, under Betty's voice, press Refresh: **CABLE Input** is listed (virtual devices first). Choose it in Speak through and save. Route your microphone into it: in the Sound control panel (`mmsys.cpl`), Recording, your real microphone, Properties, Listen, tick **Listen to this device** with **Playback through this device** set to **CABLE Input**. In the meeting app, choose **CABLE Output** as the microphone. On Playback and Recording, check that your speakers and your real microphone are still the default and default communications devices. Before asking Betty anything, check that the other participant still hears you through CABLE Output (README, "Wiring your microphone and Betty together").
2. Test the wiring before the first spoken call: with no capture running (press Stop first if one is), open the meeting app's own microphone test and press **Test Betty's voice** (not in v0.2.0: on that build record n/a) in Settings, under Betty's voice. Betty's listening chime plays three times into CABLE Input and nowhere else: the meeting app's meter (CABLE Output) moves for the three chimes and for your own voice, nothing plays on your speakers, and nothing is sent to your hive. If the meter moves only for your voice, the meeting app is not using CABLE Output as its microphone; if it moves only for the chimes, the **Listen to this device** routing is off.
3. Missing device: set Speak through back to "Nobody (Betty only writes)" and save. **Test Betty's voice** is refused (`Choose a device in Speak through first.`). When the consent prompt opens, "Let Betty speak in this call" is disabled. Choose CABLE Input again.
4. Unticked: accept the prompt (consent box ticked) without ticking "Let Betty speak in this call". While Betty is listening, **Test Betty's voice** is refused (`Betty is listening to a call. Stop it before you play the test sound.`) — a meeting whose speech tick is off must never get audio from the companion. Ask Betty a question: she answers in the window only, with no "(spoken)" mark, and nothing plays into the call. Stop.
5. Ticked: start again, this time ticking "Let Betty speak in this call" (it is never remembered; it is unticked each time the prompt opens). Ask Betty a question. The other participant hears, through your CABLE Output microphone, first a short disclosure that an AI assistant is speaking through your microphone and then Betty's reply. Neither plays on your own speakers. The reply's text appears in the companion window marked "(spoken)".
6. Played, not failed: after a spoken reply, Betty does not also post the same answer as an unspoken chat line in the window or the hive panel, and `%APPDATA%\dev.hivecommons.quorum-companion\diagnostics.log` has no new `speech` line.
7. Failure falls back to chat: while a spoken reply is playing (ask for a long answer), press Stop. Betty's answer still reaches you as text in the window or hive panel instead, and the diagnostics log may gain a `speech` line. Optionally, in a new capture with speech ticked, disable CABLE Input in Sound settings before asking: the reply arrives as text, not silence.
8. Afterwards, choose your real microphone again in the meeting app and untick **Listen to this device**.

## Not covered

"Verified" covers the steps above with the default settings. It does not cover the off-by-default toggles: "Detect a finished turn early (smart-turn)", "Transcribe on this computer and send text, not audio", and barge-in (`QUORUM_BARGE_IN`, tracked on [#154](https://github.com/hivecommons/quorum-companion/issues/154)), nor a "Speech detection sensitivity" other than the default 0.5. The echo suppression (the microphone's repeat of the call when it plays on the computer's speakers) is not one of the toggles: it is on with "Clean up audio" and is covered by the laptop-speakers step in section D above; a run on a headset does not exercise it (record n/a in the template). A report that also tries them is welcome under Notes: [Trying the off-by-default toggles](verify-toggles.md) gives the steps for each, what success and failure look like, and any hive settings they need (barge-in needs none).

## F. Failure notes

- If capture fails, note the exact on-screen error and whether `quorum-capture.exe` is running in Task Manager.
- Windows 10 below 2004 must show a clear unsupported message instead of a silent failure (optional check on an old build).

## G. Diagnostics

After the run (Stop pressed, call left), copy the newest lines of your diagnostics log into the report's Diagnostics row, so a fault that already left the window still reaches the report as the log's own line instead of a note from memory (PowerShell):

```
Get-Content "$env:APPDATA\dev.hivecommons.quorum-companion\diagnostics.log" -Tail 50
```

The log holds no meeting ids, participant names, transcript or reply text, audio, URLs or tokens by design, so pasting it into the issue is safe. The log accumulates across sessions and builds, so note the time you pressed Start and keep only the lines whose `at` timestamp (UTC) is after it; older lines are not from this run. A `capability` line is not a fault, and neither is an `unrecognized` line (section B9's check; it names an app that used the microphone without matching the supported list) or the `detector stopped` line the detector-death step itself causes. On a machine that has never logged anything the file does not exist yet, and the command above then reports a missing file: that is not a failure. If there are no lines from this run, or no file, record "empty" or "no file" rather than leaving the row out. On the issue form, paste the lines into its Diagnostics field (the results template's Diagnostics row can then just say "see the Diagnostics field").

## Results template (paste into a platform verification issue)

```
Windows verification
Companion version / source: (msi release X.Y.Z | dry-run artifact, run id)
Windows build (winver):
CPU: (x64 or Arm64 — the companion ships for x64; Windows on Arm is a recorded non-shipping architecture, see the README's "Status")
Hive URL host (no token):
Call language: (the language(s) spoken on the call, e.g. English — see the README's "Language scope")
Install .msi: pass/fail   portable .zip: pass/fail
Test connection (step A3): answered Connected pass/fail/n.a. (n.a. on v0.2.0) | if not, the exact answer:
Token in Credential Manager (dev.hivecommons.quorum-companion), survives restart: pass/fail
Zoom:  prompt names zoom.exe pass/fail | consent gate pass/fail | call channel pass/fail | mic channel pass/fail | other-app audio excluded pass/fail | Betty reply in window pass/fail | in hive panel pass/fail | Stop pass/fail | "betty leave" pass/fail
Teams: (same fields, ms-teams.exe)
Meet in Chrome: (same fields, chrome.exe)
Meet in Edge: (same fields, msedge.exe)
Reply latency (step B6, one timed question): seconds from the end of the spoken question to the reply in the window: (e.g. 4) | within the proposed bar (design.md, "Live reply latency") yes/no
Mid-call arrival (consent): did anyone join after the capture started yes/no | were they told Betty is listening yes/no/n.a. (see step B4)
Title (optional prompt field, step B3): typed title named the meeting in the hive's meeting panel pass/fail | capture with the field empty pass/fail
Unrecognized app (name): one `unrecognized` diagnostics line pass/fail/n.a. (n.a. on v0.2.0) | not offered as a call pass/fail
Network outage (2½ min, step B10; n.a. on v0.2.0): gap notice kept in window pass/fail/n.a. | transcript silent for the span, timeline true pass/fail/n.a. | one `gap` summary diagnostics line per channel pass/fail/n.a.
Stop during an outage (second run of step B10; n.a. on v0.2.0): window idle within a few seconds of the press pass/fail/n.a. | one `end meeting` diagnostics line pass/fail/n.a.
Detector death (step B11): `call detection stopped` in window pass/fail/n.a. (n.a. on v0.2.0) | one `detector stopped` diagnostics line pass/fail/n.a. | no call offered until reopened pass/fail/n.a.
Chime (app: ): heard before reply pass/fail/n.a. | not heard by other participant pass/fail | off in Settings silences it pass/fail
Direct answers and pause/resume (step B6): un-named question answered directly pass/fail | pause acknowledged, then quiet pass/fail | resume brings her back pass/fail (on a hive older than the README's 1:1 row answers stay name-gated and the phrases do nothing: record that, not fail)
Speech filter (on): quiet speech kept pass/fail | non-speech noise not transcribed pass/fail | filter-off comparison: (optional, what changed)
Echo suppression (laptop speakers): other participant once, not twice pass/fail/n.a. | own speech over echo kept pass/fail/n.a.
Betty's voice (app: , VB-CABLE version: ): CABLE Input listed pass/fail | own voice heard through CABLE Output (Listen) pass/fail | no device disables tick pass/fail | unticked answers in window only pass/fail | disclosure then reply heard by other participant pass/fail | not on own speakers pass/fail | "(spoken)" in window pass/fail | no duplicate chat line, no speech diagnostic pass/fail | Stop mid-reply falls back to text pass/fail
Test Betty's voice (step E2): meter moves for the chimes and own voice, nothing on own speakers pass/fail/n.a. (n.a. on v0.2.0) | refused with no device pass/fail | refused while Betty is listening pass/fail
Diagnostics (newest lines; the log holds no tokens or URLs by design): (this run's lines only; "empty" or "no file" if none; or "see the Diagnostics field")
Notes / errors:
Verdict: verified on a real call / not verified
```
