# Verify on macOS

Status of the macOS build: the v1 platform, the one every feature is built for, but never verified through a written procedure — its quality gates so far rest on synthetic fixtures, and no report of a verified real call has landed on any platform ([reports so far](https://github.com/hivecommons/quorum-companion/issues?q=is%3Aissue+in%3Atitle+%22Platform+verification%22)). The companion collects no telemetry by design, so these reports are the only way the project learns how it behaves on real calls. Until the first outside report, the maintainers and community members dogfood it: a small number of consented real calls per release cycle on their own hive meetings, run through this procedure and filed as a [platform verification issue](https://github.com/hivecommons/quorum-companion/issues/new?template=platform-verification.yml). One dogfood report per cycle is also the gate the off-by-default features (smart-turn [#148](https://github.com/hivecommons/quorum-companion/issues/148), barge-in [#154](https://github.com/hivecommons/quorum-companion/issues/154)) and the release that ships them ([#153](https://github.com/hivecommons/quorum-companion/issues/153)) wait for ([#177](https://github.com/hivecommons/quorum-companion/issues/177), decided there as its option A). Every cycle's session is a tracked item of its own, opened by the release-cut runbook as the cycle's first act ([#237](https://github.com/hivecommons/quorum-companion/issues/237)). The first session — the one consented call that also records the shared fixture and takes the resource-envelope measurement — is tracked with an owner and a target date on [#194](https://github.com/hivecommons/quorum-companion/issues/194) ([#193](https://github.com/hivecommons/quorum-companion/issues/193)); how that call produces the fixture's audio file, which the companion itself keeps none of, is [section G](#g-recording-the-shared-fixture-the-194-session).

This is the exact human procedure. Do every step; record each result in the template at the end and paste it into a [platform verification issue](https://github.com/hivecommons/quorum-companion/issues/new?template=platform-verification.yml). If you only want to use the companion on Windows or Linux, open the same form and say so: that request is what the maintainers wait for before investing further.

## Setup

- An Apple silicon Mac with macOS 14.2 or later. Record the exact version (`sw_vers`).
- A hive with the companion feature enabled, a companion token created in its dashboard, and a second person (or a second device) to join the test call.
- Get the build: the `.dmg` (or `.zip`) from Releases, or, for features not yet released, the `release-macos` artifact of a dry-run of the release workflow. Check the file against `SHA256SUMS` (`shasum -a 256 <file>`).
- Sections D (speech filter) and E (Betty's voice) test features that are not in the current release (v0.2.0; they are under "Unreleased" in the changelog). For them use the `release-macos` artifact of a dry run of the release workflow on current `main`, not a Releases build; on a v0.2.0 build record them as n/a. Two things outside those sections are unreleased too and are n/a on a v0.2.0 build: **Test connection** (step A2) and the diagnostics log (step B10 and section H).
- The app is ad-hoc signed and not notarized (the project has no Apple Developer ID), so Gatekeeper asks once per install. Nothing to prepare for that.

## A. Install

1. Homebrew: `brew install --cask hivecommons/hive/quorum-companion`; or download the `.dmg` from Releases and drag **Quorum Companion** to Applications. Either way macOS says once that it cannot verify the developer: **System Settings, Privacy & Security**, scroll to the message about Quorum Companion and click **Open Anyway**, then confirm.
2. In Settings enter the hive URL, your display name and the token, press **Test connection** (not in v0.2.0: on that build record n/a and just save; otherwise it should answer **Connected** with the consent-notice version; record the answer if it fails — a `cannot trust the hive's certificate` answer is its own finding, not a wrong URL: the hive was reached and its certificate is not from a public authority the companion trusts ([#282](https://github.com/hivecommons/quorum-companion/issues/282))), and save.
3. Open Keychain Access and search for `dev.hivecommons.quorum-companion`: an entry exists whose account is the hive URL (one token per hive URL). Do not copy the secret into the issue. Restart the app: it still has the token (no re-entry).

## B. Zoom, Teams, Slack or Webex desktop app (repeat per app)

1. Start a call with the second participant, microphone unmuted.
2. Within a few seconds the companion asks "Let Betty listen to this call?" and names the right app (Zoom, Microsoft Teams, Slack or Webex; the hive records `zoom`, `teams`, `slack` or `webex`).
3. First capture only: macOS asks for **Microphone** and **Screen & System Audio Recording**. Allow both. If capture fails right after granting Screen & System Audio Recording, reopen the app and start again (record that under Notes, not as a fail).
4. Consent gate: press Let Betty listen without ticking the consent box: nothing must be captured. Then, in the prompt's optional **Title** field, type a distinctive title (a capture with the field empty starts the same way — try that once in a later capture), tick the box and press Let Betty listen: the red "Betty is listening" indicator appears, and the hive's meeting panel shows the meeting under the title you typed.
5. Mid-call arrival: with the capture still running, have the second participant leave and rejoin the call. The capture continues and the indicator stays on — and telling the rejoiner is on you: the tick at the start covers the whole call, not the moment you pressed it, so tell them Betty is listening (**Copy notice** stays in the window beside Stop for exactly that; chat scrollback does not count). Record in the template's mid-call row that someone joined and was told ([#260](https://github.com/hivecommons/quorum-companion/issues/260)).
6. Both channels: the other person speaks (call channel) and you speak (mic channel). Both appear in the hive transcript as the right speaker. Play a sound in another app (a different browser than the one in section C, or Music): it must NOT appear in the transcript.
7. Betty's consent notice and replies appear in the companion window and in the hive meeting panel. Ask Betty a question and confirm the reply shows in both.
8. Stop: press Stop, confirm the indicator goes away and no more audio reaches the hive. Start again, then say "betty leave" in the call: capture ends the same way.
9. Leave the call: the prompt does not reappear.
10. Unrecognized app: with the app still running, let any app outside the supported list use the microphone briefly (a short Voice Memos recording, for example; note which app). It is never offered as a call, and the diagnostics log (section H) gains one `unrecognized` line naming it — the only signal by which a supported app's renamed bundle id would surface, there being no telemetry ([#257](https://github.com/hivecommons/quorum-companion/issues/257)).

## C. Browser Google Meet (Safari, Chrome, Edge or Arc; at least one)

1. Join a Meet in the browser with the microphone on.
2. The prompt names the browser. Accept and run steps B4 to B8 (the hive records `browser`).
3. The capture filter is the whole browser app, not one tab: keep other tabs quiet during the call, and record under Notes whether audio from another tab appeared in the transcript anyway.

## D. Listening chime and speech filter (in one of the calls above)

Both are on by default; leave Settings as installed for the first pass.

1. Chime: say "Betty" and ask a question. Just before she answers you hear her short two-note chime on your speakers or headset (the default output). Ask the other participant: they must NOT hear it in the call. Then turn off "Play Betty's listening chime" in Settings, save, ask again: no chime. Turn it back on. If you never hear it, note your hive's version: a hive that does not send the chime plays nothing (record n/a, not fail).
2. Speech filter, quiet speech: with "Clean up audio on this computer before sending it" on, speak a sentence quietly, about an arm's length from the microphone. It still appears in the hive transcript.
3. Speech filter, non-speech: say nothing for about 20 seconds while making steady non-speech noise near the microphone (typing, a fan, tapping the desk), then have the other participant do the same. No transcript line appears for that stretch.
4. Echo suppression, laptop speakers: still with "Clean up audio on this computer before sending it" on, take off any headset and play the call through the computer's speakers, so the microphone hears the other participant's voice as well as yours. Their lines appear in the hive transcript once, not twice, the microphone's repeat of the call is sent as digital silence ahead of the speech filter, switched with the same setting (built for [#201](https://github.com/hivecommons/quorum-companion/issues/201), decided on [#159](https://github.com/hivecommons/quorum-companion/issues/159)). Then say a sentence of your own while they are speaking, over that echo: your words still appear, your voice mixed with the echo is not a repeat of the call, so the window is kept. Speech much quieter than the echo can still be lost; record what you see either way. If you cannot run the call on speakers, record n/a.
5. Optional comparison: turn the filter off, save, start a new capture and repeat 2 and 3. Note any difference (for example noise transcribed as words). Turn it back on. The same switch also turns the echo suppression off, so with the call on speakers the other participant's lines may now appear twice, that is the unsuppressed echo, not a new defect; repeating step 4 here is its comparison.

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

"Verified" covers the steps above with the default settings. It does not cover the off-by-default toggles: "Detect a finished turn early (smart-turn)", "Transcribe on this computer and send text, not audio", and barge-in (`QUORUM_BARGE_IN`, tracked on [#154](https://github.com/hivecommons/quorum-companion/issues/154)), nor the macOS voice-processing experiment (`QUORUM_VOICE_PROCESSING`, tracked on [#201](https://github.com/hivecommons/quorum-companion/issues/201)), nor a "Speech detection sensitivity" other than the default 0.5. The echo suppression (the microphone's repeat of the call when it plays on the computer's speakers) is not one of the toggles: it is on with "Clean up audio" and is covered by the laptop-speakers step in section D above; a run on a headset does not exercise it (record n/a in the template). A report that also tries them is welcome under Notes: [Trying the off-by-default toggles](verify-toggles.md) gives the steps for each, what success and failure look like, and any hive settings they need (barge-in needs none).

## F. Failure notes

- If capture fails, note the exact on-screen error (the window shows the capture helper's own reason, for example a refused Screen & System Audio Recording permission) and whether `quorum-capture` appears in Activity Monitor.
- If a permission looks granted but capture still fails, run `tccutil reset ScreenCapture dev.hivecommons.quorum-companion` (and `tccutil reset Microphone dev.hivecommons.quorum-companion`), then allow it again.
- After an update macOS may ask for Screen & System Audio Recording again (an ad-hoc signature changes with every build); record it if it happens — it is known, not a fail.

## G. Recording the shared fixture (the #194 session)

The [#194](https://github.com/hivecommons/quorum-companion/issues/194) session is one of the calls above — run the sections that apply and file the report through the form as a dogfood report — plus one thing no feature of the app can do: it must also produce the audio *file* that quorum's fixture preparation consumes. The companion streams what it hears to the hive in one-second chunks and keeps no local copy (its only local writes are the diagnostics log, settings and the downloaded transcription model), so the recording comes from a second recorder running alongside the companion for the whole call. That is a decision, not an oversight: recording externally ([#228](https://github.com/hivecommons/quorum-companion/issues/228), its option A) unblocks the session with no change to the app's nothing-is-kept-locally posture, and the offline harnesses that score the fixture already consume files. A capture-to-file toggle in the app (option B) is left to revisit only if the external recording proves not to represent the companion's channels well enough.

### G1. Setup (before the call)

1. **Built-in microphone and built-in speakers, no headset or headphones, for the whole call.** The laptop-speakers case is mandatory in quorum's guide, and the echo and barge-in judgments wait on the microphone hearing the call through the speakers. Keep the built-in microphone as the system's default input: the companion records your voice from the default input, so a parallel recorder reading the same microphone records the same signal the companion's `mic` channel sends.
2. **Recorder 1 — the fixture source (required).** Record the built-in microphone to a file for the whole call, ending at 48 kHz (or 44.1 kHz) 16-bit PCM WAV, mono — `prepare.sh` refuses anything else. With ffmpeg (`brew install ffmpeg`; quorum's `prepare.sh` needs it anyway): `ffmpeg -f avfoundation -list_devices true -i ""` to find the microphone's index, then `ffmpeg -f avfoundation -i ":<index>" -ar 48000 -ac 1 -c:a pcm_s16le call-mic.wav`. macOS lets several apps read one input device, so the companion keeps capturing while the recorder records. QuickTime Player at maximum quality works too; convert the file to 16-bit PCM WAV afterwards. The recorder needs its own microphone permission the first time (QuickTime, or Terminal for ffmpeg, each asks once).
3. **Recorder 2 — the call-channel stand-in (recommended; the echo [#159](https://github.com/hivecommons/quorum-companion/issues/159)/[#201](https://github.com/hivecommons/quorum-companion/issues/201) and barge-in [#154](https://github.com/hivecommons/quorum-companion/issues/154) judgments compare the `mic` channel against the `call` channel).** In **Audio MIDI Setup** create a Multi-Output Device of the built-in speakers and [BlackHole 2ch](https://github.com/ExistentialAudio/BlackHole) (the same driver Betty's voice uses), make it the default output in Sound settings, and record BlackHole 2ch as an input the same way: `ffmpeg -f avfoundation -i "<index>" -ar 48000 -ac 1 -c:a pcm_s16le call-tap.wav`. This taps everything the Mac plays, which stands in for the `call` channel (see G4 for how it differs). The companion's own capture does not change: it reads the meeting app's audio through ScreenCaptureKit, not the output device. **Do not also wire Betty's voice into this call** (section E's aggregate device as the meeting app's microphone): the meeting would read its own output back through BlackHole and the other participant would hear themselves. Betty answers in text in the window; her listening chime plays on the default output and so lands on both recordings — a recurring sync mark. Afterwards, set the speakers back as the default output and delete the multi-output device.
4. **Alignment.** Start both recorders before accepting the companion's prompt, and note the wall-clock time when the red "Betty is listening" indicator appears (the capture's start) and at each case start in G2; keep the times with the report's Notes — they are what aligns the hive transcript with the fixture. Play one short distinctive sound on the default output just before the first case — it reaches recorder 1 through the speakers and recorder 2 directly — as the sync mark between the two files; the two recorders drift slightly apart over the call, and the chimes show by how much. The hive's copy of the stream is **not** the recording: on a 409 resync the channel jumps to the sequence the hive expects and the audio in between is lost, never resent (a `gap` line in the diagnostics log), so the external files are the canonical recording.
5. **Consent.** The default in-app notice covers listening during the call only. Every speaker whose voice the recording holds — you on `mic`, the second participant on `call` — signs or voice-records quorum's fixture `CONSENT.md` before or at the start of the call ([#199](https://github.com/hivecommons/quorum-companion/issues/199); it is on #194's checklist). That manual signature is the fallback: the standing path, decided on [#262](https://github.com/hivecommons/quorum-companion/issues/262) (its option A), is a hive-issued consent-notice variant that names the recording and its fixture use, tracked on [hivecommons/hive#25783](https://github.com/hivecommons/hive/issues/25783) — on a hive that has adopted it, the notice the prompt shows carries the fixture consent and the consent box confirms it, with no per-speaker `CONSENT.md` needed. The #194 session uses the manual path; it does not wait for the hive-side change.

### G2. During the call

1. Speech filter **off** for the whole fixture pass (Settings, "Clean up audio on this computer before sending it"): the recorded audio must be raw — this is #185's filter-off stretch. The companion captures the whole call as normal; that is the dogfood report. Take #185's other measurement stretches (filter on, filter on with smart-turn on) after the five cases, in the same call.
2. Run quorum's five cases in order, about three minutes each, following its guide's scripts ([hivecommons/quorum](https://github.com/hivecommons/quorum), `tools/smart-turn/fixture/README.md`: quiet, noisy, laptop-speakers, overlap, addressed), with about ten seconds of silence between them. Say the case number and name aloud in the gap ("case one, quiet") — it lands between cases, outside every cut — and note recorder 1's elapsed time at each case start. You are speaker A, the second participant is speaker B; B stays quiet during the A-only cases. B's voice reaches recorder 1 through the speakers, which is how the overlap case overlaps and what the echo rows judge.
3. The laptop-speakers case: play a known Betty answer clip through the laptop speakers (any local player; a known clip so its text is known) and talk after it and over its tail, so the microphone hears Betty — quorum's guide's own form of the echo row. Note the clip's start and end (see G4).
4. Stop both recorders a few seconds after the call ends.

### G3. After the call: cutting the fixture

1. Cut recorder 1's file into the five case WAVs at the noted times: `ffmpeg -i call-mic.wav -ss <start> -to <end> -c:a pcm_s16le case-1-quiet.wav`, and so on for `case-2-noisy.wav`, `case-3-laptop-speakers.wav`, `case-4-overlap.wav`, `case-5-addressed.wav` (keep 48 kHz mono). If recorder 2 ran, cut it with the same boundaries into `case-<n>-<name>.call.wav`: the offline harnesses for #159/#201 and #154 compare the two.
2. Build the recording directory quorum's `prepare.sh` expects, per its guide: `CONSENT.md` (from its `CONSENT-template.md`), `manifest.json` (one entry per case: device `laptop-mic`, noise, speakers, the start/end of every addressed line), `transcript.jsonl` (one utterance per line, hand-corrected, times relative to each case WAV, speaker aliases A and B, a mid-sentence pause kept inside one utterance — `prepare.sh` validates both files against their schemas and refuses a transcript entry that falls outside its case), and the five case WAVs.
3. Run `tools/smart-turn/fixture/prepare.sh <recording-dir> <fixture-dir>`; it writes the mono 16 kHz `phrase-NN.raw` files the scorecards (#148, #160) and the echo and barge-in judgments consume. Store per #199: the hive's private object store, maintainer-accessible link, identities scrubbed.

### G4. What the fixture is not (known mismatches)

- **Recorder 1 stands in for the `mic` channel**: the same physical microphone, but the companion resamples to 16 kHz mono in its helper before sending, so the hive received a 16 kHz copy while the fixture keeps the 48 kHz original (`prepare.sh` converts to 16 kHz too, through ffmpeg's resampler rather than the helper's).
- **Recorder 2 stands in for the `call` channel**: it taps the whole default output — the far end, the chime, the case-3 clip, anything else the Mac plays — where the companion's `call` channel carries only the meeting app's audio. Mark the case-3 clip's times so a harness can tell it from far-end audio.
- **The far end's voice on recorder 1 is speaker playback** — speaker coloration, room reverb, mixed with yours — while the `call` channel holds the meeting app's own clean mix. That is the real echo geometry the `mic` channel hears, which is what the echo and barge-in rows judge, but it is not the clean signal. Likewise the case-3 clip is mic-only on the companion's real channels (the `call` channel is the meeting app only); Betty's own spoken replies, had she been wired in, would not reach the `mic` channel at all — the companion plays them into the virtual device, never the speakers — so a locally played clip is the only Betty voice a microphone recording can hold.
- **The fixture is complete where the hive's copy of the stream may not be** (409 gap resyncs), and the hive transcript's timestamps are on the companion's chunk clock, not the recorders' clocks — compare through the noted wall-clock times and the sync mark.
- **The setup is invalid for the fixture if the default input or output is not the built-in hardware** (a headset, headphones, an aggregate device): the microphone no longer hears the call, and the laptop-speakers case cannot be recorded.

## H. Diagnostics

After the run (Stop pressed, call left), copy the newest lines of your diagnostics log into the report's Diagnostics row, so a fault that already left the window still reaches the report as the log's own line instead of a note from memory:

```
tail -n 50 "$HOME/Library/Application Support/dev.hivecommons.quorum-companion/diagnostics.log"
```

The log holds no meeting ids, participant names, transcript or reply text, audio, URLs or tokens by design, so pasting it into the issue is safe. The log accumulates across sessions and builds, so note the time you pressed Start and keep only the lines whose `at` timestamp (UTC) is after it; older lines are not from this run. A `capability` line is not a fault, and neither is an `unrecognized` line (section B10's check; it names an app that used the microphone without matching the supported list). On a machine that has never logged anything the file does not exist yet, and the command above then reports a missing file: that is not a failure. If there are no lines from this run, or no file, record "empty" or "no file" rather than leaving the row out. On the issue form, paste the lines into its Diagnostics field (the results template's Diagnostics row can then just say "see the Diagnostics field").

## Results template (paste into a platform verification issue)

```
macOS verification
Companion version / source: (release X.Y.Z | dry-run artifact, run id)
macOS version (sw_vers) / Mac model:
CPU: (Apple silicon or Intel — the companion ships for Apple silicon; an Intel Mac is a recorded non-shipping architecture, see the README's "Status")
Hive URL host (no token):
Call language: (the language(s) spoken on the call, e.g. English — see the README's "Language scope")
Install: brew cask / .dmg (which): pass/fail   Gatekeeper Open Anyway: pass/fail
Test connection (step A2): answered Connected pass/fail/n.a. (n.a. on v0.2.0) | if not, the exact answer:
Token in keychain (dev.hivecommons.quorum-companion), survives restart: pass/fail
App 1 (name): prompt names right app pass/fail | permissions asked (Microphone, Screen & System Audio) pass/fail | consent gate pass/fail | call channel pass/fail | mic channel pass/fail | other-app audio excluded pass/fail | Betty reply in window pass/fail | in hive panel pass/fail | Stop pass/fail | "betty leave" pass/fail
App 2 (name): (same fields)
Browser Meet (which browser): (same fields) | other-tab audio: (what happened)
Mid-call arrival (consent): did anyone join after the capture started yes/no | were they told Betty is listening yes/no/n.a. (see step B5)
Title (optional prompt field, step B4): typed title named the meeting in the hive's meeting panel pass/fail | capture with the field empty pass/fail
Unrecognized app (name): one `unrecognized` diagnostics line pass/fail/n.a. (n.a. on v0.2.0) | not offered as a call pass/fail
Chime (app: ): heard before reply pass/fail/n.a. | not heard by other participant pass/fail | off in Settings silences it pass/fail
Speech filter (on): quiet speech kept pass/fail | non-speech noise not transcribed pass/fail | filter-off comparison: (optional, what changed)
Echo suppression (laptop speakers): other participant once, not twice pass/fail/n.a. | own speech over echo kept pass/fail/n.a.
Betty's voice (app: ): BlackHole 2ch listed pass/fail | no device disables tick pass/fail | unticked answers in window only pass/fail | disclosure then reply heard by other participant pass/fail | not on own speakers pass/fail | "(spoken)" in window pass/fail | no duplicate chat line, no speech diagnostic pass/fail | Stop mid-reply falls back to text pass/fail
Shared fixture (only if this call was the #194 session, section G): parallel recorders ran yes/no | five cases cut yes/no | prepare.sh accepted pass/fail/n.a.
Permission re-asked after update: yes/no/did not update
Diagnostics (newest lines; the log holds no tokens or URLs by design): (this run's lines only; "empty" or "no file" if none; or "see the Diagnostics field")
Notes / errors:
Verdict: verified on a real call / not verified
```
