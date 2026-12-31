# Runbook: a hive-coupled feature is silently missing

Use this when a person reports that a feature never happens on their hive —
Betty's listening chime never plays, Betty only writes and never speaks,
Betty answers only when her name is said, or with "Transcribe on this
computer and send text, not audio" on the hive takes no text — while calls
themselves work: audio streams, Betty replies in the window. The usual cause
is the hive (or its quorum) predating the feature or being configured without
it. The companion degrades silently by design, so the window shows nothing,
and the handshake carries no version or capability list
the companion could have asked — a decided limit ([#168](https://github.com/hivecommons/quorum-companion/issues/168),
its option A); the handshake extension that would answer it is a dormant
tracked item ([#292](https://github.com/hivecommons/quorum-companion/issues/292)),
reopened when the probed set proves hard to keep in step or a report like this
one cannot be diagnosed without the hive's version.

One neighbouring case this runbook does not own: a Betty who was set up to
speak and whose clips fail mid-call, with the window showing
`Betty could not speak: <reason>`, is a playback failure after the device
was chosen — [capture-not-streaming.md](capture-not-streaming.md), "Spoken
replies", decodes each reason. This runbook is for the silent shape, where
no spoken reply is attempted at all and the window shows nothing.

1. Read the README's "Hive compatibility" table: it names the minimum hive
   (and quorum setting) each feature needs.
2. Read the diagnostics log (paths in the README, "Diagnostics") and look for
   `"kind":"capability"` lines. Each one names a feature the hive told the
   companion it lacks, by answering "no such route" to a request the companion
   was making anyway; one line is written per session, so the newest call is
   enough.
   - `report turn` — the hive predates the turn signal. Smart-turn scoring
     still runs on the person's computer; turns end at the usual pause.
   - `text segment` — the hive takes no text segments: it predates them, or
     its quorum runs `QUORUM_COMPANION_TEXT_SEGMENTS` off (both answer the
     same 404). With local transcription on, every segment is also refused
     with a warning in the window, so the meeting gets no transcript from
     this person; nothing short of upgrading the hive or turning the quorum
     flag on fixes it, because the person asked for no audio to leave their
     computer.
   No `capability` line for `report turn`, but smart-turn still went quiet
   partway through a call? Look for an `"kind":"internal"` line with the
   operation `report turn` and the text `the turn signal stopped for this
   meeting after a failed report`: one failed turn report (a network blip, a
   refusal — the line just before it names the error) ends the signal for the
   rest of that meeting
   ([#616](https://github.com/hivecommons/quorum-companion/issues/616)). It is
   not a version problem; the next call sends the signal again.
3. No `capability` line does not mean the hive is new enough. The chime and
   spoken replies arrive as optional fields in the replies poll, and their
   absence cannot be told apart from the feature being turned off on the hive
   (`meetings.listening_tone`, the meeting's voice settings, quorum's
   `say.tone`). Direct answers and the pause/resume voice commands are the
   same kind of ambiguity: a hive older than v6.80.1 keeps companion
   meetings name-gated (Betty answers only when she hears her name, and the
   pause phrases do nothing — see the README table's "Direct answers and
   pause/resume (1:1 mode)" row), with no `capability` line either, because
   the mode needs no route. Check the hive's own settings against the README
   table before concluding anything about versions. This ambiguity is the
   accepted limit of companion-only probing ([#168](https://github.com/hivecommons/quorum-companion/issues/168));
   a support report that cannot be resolved at this step is one of the two
   things that reopen the handshake extension tracked on
   [#292](https://github.com/hivecommons/quorum-companion/issues/292).
4. Fix it on the hive side: upgrade the hive (and its quorum) to what the
   table names, or turn the feature on there. There is nothing to change on
   the person's computer, and a new call is enough; there is nothing to
   resume.

If the log shows a `capability` line for a hive that does serve the route (the
feature works for other people on the same hive), treat the 404 as a hive
incident instead — the hive answered "no such route" for a meeting it should
have known — and follow the hive's own runbooks.

## After

- The feature works on a new call after the hive was upgraded or the setting
  turned on.
- If the cause was a defect in the app, fix it on a branch with a test and a
  `CHANGELOG.md` line, as `CONTRIBUTING.md` asks.
