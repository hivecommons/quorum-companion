# Verify on Linux

Status of the Linux build: prototype, built in CI and shipped in every release, never run on a real call. This is the exact human procedure that verifies it. Record each result in the template at the end and paste it into a [platform verification issue](https://github.com/hivecommons/quorum-companion/issues/new?template=platform-verification.yml) (see [earlier reports](https://github.com/hivecommons/quorum-companion/issues?q=is%3Aissue+in%3Atitle+%22Platform+verification%22)). If you only want to use the companion on Linux, open the same form and say so: that request is what the maintainers wait for before investing further (the earlier tracker, [hivecommons/hive#18661](https://github.com/hivecommons/hive/issues/18661), was closed until someone asks).

## Setup

- An x86_64 desktop running PipeWire with WirePlumber (not a bare PulseAudio session). Run the whole procedure on **two** machines or sessions: one with an older PipeWire (0.3.48, for example Ubuntu 22.04) and one with 1.0 or newer (for example Ubuntu 24.04, Fedora 40). Record `pipewire --version` and `wireplumber --version` for each.
- A Secret Service provider unlocked (GNOME Keyring, KWallet, or KeePassXC).
- A hive with the companion enabled, a companion token, and a second participant for the call.
- Get the builds: `QuorumCompanion-X.Y.Z-linux-x64.deb` and `...AppImage` from Releases (or the `release-linux` artifact of a release-workflow dry run). Check against `SHA256SUMS` (`sha256sum -c`).
- Sections D (speech filter) and E (Betty's voice) test features that are not in the current release (v0.2.0; they are under "Unreleased" in the changelog). For them use the `release-linux` artifact of a dry run of the release workflow on current `main`, not a Releases build; on a v0.2.0 build record them as n/a. Two things outside those sections are unreleased too and are n/a on a v0.2.0 build: **Test connection** (step A3) and the diagnostics log (step C9 and section G).

## A. Install (do both formats, on each machine)

1. `.deb`: `sudo apt install ./QuorumCompanion-X.Y.Z-linux-x64.deb`. Confirm it pulled in `pipewire-bin` and `pulseaudio-utils` and that the app starts from the launcher.
2. AppImage: `chmod +x` it and run it. It needs `pw-dump`, `pw-record`, `parec` and `pactl` on the host (`command -v` each).
3. Settings: enter the hive URL, display name and token, press **Test connection** (not in v0.2.0: on that build record n/a and just save; otherwise it should answer **Connected** with the consent-notice version; record the answer if it fails — a `cannot trust the hive's certificate` answer is its own finding, not a wrong URL: the hive was reached and its certificate is not from a public authority the companion trusts ([#282](https://github.com/hivecommons/quorum-companion/issues/282))), and save.

## B. Token in the keyring

1. Open Seahorse (or your keyring tool): an entry for service `dev.hivecommons.quorum-companion` exists. Do not paste the secret anywhere.
2. Reboot the machine, log in, start the app: the token is still there and no re-entry is asked.
3. Optional negative check: with no Secret Service running, saving the token shows a clear error rather than failing silently.
4. Optional negative check, read side: with no Secret Service running (or the keyring locked), restart the app and open Settings: the status line says the credential store cannot be read rather than "No token saved yet.", and a call start (or **Test connection** with an empty token field) answers `cannot read the companion token from the OS credential store` rather than sending no token and collecting a hive `401`/`403` (not in v0.2.0: on that build record n/a — the read failure arrives as that `401`/`403` there, which is why the runbook's reachability row says to rule the store out first; [#338](https://github.com/hivecommons/quorum-companion/issues/338)). Unlock the keyring and restart: the token is still there, no re-entry asked.

## C. Call capture (Zoom, Teams for Linux, or a browser Meet; at least two apps)

1. Start a call with the second participant, microphone unmuted.
2. The companion asks "Let Betty listen to this call?" and names the right app (the executable name, for example `zoom`, `teams-for-linux`, `chrome`).
3. Consent gate: pressing Let Betty listen without the box ticked captures nothing. Then, in the prompt's optional **Title** field, type a distinctive title (a capture with the field empty starts the same way — try that once in a later capture); with the box ticked the red "Betty is listening" indicator shows, and the hive's meeting panel shows the meeting under the title you typed.
4. Mid-call arrival: with the capture still running, have the second participant leave and rejoin the call. The capture continues and the indicator stays on — and telling the rejoiner is on you: the tick at the start covers the whole call, not the moment you pressed it, so tell them Betty is listening (**Copy notice** stays in the window beside Stop for exactly that; chat scrollback does not count). Record in the template's mid-call row that someone joined and was told ([#260](https://github.com/hivecommons/quorum-companion/issues/260)).
5. Per-app output only: the other person speaks (call channel) and you speak (mic channel); both appear in the hive transcript. Play a video or music in a different app: it must NOT appear in the transcript.
6. Helper log: find the helper's log (run the app from a terminal, or check the app's log output) and note which backend it used: `pw-record` (per-node) or `parec` (pipewire-pulse sink-input fallback). Expect `parec` on 0.3.48 and `pw-record` on 1.0+, but record what you actually see. Capture must work on both.
7. Betty's consent notice and replies appear in the companion window and in the hive meeting panel. Ask a question without saying her name and confirm the reply shows in both: on a current hive every line is answered directly, no wake word (a hive older than the README's "Direct answers and pause/resume (1:1 mode)" compatibility row keeps the name-gated contract and answers only lines that named her — record that under Notes, not as a fail). Time that question with a stopwatch, from finishing the spoken question to the reply appearing in the window, and record the seconds in the template's reply-latency row — the live loop's proposed bar ([#323](https://github.com/hivecommons/quorum-companion/issues/323); [design.md](design.md), "Live reply latency") is five seconds on the dogfood machine, amendable by the owners. Then the pause round-trip, still in the same capture: say "just listen" as a whole line — her acknowledgement "Got it, I'm listening." appears in the window and she goes quiet for the rest of the meeting, the transcript still recording and the window showing no pause state — until her name, "resume" or "I'm back" brings her back; ask again and she answers. Any participant can say the phrases; on an older hive they do nothing.
8. Stop, then a second capture ended with "betty leave" in the call: both end capture and the indicator clears.
9. Unrecognized app: with the app still running, let any app outside the supported list use the microphone briefly (GNOME Sound Recorder, or `rec -n` from sox, for example; note which app). It is never offered as a call, and the diagnostics log (section G) gains one `unrecognized` line naming the binary — the only signal by which a supported app's renamed binary would surface, there being no telemetry ([#257](https://github.com/hivecommons/quorum-companion/issues/257)).
10. Network outage (once is enough, not per app or machine): with a capture running and the other participant speaking, turn off Wi-Fi (or unplug the network) for two and a half minutes — past the two-minute hold ([#266](https://github.com/hivecommons/quorum-companion/issues/266)) — then reconnect. During the outage the window shows `cannot reach the hive; audio is held and sent in order when it is back` and, past the hold, `cannot reach the hive: <reason>`, while the capture keeps running. After the reconnect the backlog is sent, the window keeps a gap notice under the listening line for the rest of the call ("This call's record has a gap of …: audio lost while the hive could not be reached, sent as silence in its place"), and the hive's transcript is silent for the outage's span: the participant's words during it are missing, but the lines after the reconnect carry times about the outage's length after the last line before it — the timeline stays true — instead of following it at once ([#285](https://github.com/hivecommons/quorum-companion/issues/285)). The diagnostics log gains one `gap` summary line per channel (`N s of audio lost to a network outage sent as digital silence`). If you cannot pull the network for that long, record n/a.
11. Detector death (once is enough, not per app; do it last, with no capture running): end the detect helper while the app runs, from a terminal or `pkill -f "quorum-capture detect"`. The window shows `call detection stopped` with the helper's exit code (or `was stopped`), and the diagnostics log (section G) gains one `detector stopped` line (component `detect`, kind `internal`); a call started afterwards is not offered until the app is quit and reopened — reopen it before going on ([#361](https://github.com/hivecommons/quorum-companion/issues/361)). Not in v0.2.0: there the window stays silent.

## D. Listening chime and speech filter (in one of the calls above, on each machine)

Both are on by default; leave Settings as installed for the first pass.

1. Chime: ask a question — no wake word on a current hive, where any line is answered directly; on an older, name-gated hive say "Betty" in the line (the README's Hive compatibility). Just before she answers you hear her short two-note chime on your speakers or headset (the default output). Ask the other participant: they must NOT hear it in the call. Then turn off "Play Betty's listening chime" in Settings, save, ask again: no chime. Turn it back on. If you never hear it, note your hive's version: a hive that does not send the chime plays nothing (record n/a, not fail).
2. Speech filter, quiet speech: with "Clean up audio on this computer before sending it" on, speak a sentence quietly, about an arm's length from the microphone. It still appears in the hive transcript.
3. Speech filter, non-speech: say nothing for about 20 seconds while making steady non-speech noise near the microphone (typing, a fan, tapping the desk), then have the other participant do the same. No transcript line appears for that stretch.
4. Echo suppression, laptop speakers: still with "Clean up audio on this computer before sending it" on, take off any headset and play the call through the computer's speakers, so the microphone hears the other participant's voice as well as yours. Their lines appear in the hive transcript once, not twice, the microphone's repeat of the call is sent as digital silence ahead of the speech filter, switched with the same setting (built for [#201](https://github.com/hivecommons/quorum-companion/issues/201), decided on [#159](https://github.com/hivecommons/quorum-companion/issues/159)). Then say a sentence of your own while they are speaking, over that echo: your words still appear, your voice mixed with the echo is not a repeat of the call, so the window is kept. Speech much quieter than the echo can still be lost; record what you see either way. If you cannot run the call on speakers, record n/a.
5. Optional comparison: turn the filter off, save, start a new capture and repeat 2 and 3. Note any difference (for example noise transcribed as words). Turn it back on. The same switch also turns the echo suppression off, so with the call on speakers the other participant's lines may now appear twice, that is the unsuppressed echo, not a new defect; repeating step 4 here is its comparison.

## E. Betty's voice (spoken replies, on each machine)

This exercises the helper's `outputs` and `play` modes (`pw-play` into one sink, falling back to `paplay` on pipewire-pulse). Use one of the apps above. For the AppImage, also check `command -v pw-play paplay`.

1. Create the virtual sink: `pactl load-module module-null-sink sink_name=betty sink_properties=device.description=Betty` (it prints a module number; keep it). In the companion's Settings, under Betty's voice, press Refresh: **Betty** is listed (virtual devices first). Choose it in Speak through and save. Feed your microphone into it: `pactl load-module module-loopback source=$(pactl get-default-source) sink=betty latency_msec=20` (keep this module number too). In the meeting app, choose the sink's monitor (**Monitor of Betty**) as the microphone, and leave your real microphone as the default source. Before asking Betty anything, check that the other participant still hears you through Monitor of Betty (README, "Wiring your microphone and Betty together").
2. Missing device: set Speak through back to "Nobody (Betty only writes)" and save. When the consent prompt opens, "Let Betty speak in this call" is disabled. Choose Betty again.
3. Unticked: accept the prompt (consent box ticked) without ticking "Let Betty speak in this call". Ask Betty a question: she answers in the window only, with no "(spoken)" mark, and nothing plays into the call. Stop.
4. Ticked: start again, this time ticking "Let Betty speak in this call" (it is never remembered; it is unticked each time the prompt opens). Ask Betty a question. The other participant hears, through the Monitor of Betty microphone, first a short disclosure that an AI assistant is speaking through your microphone and then Betty's reply. Neither plays on your own speakers. The reply's text appears in the companion window marked "(spoken)".
5. Played, not failed: after a spoken reply, Betty does not also post the same answer as an unspoken chat line in the window or the hive panel, and `~/.local/share/dev.hivecommons.quorum-companion/diagnostics.log` has no new `speech` line. In the helper log, note whether playback needed the `paplay` fallback (a line ending "played with paplay (pipewire-pulse)").
6. Failure falls back to chat: while a spoken reply is playing (ask for a long answer), press Stop. Betty's answer still reaches you as text in the window or hive panel instead, and the diagnostics log may gain a `speech` line. Then start a new capture with speech ticked, run `pactl unload-module` with the loopback's and then the sink's module numbers (the loopback first, so your microphone is never moved to your speakers) and ask Betty a question: the reply arrives as text, not silence.
7. Afterwards, choose your real microphone again in the meeting app, and unload the loopback and then the sink if they are still loaded.

## Not covered

"Verified" covers the steps above with the default settings. It does not cover the off-by-default toggles: "Detect a finished turn early (smart-turn)", "Transcribe on this computer and send text, not audio", and barge-in (`QUORUM_BARGE_IN`, tracked on [#154](https://github.com/hivecommons/quorum-companion/issues/154)), nor a "Speech detection sensitivity" other than the default 0.5. The echo suppression (the microphone's repeat of the call when it plays on the computer's speakers) is not one of the toggles: it is on with "Clean up audio" and is covered by the laptop-speakers step in section D above; a run on a headset does not exercise it (record n/a in the template). A report that also tries them is welcome under Notes: [Trying the off-by-default toggles](verify-toggles.md) gives the steps for each, what success and failure look like, and any hive settings they need (barge-in needs none).

## F. Failure notes

- If capture fails, note the exact on-screen error (the window shows the capture helper's own reason) and the helper's stderr: run the app from a terminal and copy what it prints with the report.
- Check whether the helper and its recorder children are running: `pgrep -af quorum-capture` shows the helper and, during a capture, its `pw-record` child — or `parec`, on the fallback. A helper with no recorder child, or no helper at all, locates the layer the failure is in.
- Record the session state next to the versions from Setup: `systemctl --user status pipewire wireplumber pipewire-pulse`. The helper never links nodes in the audio graph itself (WirePlumber does), so a stopped WirePlumber leaves a recorder running with no audio, and stopped PipeWire leaves the helper nothing to record: environment faults, not app faults.
- On the AppImage, check the host tools first: `command -v pw-dump pw-record parec pactl` — a missing one is an environment fault (section A step 2).
- The diagnostics log (`~/.local/share/dev.hivecommons.quorum-companion/diagnostics.log`) may hold the failure as its last line; copy it into Notes rather than summarising it.
- Known, not a fail: with no Secret Service provider running, saving the token shows section B step 3's clear error — that is the expected path, not a fault. Reading it is the same: section B step 4's `cannot read the companion token from the OS credential store` (or, on a v0.2.0 build, a hive `401`/`403` for a token that is fine) is the expected path, not a fault. The `parec` fallback engaging where `pw-record` cannot take the per-node target (PipeWire 0.3.48, or a session manager that refuses the link) is backend selection, not a failure: record which backend ran (C step 6); capture must still work on both. And the helper exiting when the meeting app goes away is by design — only an exit while the app is still in the call is a failure.

## G. Diagnostics

After the run (Stop pressed, call left), copy the newest lines of your diagnostics log into the report's Diagnostics row, so a fault that already left the window still reaches the report as the log's own line instead of a note from memory:

```
tail -n 50 ~/.local/share/dev.hivecommons.quorum-companion/diagnostics.log
```

The log holds no meeting ids, participant names, transcript or reply text, audio, URLs or tokens by design, so pasting it into the issue is safe. The log accumulates across sessions and builds, so note the time you pressed Start and keep only the lines whose `at` timestamp (UTC) is after it; older lines are not from this run. A `capability` line is not a fault, and neither is an `unrecognized` line (section C9's check; it names an app that used the microphone without matching the supported list) or the `detector stopped` line the detector-death step itself causes. On a machine that has never logged anything the file does not exist yet, and the command above then reports a missing file: that is not a failure. If there are no lines from this run, or no file, record "empty" or "no file" rather than leaving the row out. On the issue form, paste the lines into its Diagnostics field (the results template's Diagnostics row can then just say "see the Diagnostics field").

## Results template (paste into a platform verification issue)

```
Linux verification
Companion version / source: (release X.Y.Z | dry-run artifact, run id)
Distro / desktop / session (Wayland or X11):
pipewire --version / wireplumber --version:
CPU: (x86_64 or aarch64 — the companion ships for x86_64; Linux on aarch64 is a recorded non-shipping architecture, see the README's "Status")
Call language: (the language(s) spoken on the call, e.g. English — see the README's "Language scope")
.deb install: pass/fail   AppImage: pass/fail
Test connection (step A3): answered Connected pass/fail/n.a. (n.a. on v0.2.0) | if not, the exact answer:
Token in keyring, survives reboot: pass/fail   (provider: )
App 1 (name): prompt names right app pass/fail | consent gate pass/fail | call channel pass/fail | mic channel pass/fail | other-app audio excluded pass/fail | backend in helper log: pw-record / parec | Betty reply in window pass/fail | in hive panel pass/fail | Stop pass/fail | "betty leave" pass/fail
App 2 (name): (same fields)
Reply latency (step C7, one timed question): seconds from the end of the spoken question to the reply in the window: (e.g. 4) | within the proposed bar (design.md, "Live reply latency") yes/no
Mid-call arrival (consent): did anyone join after the capture started yes/no | were they told Betty is listening yes/no/n.a. (see step C4)
Title (optional prompt field, step C3): typed title named the meeting in the hive's meeting panel pass/fail | capture with the field empty pass/fail
Unrecognized app (name): one `unrecognized` diagnostics line pass/fail/n.a. (n.a. on v0.2.0) | not offered as a call pass/fail
Network outage (2½ min, step C10): gap notice kept in window pass/fail/n.a. | transcript silent for the span, timeline true pass/fail/n.a. | one `gap` summary diagnostics line per channel pass/fail/n.a.
Detector death (step C11): `call detection stopped` in window pass/fail/n.a. (n.a. on v0.2.0) | one `detector stopped` diagnostics line pass/fail/n.a. | no call offered until reopened pass/fail/n.a.
Chime (app: ): heard before reply pass/fail/n.a. | not heard by other participant pass/fail | off in Settings silences it pass/fail
Direct answers and pause/resume (step C7): un-named question answered directly pass/fail | pause acknowledged, then quiet pass/fail | resume brings her back pass/fail (on a hive older than the README's 1:1 row answers stay name-gated and the phrases do nothing: record that, not fail)
Speech filter (on): quiet speech kept pass/fail | non-speech noise not transcribed pass/fail | filter-off comparison: (optional, what changed)
Echo suppression (laptop speakers): other participant once, not twice pass/fail/n.a. | own speech over echo kept pass/fail/n.a.
Betty's voice (app: ): Betty sink listed pass/fail | own voice heard through Monitor of Betty (loopback) pass/fail | no device disables tick pass/fail | unticked answers in window only pass/fail | disclosure then reply heard by other participant pass/fail | not on own speakers pass/fail | "(spoken)" in window pass/fail | no duplicate chat line, no speech diagnostic pass/fail | player in helper log: pw-play / paplay | Stop mid-reply falls back to text pass/fail | sink removed falls back to text pass/fail
Second machine (other PipeWire generation): (same block)
Diagnostics (newest lines; the log holds no tokens or URLs by design): (this run's lines only; "empty" or "no file" if none; or "see the Diagnostics field")
Notes / errors:
Verdict: verified on a real call / not verified
```
