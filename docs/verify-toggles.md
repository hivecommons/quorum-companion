# Trying the off-by-default toggles (opt-in)

The verification procedures ([macOS](verify-macos.md), [Windows](verify-windows.md), [Linux](verify-linux.md)) verify the default settings and end by saying that a report which also tries the off-by-default toggles is welcome under Notes. This page is the procedure for that: how to turn each toggle on, what success looks like, what a failure looks like, and what the hive must have first. None of it is required for a "verified on a real call" verdict — it is opt-in, on top of a run of the default-settings procedure — and what it produces feeds the decisions the toggles' defaults wait on: smart-turn and local transcription on [#148](https://github.com/hivecommons/quorum-companion/issues/148), barge-in on [#154](https://github.com/hivecommons/quorum-companion/issues/154), the macOS voice-processing experiment on [#201](https://github.com/hivecommons/quorum-companion/issues/201), the release that ships them on [#153](https://github.com/hivecommons/quorum-companion/issues/153). The echo suppression is not a further toggle: it is on with "Clean up audio on this computer before sending it" and belongs to the default-settings procedure itself, the laptop-speakers step in section D of the verify docs, whose results templates have a row for it (a headset run records n/a there).

All of these toggles are unreleased (v0.2.0 has none of them): use a build of current `main` — the `release-*` artifact of a dry run of the release workflow, the same one sections D and E of the verify docs ask for. On a v0.2.0 build record them as n/a.

## Before you start: what the hive needs

Two of the three toggles talk to routes a default hive does not serve; barge-in's companion-side trigger needs nothing from the hive, and neither does the macOS voice-processing experiment (it is app and helper only, so it has no row here). The README's "Hive compatibility" table names the minimum for each, and [runbooks/feature-missing.md](../runbooks/feature-missing.md) is the lookup when one is missing. The short version:

| Toggle | The hive needs | When it lacks that |
|---|---|---|
| Smart-turn | a hive that serves the turn route ([hivecommons/hive#22308](https://github.com/hivecommons/hive/issues/22308)) | one `capability` line (`report turn`) in the diagnostics log; turns end at the usual pause |
| Local transcription | hive v6.363.0 or later (it serves the text-segment route and bundles Quorum v0.7.5) with `QUORUM_COMPANION_TEXT_SEGMENTS=true` set on the hive, which passes it to its quorum (off by default; [hivecommons/hive#21410](https://github.com/hivecommons/hive/issues/21410)) | one `capability` line (`text segment`), and every segment refused with a warning in the window; the meeting gets no transcript from this person |
| Barge-in | nothing: the companion's own trigger ([#154](https://github.com/hivecommons/quorum-companion/issues/154)) runs on the companion's flag alone | quorum never sends its `cancel_speech` field, which the companion's trigger does not use |

A missing prerequisite is a property of the hive, not a defect of the build under verification: record it as n/a with the `capability` line you saw in the diagnostics log (paths in the README, "Diagnostics"), and do not file it as, for example, "local transcription broken" — that report is what [runbooks/feature-missing.md](../runbooks/feature-missing.md) triages.

## Smart-turn ("Detect a finished turn early")

1. Hive first: the hive must serve the turn route (table above). If it does not, the first pause of the session writes one `capability` line (`report turn`) and turns simply end at the usual pause — record n/a, not fail.
2. In the companion's **Settings**, tick **Detect a finished turn early (smart-turn)** and save.
3. In one of the calls from the verify procedure, have the other participant end a sentence and stop. Success: Betty starts answering sooner than with the toggle off — the hive finalizes the speaker's line at the early pause instead of waiting for the full one. The audio sent is unchanged either way.
4. False early end: have the other participant trail off mid-sentence ("so I was thinking...") and keep talking. A false early end looks like their line being closed while they were still speaking — Betty starts her answer over them, and the rest of their sentence lands in a later line. Count these; with quiet speech and noise they are the number [#148](https://github.com/hivecommons/quorum-companion/issues/148) cares about. `QUORUM_COMPANION_SMART_TURN_THRESHOLD` (an override of the turn-completion threshold for a run — default 0.5, the sidecar's default, clamped to 0..=1; see [Early end-of-turn](design.md#early-end-of-turn-smart-turn) in design.md) exists for the same reason as barge-in's overrides below: so the scorecard and reports can name the setting they ran with. False early ends are exactly what the threshold tunes, and [#148](https://github.com/hivecommons/quorum-companion/issues/148)'s decision path is to turn the default on with the operating threshold the scorecard found, so a report that varied it — to characterize how sensitive the trigger is — should say what each run used. To run with an override, quit the app and start it from a terminal with the variable in its environment, as the barge-in section's first step shows.
5. Failure that is not a false end: if the model or its runtime cannot load, or a score fails, the turn ends at the usual pause exactly as with the toggle off (the diagnostics log may carry one `score smart-turn` line). That is fail-open behaviour, not a defect; record it under Notes.
6. Turn the toggle off again afterwards.

## Local transcription ("Transcribe on this computer and send text, not audio")

1. Hive first: the hive must be v6.363.0 or later and its quorum must run `QUORUM_COMPANION_TEXT_SEGMENTS` on — set `QUORUM_COMPANION_TEXT_SEGMENTS=true` on the hive and restart it (table above). On a hive without either, every segment is refused with a warning in the window and one `capability` line (`text segment`) is written; the meeting gets no transcript from this person, because you asked for no audio to leave your computer and nothing short of upgrading the hive or turning the quorum flag on fixes it. That is the documented hive limitation ([runbooks/feature-missing.md](../runbooks/feature-missing.md)), not a defect of the build.
2. In the companion's **Settings**, tick **Transcribe on this computer and send text, not audio** and save.
3. The model (about 671 MB) comes from Hugging Face. Prefer fetching it ahead of the call: press **Download the transcription model now** under the toggle (added by [#275](https://github.com/hivecommons/quorum-companion/issues/275)) and watch Settings show "Downloading the transcription model... N%" with the same progress the window shows at a capture start. Before it starts the companion checks the disk has room for what is still missing (a refusal says so in Settings), and a download that stops early can be pressed again to resume. Record roughly how long it takes and your connection. Skipping the button keeps the first-use path: the download and load run at capture start, on purpose — a failure ends the start with the reason instead of mid-call, and the companion never silently falls back to uploading audio you asked to keep local.
4. Success: the meeting's transcript in the hive panel is built from text segments — lines appear per utterance, your microphone's lines under your name and the meeting app's under "Call" (everyone else is one speaker with local transcription on, too) — and no audio leaves the computer.
5. Turn the toggle off again afterwards.

## Barge-in (`QUORUM_BARGE_IN`)

Barge-in only does something while Betty speaks into the call, so it needs section E of the verify procedure (Betty's voice) set up first: virtual device chosen in Settings, your microphone wired into it, and **Let Betty speak in this call** ticked in the prompt. Nothing is needed from the hive: the companion's own trigger ([#154](https://github.com/hivecommons/quorum-companion/issues/154), decided as its option A) detects the person talking over Betty itself.

1. Start the companion with `QUORUM_BARGE_IN=1` in its environment; it reads the variable at launch. Quit the app first if it is running, then start it from a terminal:
   - macOS: `QUORUM_BARGE_IN=1 /Applications/Quorum\ Companion.app/Contents/MacOS/quorum-companion`
   - Windows (PowerShell, from the folder you installed to or unzipped the portable `.zip` to): `$env:QUORUM_BARGE_IN = "1"; & ".\Quorum Companion.exe"`
   - Linux: `QUORUM_BARGE_IN=1 ./QuorumCompanion-X.Y.Z-linux-x64.AppImage` (or the installed binary)
2. In the spoken-reply call, ask Betty a long question and, while she is answering, start talking over her. Success: her clip stops within a fraction of a second of your speech being confirmed (a quarter of a second of speech on the meeting app's own audio — the trigger does not wait for the replies poll), and the rest of the reply arrives in the companion window as text, because the stopped clip is reported as cut short. Headphones or laptop speakers both work: the trigger watches the `call` channel, which never carries Betty's own voice, so her playback cannot echo into it.
3. False cancel: the trigger is Silero speech detection with a confirmation window, so it should not fire on noise. A false cancel looks like Betty going silent mid-sentence with nobody talking over her, the rest arriving in the window. Count these: they are the number [#154](https://github.com/hivecommons/quorum-companion/issues/154) cares about. `QUORUM_COMPANION_BARGE_IN_MS` and `QUORUM_COMPANION_BARGE_IN_THRESHOLD` (launch-time overrides of the confirmation window and the speech threshold) exist so the scorecard and reports can name the settings they ran with.
4. Failure that is not a false cancel: if the trigger's Silero model cannot load, the window shows `barge-in is unavailable; a person talking over Betty does not stop her clip` once, and one `load barge-in` line goes to the diagnostics log (component `capture`, kind `internal`). The trigger then stays silent for the whole meeting — a clip is never cut short on a guess — so clips play to their end and the reply arrives fully spoken, nothing reported as cut short. That is fail-open behaviour, not a defect; record it under Notes.
5. Quorum's own cancel path (`cancel_speech`, which needs `QUORUM_BARGE_IN` on the hive's quorum too) still works beside the companion's trigger; it is not required for step 2.
6. Turn it off: quit the app and start it again without the variable.

## macOS voice-processing experiment (`QUORUM_VOICE_PROCESSING`)

macOS only, and not a companion feature so much as a measurement: the echo decision on [#159](https://github.com/hivecommons/quorum-companion/issues/159) took cross-channel duplicate suppression as the path, and kept one cheap experiment alongside it — AVAudioEngine voice processing (echo cancellation, gain and a high-pass) enabled on the microphone input in the capture helper, so the echo is removed before the speech filter sees the mic. It reshapes your own microphone audio, which is why it is off by default; the question it answers is whether removing the echo before the filter beats suppressing the duplicates after it, judged like the suppression on the laptop-speakers case of the consented fixture ([#148](https://github.com/hivecommons/quorum-companion/issues/148), [#194](https://github.com/hivecommons/quorum-companion/issues/194), tracked on [#201](https://github.com/hivecommons/quorum-companion/issues/201)).

1. No hive prerequisite: this is between the app and the helper alone.
2. Start the companion with `QUORUM_VOICE_PROCESSING=1` in its environment; the helper inherits it. Quit the app first if it is running, then start it from a terminal:
   - macOS: `QUORUM_VOICE_PROCESSING=1 /Applications/Quorum\ Companion.app/Contents/MacOS/quorum-companion`
3. In one of the calls from the verify procedure, play the call on the computer's speakers (no headphones) and have the other participant speak, then speak yourself — including a quiet sentence and one while the other participant is talking. What to count: their lines that also appear under your name (duplicated `call` speech left in `mic`), and your own lines that go missing (your speech wrongly removed). Run the same stretch without the variable for the comparison: with it off, the duplicate suppression of section D4 is what removes the echo; with it on, voice processing is.
4. If enabling it failed, the diagnostics log carries one `quorum-capture: voice processing unavailable: ...` line and capture ran unchanged — that is fail-open behaviour, not a defect; record it under Notes.
5. Turn it off: quit the app and start it again without the variable.

## Reporting

Paste this block under **Notes / errors** in the platform verification issue, so reports that tried the toggles can be compared:

```
Opt-in toggles (docs/verify-toggles.md)
Build: (main dry-run artifact, run id | other)
Smart-turn: hive serves turn route yes/no | earlier Betty answer pass/fail/n.a. | false early ends: (count, what they looked like) | overrides: (QUORUM_COMPANION_SMART_TURN_THRESHOLD, or default)
Local transcription: QUORUM_COMPANION_TEXT_SEGMENTS on yes/no | model download pass/fail/n.a. (Settings pre-download or first use, minutes) | transcript from text segments pass/fail | segments refused with warning yes/no
Barge-in: companion started with flag yes/no | cancel on talking over pass/fail/n.a. | false cancels: (count) | overrides: (QUORUM_COMPANION_BARGE_IN_MS / QUORUM_COMPANION_BARGE_IN_THRESHOLD, or default) | quorum flag on yes/no
macOS voice processing (macOS only): companion started with flag yes/no | other participant's lines duplicated in mic: (count) | own lines lost: (count) | same counts without the flag: (counts)
```
