# Runbook: a call is captured but the hive gets no audio

Use this when a person reports that Betty was listening (the indicator was
visible) but the meeting has no transcript, a transcript with holes, or the
window dropped back to idle by itself. The two messages in the table below
that are not capture faults — `Betty could not speak` and the Settings status
line that says settings could not be read — are here too, because this table
is where the window's messages are mapped.

The app starts the per-OS capture helper (`quorum-capture`), reads its frames,
cuts them into one-second chunks per channel and posts each chunk to the hive
in order. Several things can fail, and the window shows which one; the table
below maps each message to its cause.

After the fact (the window was closed, or the app restarted), read the same
faults from the durable local log described in the README, "Diagnostics"
(v0.3.0, the current release, is the first that has it):

- macOS: `~/Library/Application Support/dev.hivecommons.quorum-companion/diagnostics.log`
- Windows: `%APPDATA%\dev.hivecommons.quorum-companion\diagnostics.log`
- Linux: `~/.local/share/dev.hivecommons.quorum-companion/diagnostics.log`

A line from a call carries `"capture": N`, the call's number since the app launched (1 for the first; it restarts at 1 on every launch, and a fault outside a call has no field). Lines with the same number are one call, and a number change marks a new call, so you can tell one bad call from several. A line a call's own threads write after Stop keeps that call's number even when it is written later, or while the next call is already live — the counted loss and gap summaries of a backlog drained through an outage after Stop, a not-played report for a clip that was playing, a late helper log line ([#612](https://github.com/hivecommons/quorum-companion/issues/612)).

It is bounded (at most 256 KiB; compacted to the newest 500 entries when it
passes that) and holds no meeting ids,
transcripts, audio, URLs or tokens. Each line names the component
(`capture`, `send`, `poll`, ...), the operation, the kind (`network`, `gap`,
`status`, ...), the retry attempt and the HTTP status when there was one.

| Window message | Meaning | Where to look |
|---|---|---|
| `the capture stopped` (plus a hint, plus the helper's last log line) | The helper exited on its own. The meeting's end is asked for on the hive and retried for up to two minutes when it cannot reach it or a proxy answers for the hive ([#368](https://github.com/hivecommons/quorum-companion/issues/368), [#460](https://github.com/hivecommons/quorum-companion/issues/460)); the window returns to idle either way, and a meeting the end never reached is decoded in "A meeting left live on the hive" below. | Capture helper, below |
| `capture helper: <error>` | The reader could not read a frame from the helper's stdout — an I/O error, an unknown channel byte or an oversized frame — so the stream is malformed or truncated mid-capture. The session is ended by design rather than left hole-punching: the reader treats the stream as ended, `the capture stopped` follows in the status and the window returns to idle. Not the helper exiting on its own (the row above) and not a missing helper (`cannot start the capture helper`, an incomplete install). The diagnostics log names the operation `read frame` (component `capture`, kind `capture`). | Capture helper, below |
| `microphone access denied: capturing the call audio only` (macOS) / `microphone unavailable, capturing the call audio only: <reason>`, followed by the hint `check Settings, Privacy & security, Microphone, desktop app access` (Windows) / `microphone unavailable: capturing the call audio only` (Linux) | The microphone could not be opened, so the `mic` channel is absent for the whole capture: on macOS the **Microphone** grant was refused — at the prompt on a first capture, or revoked in System Settings after it was granted; on Windows the microphone client could not start, most commonly **Let desktop apps access your microphone** turned off in **Settings, Privacy & security, Microphone** (the hint line names the setting) or no microphone present; on Linux the default input source could not be recorded on either backend (`pw-record` and its `parec` fallback). The capture does not stop on any platform: the indicator stays on and the call side keeps transcribing, but the person's own voice never reaches the hive, so their lines are missing from the transcript and Betty never hears them. Not a capture fault in the helper, and not the macOS Screen & System Audio Recording grant, whose refusal stops the capture instead (`the capture stopped`). The diagnostics log names the operation `helper log` (component `capture`, kind `capture`). The warnings appear from v0.3.0, the current release, on; on v0.2.0 and earlier the degradation is silent on every platform, and the person's missing lines are the only signal. | Capture helper, below, step 3 |
| `microphone recorder stopped; restarting it` and `microphone recorder stopped <n> more times; restarting it` (Linux) | The microphone recorder exited having delivered audio and the helper restarted it — a flapping input source (a USB mic that drops and returns, a source that errors intermittently), restarting about once per 2 s poll. The capture continues: the indicator stays on and the call side keeps transcribing, but the mic channel gaps on every restart, so the person's own lines have holes in the transcript. The first stop of a run is the first line; the repeats are counted, and one counted summary line names them when the run ends (the recorder staying up for a minute, the microphone becoming unavailable, or the backend falling back) or at every 30 repeats, so a still-flapping microphone stays visible at one line a minute instead of flooding the bounded diagnostics log ([#530](https://github.com/hivecommons/quorum-companion/issues/530), whose fix [#534](https://github.com/hivecommons/quorum-companion/pull/534) added the summary). The first line is in v0.3.0, the current release; the counted summary is on `main` only, not in a release yet — on v0.3.0 every restart of a flapping microphone logs the first line instead, the flood #530 describes. Not the whole-capture case of the row above (`microphone unavailable: capturing the call audio only`, the default input source not recordable at all and the mic channel absent for the whole capture): here the microphone keeps coming back between the gaps, and the remedy is a stable input source, not a recordable one. The diagnostics log names the operation `helper log` (component `capture`, kind `capture`), one line per window message. | Capture helper, below, step 3 |
| `dropping call audio: resample failed: <reason>` / `dropping mic audio: resample failed: <reason>` / `dropping call audio: sample buffer failed: <reason>` (macOS), later `dropped <n> call audio buffers so far (resample failed)` — the parenthetical names the step that failed, `resample` or `sample buffer`, the step of the first-drop line it summarizes | The macOS helper could not convert an audio buffer, so that buffer was dropped. The first drop per channel and step is logged with the reason, the repeats are counted and summarized every 500 drops, so a persistent failure shows as a channel that stays empty for the whole call while the helper keeps running and the other channel keeps transcribing ([#556](https://github.com/hivecommons/quorum-companion/issues/556)). The diagnostics log names the operation `helper log` (component `capture`, kind `capture`). | Capture helper, below |
| `pw-dump failed: is PipeWire running and pipewire-bin installed?` (Linux), or `panic in thread '<name>' at <file>:<line>:<column>: <reason>` (Linux and Windows), with no capture running | Not a capture: the detect-mode helper logged it. After the `pw-dump` line the helper keeps running but cannot see which app is using the microphone, so no call is offered while `pw-dump` keeps failing; it is written once per launch. A panic line is normally followed by `call detection stopped` (the row below). The diagnostics log names the operation `detector log` (component `detect`, kind `internal`). | Capture helper, below, step 5 (`pw-dump`) or step 9 (panic) |
| `call detection stopped (the detect helper exited with code <n>): calls are no longer offered; quit and reopen the companion` (or `... was stopped` when the OS killed it) | Not a capture: the detect-mode helper — the only thing that notices a meeting app start using the microphone — ended while the app was running (it crashed, the OS killed it, or its output closed). From then on no call is offered and no `unrecognized` lines are written until the companion is restarted; a capture already running is unaffected, and **Ask now** still starts one by hand. The diagnostics log has one line, operation `detector stopped` (component `detect`, kind `internal`); a failure to start it at launch is operation `start detector` instead ([#361](https://github.com/hivecommons/quorum-companion/issues/361)). | Capture helper, below, step 7 |
| `the hive is not keeping up; some audio was dropped` | The send queue (two minutes of audio per channel) was full; the dropped span is queued as digital silence ahead of newer audio once there is room, so the record shows a gap, not a hole. The diagnostics log gets one `queue audio` (or `queue text segment`) line for the first drop per channel, then one counted summary per channel naming the rest and their span, written when the queue takes that channel's audio again, when capture ends, and every 300 repeats ([#345](https://github.com/hivecommons/quorum-companion/issues/345)): a slow-failing outage keeps the queue full for its whole length, and one line per drop would flood the bounded log. | Hive reachability, below |
| `hive answered <status>: <message>` | The hive refused a request. Only when the diagnostics log names the operation `audio send` or `text segment` was a chunk or segment lost (the sender moves on); `poll replies`, `report speech` and `report turn` lose no audio. | Hive reachability, below |
| `speech detection is unavailable; audio is sent without the speech filter` | The speech detection model could not load, so no window is silenced as non-speech; noise suppression still runs. Not a cause of missing audio. | Speech filter paragraph, below |
| `smart-turn is unavailable; turns end at the usual pause` | Only with smart-turn ticked in Settings: its model could not load. Audio streams unchanged; Betty answers after the usual pause. If it persists, reinstall the last good release. | Not a capture fault |
| `barge-in is unavailable; a person talking over Betty does not stop her clip` | Only with `QUORUM_BARGE_IN` set: the trigger's Silero model could not load, so the trigger stays silent for the whole meeting and clips play to their end; the hive's own `cancel_speech` still applies. Playback-only: capture and sending are unaffected. The diagnostics log names the operation `load barge-in` (component `capture`, kind `internal`). | Not a capture fault |
| `cannot reach the hive; audio is held and sent in order when it is back` | A network outage began while sending audio or text segments. Shown once per outage: the companion holds the audio and retries for up to two minutes from the outage's start, then sends the backlog in order, so a shorter dropout loses nothing. The diagnostics log has one `network` line (operation `audio send` or `text segment`) at the outage's start. | Hive reachability, below, if it recurs |
| `cannot reach the hive: <reason>` | A network error. For `audio send` or `text segment` (named in the diagnostics log) it appears only once an outage has outlasted the two-minute hold (or after Stop): from then on audio that cannot reach the hive is lost, shown once per outage. The diagnostics log gets one line for the first chunk or segment lost per channel, then one counted summary per channel naming the rest and their span (`call: <n> more chunks lost from <time> to <time>: cannot reach the hive`), written when the hive answers that channel again, when the failure reason changes (the next loss then gets its own first-loss line naming the new reason), when the person stops, and every 300 repeats while the loss lasts ([#345](https://github.com/hivecommons/quorum-companion/issues/345)), so a long outage cannot evict its own onset or earlier faults from the bounded log. Lost audio is not dropped from the record: its span is sent as digital silence once the hive answers again, so the transcript shows the gap instead of hiding it ([#285](https://github.com/hivecommons/quorum-companion/issues/285); see the gap notice row below). `poll replies`, `report speech` and `report turn` warn on the first failure and lose no audio. A failed `report turn` also ends the turn signal for the rest of that meeting (turns end at the usual pause): the diagnostics log then holds a second `report turn` line, kind `internal`, `the turn signal stopped for this meeting after a failed report` ([#616](https://github.com/hivecommons/quorum-companion/issues/616)). | Hive reachability, below |
| `This call's record has a gap of <span>: audio lost while the hive could not be reached, sent as silence in its place.` (a notice under the listening line, kept for the rest of the call) | A network outage that outlasted the two-minute hold was recovered from, and the audio it lost was sent to the hive as digital silence for the lost span, so the record's timeline stays true ([#285](https://github.com/hivecommons/quorum-companion/issues/285)). The notice accumulates across outages. The diagnostics log has one `gap` summary line per channel and payment (`N s of audio lost to a network outage sent as digital silence`). Not a fault to fix: the gap is the outage's cost, made visible. | Hive reachability, below, if it recurs |
| `cannot trust the hive's certificate: <reason>` | The hive was reached and its certificate did not validate: the companion validates the hive against the public root set bundled in the app, so the certificate comes from a private or internal CA, is expired or mis-issued (#282), or is issued under a root newer than the set this installed copy bundled at its build — a hive-side certificate rotation, the fourth cause in step 7 below (#337). Not a network outage and not a wrong URL — the URL and token are fine — and retrying cannot fix it, so audio or text sent while it lasts is lost (one warning per chunk or segment; in the diagnostics log one `network` line, message `cannot trust the hive's certificate`, for the first loss per channel, then a counted summary per channel as for an outage, [#345](https://github.com/hivecommons/quorum-companion/issues/345)). **Test connection** in Settings answers the same message. | Hive reachability, below, step 7 |
| `this hive cannot take this companion's audio (<the mismatch, both sides' numbers>)` | The hive was reached and its handshake (`GET /api/companion/info`) reports audio this companion cannot send: a `sample_rate` other than the 16000 Hz it records, or a `max_chunk_bytes` below the 32,000-byte chunks it sends (#365). The consent prompt never opens and no call starts, so no audio is lost to it; **Test connection** in Settings answers the same message. The URL and token are fine. | Hive reachability, below, step 8 |
| `local transcription stopped: <reason>` | Only with "Transcribe on this computer and send text, not audio" ticked: the segmenter or model pipeline could not start on the capture thread. The session is ended rather than falling back to uploading audio, and the window returns to idle. At session start the same failure shows as the raw error in the consent prompt. | The diagnostics log names the operation `local transcription` (component `capture`, kind `internal`); a start-time failure — the model's download, its SHA check, the ONNX runtime load or the segmenter build — is recorded under the operation `local model` (same component and kind, [#425](https://github.com/hivecommons/quorum-companion/issues/425)); fix the cause or untick the setting. A model that failed to download names its own causes — see The transcription model's download, below |
| `local transcription failed; some speech is missing from the record` | Only with "Transcribe on this computer and send text, not audio" ticked: the model failed on an utterance, which was not sent. Capture continues. Shown once per session, however many utterances fail. | The diagnostics log names the operation `transcribe utterance` (component `capture`, kind `internal`) with the model's error. If it recurs, untick the setting so audio is sent instead |
| `The meeting ended on your hive. Capture stopped.` | The replies poll reported that the meeting is no longer live, so the window returned to idle. | Not an app fault; the hive ended the meeting |
| `Betty could not speak: <reason>` | A spoken reply could not be played. Playback only: capture and sending are unaffected, and the reply still arrives in the chat. | Spoken replies, below |
| `the capture helper exited with ...` or `capture helper: <reason>` when the app opens or on **Refresh**, and the meeting-app list is not updated | The app listing failed: the helper exited with an error, or its output could not be read. Not a capture fault, and nothing is lost. The diagnostics log has one line per failed listing, operation `list apps` (component `capture`, kind `internal`). Fix the cause and press **Refresh**. | Capture helper, below |
| The **Speak through** picker in Settings offers only "Nobody (Betty only writes)" | The output-device listing came back empty — not a fault the window shows, so the three causes are told apart with the diagnostics log. One `list outputs` line (component `speech`, kind `internal`, `the capture helper exited with ...`) means the helper ran but failed to list devices — for example a Linux helper that cannot reach the audio server, or one that crashed mid-listing — and the listing is retried every time Settings reopens or **Refresh** is pressed, so fixing the cause and refreshing is the whole repair. No line and the computer has output devices means no virtual audio device was installed for Betty's voice (the picker lists devices whether or not they are virtual; see the README, "Betty's voice (virtual microphone)", for the setup). No line and the computer has no output devices at all is what it says. Not covered by this row: a helper that cannot even start shows `cannot start the capture helper` in the status line instead (an incomplete install, step 5 below), and an older helper without the `outputs` mode answers success with no array, listing none ([#369](https://github.com/hivecommons/quorum-companion/issues/369)). | Spoken replies, below |
| `faults could not be written to the diagnostics log` | The durable local log itself could not be written: the volume holding the app's data folder is full or read-only, or its permissions changed (for example after an OS migration or a restore). Shown once per app run, on the first fault that fails to land; every fault of that run is recorded nowhere, so the log — missing, empty or frozen at an old date — is not a record of the run at all: read it as "cannot say", never as "no faults". The window's own messages are the only record of that run's faults, so note them before the window is closed. | Not a capture fault; free space or fix the permissions on the volume holding the app's data folder (the README's "Diagnostics" section names where the log lives) and reopen the companion |
| `Your settings could not be read: the settings file on this computer is damaged, ...` (the status line in Settings, not the main status) | Not a capture fault: the settings file exists but could not be read or parsed, so every setting fell back to its default while the file itself was left in place. Most often a crash or power loss mid-save on a build before [#360](https://github.com/hivecommons/quorum-companion/issues/360) truncated the file (the save is written to a temporary file and renamed since, so a crash can no longer leave a half file); the app otherwise looks freshly installed — empty hive URL, no host name, no speech device, the toggles back at their defaults. The companion token is not in the file: it survives in the OS credential store under the old hive URL's account, so it is stranded only until the same URL is entered again. The diagnostics log has one `config` line, operation `load settings` (component `config`), recorded once per launch. | Settings lost, below |

A hive gap answer (409 with an expected sequence) is handled silently in the
window: the channel jumps to the sequence the hive wants and the audio in
between is lost, not resent — except what a network outage lost, which is sent
as digital silence at that answer so the record's timeline stays true
([#285](https://github.com/hivecommons/quorum-companion/issues/285); the
window's gap notice and one `gap` summary diagnostics line per channel name
it). The diagnostics log does name the disagreement: the first gap answer of a
run writes one `gap`-kind line for the operation (`audio send` or `text
segment`: `chunk out of order; the hive expects <seq>`, `segment out of
order; ...` or, for owed silence, `silence out of order; ...`), and while the
hive keeps disagreeing the repeats are counted — one summary line per channel
and operation (`call: <n> more chunks out of order from <time> to <time>`)
when the hive takes that channel's audio again, when the person stops, and
every 300 repeats ([#595](https://github.com/hivecommons/quorum-companion/issues/595)),
so a persistent disagreement cannot flood the bounded log. The resend after a
resync also waits one retry delay (750 ms), so a hive that keeps disagreeing
cannot spin the sender at round-trip speed. A hole in the transcript with no
message is usually a gap answer that did not come from an outage, for example
a hive restart; a run of `out of order` lines or one summary with a large
count means the disagreement persisted instead of clearing after one resync —
most often a second companion instance writing to the same meeting.

If instead quiet speech or the edges of words are missing, check the speech
filter. It is on by default and sends what it judges to be non-speech as
silence. In Settings, lower **Speech detection sensitivity** (a lower value
keeps more quiet speech), or untick **Clean up audio on this computer before
sending it**, save, and start a new capture.

## Capture helper

1. Read the warning in the window: helper log lines are shown as warnings and
   the last one is appended to `the capture stopped`.
2. macOS: allow the app in **System Settings, Privacy & Security, Screen &
   System Audio Recording**. If it looks allowed but capture fails, run
   `tccutil reset ScreenCapture dev.hivecommons.quorum-companion` and allow it
   again (see the README, "After an update").
3. Microphone denied or unavailable: if the window showed one of the table's
   microphone-degradation messages (`microphone access denied: capturing the
   call audio only` on macOS, `microphone unavailable, capturing the call
   audio only: <reason>` on Windows, `microphone unavailable: capturing the
   call audio only` on Linux), the capture is running without the person's
   own voice. On macOS, allow the app in **System Settings, Privacy & Security,
   Microphone** — or run
   `tccutil reset Microphone dev.hivecommons.quorum-companion` and allow it
   again, the same remedy as step 2's for the other grant. On Windows, allow
   **Let desktop apps access your microphone** in **Settings, Privacy &
   security, Microphone** (the warning's hint line names the setting) or
   connect a microphone. On Linux, restore a recordable default input source
   (choose an input device in the desktop's sound settings, or plug the
   microphone in). Then start a new capture; the mic channel returns with it.
   There is nothing to resume: the call audio captured while the microphone
   was unavailable is already on the hive, without the person's own lines.
   A flapping microphone instead of an absent one — the window showed
   `microphone recorder stopped; restarting it` and its counted summary while
   the capture continued (the table's microphone-restart row) — needs a stable
   input source rather than a recordable one: another port or cable for a USB
   mic that drops and returns, or an input source that stays up. The remedy is
   the same otherwise — start a new capture; the call audio of the gaps is
   already on the hive, without the person's own lines.
4. Windows: the meeting app quit, or Windows refused process loopback. Process
   loopback needs Windows 10 version 2004 (build 19041) or later, and
   `quorum-capture.exe` must sit next to `Quorum Companion.exe` in the portable
   `.zip`.
5. Linux: follow `docs/verify-linux.md`.
6. If the helper is missing (`cannot start the capture helper`), the install is
   incomplete: reinstall the last good release. If a release shipped without it,
   follow `runbooks/release-rollback.md`.
7. If the window says `call detection stopped`, quit and reopen the companion:
   that restarts the detect helper. If it recurs, note the exit code in the
   message and the time of the `detector stopped` diagnostics line, and report
   it through the [bug report form](https://github.com/hivecommons/quorum-companion/issues/new?template=bug_report.yml) with what the computer was doing
   then (sleep, an OS update, the meeting app updating). A missing helper shows
   at launch as `cannot start the capture helper` with a `start detector` line
   instead (step 6).
8. If the window showed `capture helper: <error>`, the helper's stdout broke
   mid-capture: the reader could not parse its frames (an I/O error, an unknown
   channel byte or an oversized frame), which is a defect in the helper or a
   broken pipe — not the helper exiting on its own, and not the missing binary
   of step 6. One `read frame` line (component `capture`, kind `capture`) names
   it in the diagnostics log. A repeatable occurrence is a defect in the helper:
   fix it on a branch with a test and a `CHANGELOG.md` line, as the "After"
   section asks.
9. A last line of the shape `panic in thread '<name>' at <file>:<line>:
   <column>: <reason>` is the helper crashing: its panic hook
   ([#346](https://github.com/hivecommons/quorum-companion/issues/346)) logs
   the crash as one prefixed line, so it reaches the window and the
   diagnostics log like any other helper reason. This is the step-8 case with
   the evidence in hand — a repeatable occurrence is a defect in the helper:
   fix it on a branch with a test and a `CHANGELOG.md` line. On builds before
   that hook, a crash left no line at all and the window showed only
   `the capture stopped`.
10. A diagnostics line with operation `app thread panic` (component `capture`,
    kind `internal`) is a panic on one of the app's own threads, not the
    helper's: it names the thread, the file and line, and the reason. If the
    thread was the capture reader, the app ended the session right after
    (`the capture stopped`), so the call needs a new start. A repeatable
    occurrence is a defect in the app: fix it on a branch with a test and a
    `CHANGELOG.md` line. Builds before this hook left no line at all.

Starting a new call after fixing the cause is enough; there is nothing to
resume.

## The transcription model's download

With "Transcribe on this computer and send text, not audio" ticked, the model
(about 671 MB) is fetched at the first capture start, or ahead of it with
**Download the transcription model now** in Settings
([#275](https://github.com/hivecommons/quorum-companion/issues/275)). The
files come from `huggingface.co`, never from the hive: a download failure is
not a hive refusal, the `hive answered <status>: <message>` row above does
not apply, and the Hive reachability section below is the wrong trail. A
failure shows its raw reason — in the consent prompt when a capture start
triggered the download, next to the Settings button otherwise — and the
reason names the cause. The diagnostics log keeps it too (component
`capture`, kind `internal`): operation `local model` for a capture start,
`model download` for the Settings button:

1. `not enough space on this computer for the model: about N MB free, about
   N MB still to download` — the disk-space check that runs before any bytes
   move, naming both numbers. Free that much space on the volume holding the
   app's data folder (the README's "Removing the companion" section names
   where the model lives) and try again; nothing partial was written.
2. `<file>: <error>`, or `<file> stopped at N of M bytes` — the download
   stalled (nothing received for 30 seconds) or the server ended the stream
   early. Retry: the button or the next capture start resumes the partial
   files instead of starting over, so a flaky connection costs time, not
   progress.
3. `<file>: huggingface.co answered <status>` — Hugging Face refused or
   failed the request. Retry later or check huggingface.co's reachability;
   if many people report the same status at the same time, treat it as a
   Hugging Face incident, not a hive one. A `404` on every artifact of a
   fresh download is not this shape and not an incident: it is the dead pin
   of item 5.
4. `<file> failed its SHA-256 check (got <digest>); deleted it so a retry
   re-fetches it` — a completed file's digest did not match the pinned one,
   so the file was deleted rather than trusted. Retry: the next attempt
   fetches that file again.
5. `<file>: huggingface.co answered 404` — on every artifact of a fresh
   download, from the Settings button and from a capture start alike: the
   revision of the model repository the companion pins its download to
   (`src-tauri/src/parakeet/engine.rs`) no longer resolves upstream — the
   repository's history was rewritten, as it was in December 2026 — so
   every fetch of every file answers 404 while the repository itself
   stays alive. Nothing on this computer is at fault, Hugging Face is
   reachable, and retrying cannot help. The repair is a pin move in
   `src-tauri/src/parakeet/engine.rs` to a live revision of the same
   repository, re-verified against the four SHA-256 pins — the move that
   repaired the December 2026 death, tracked on
   [#386](https://github.com/hivecommons/quorum-companion/issues/386) —
   and until such a move lands, a fresh download cannot succeed, so
   untick the setting (the default path, uploading audio, is unaffected)
   or wait for the fix. A model already on disk — downloaded before the
   revision died — still loads and transcribes; only the fetch is
   affected. The weekly scheduled `ci-linux` run asks for every artifact
   at the pinned revision (`scripts/ci/parakeet_pin_probe.js`,
   [#504](https://github.com/hivecommons/quorum-companion/issues/504)), so
   a dead pin also turns that run red; the same script, run from the
   repository root with `node`, checks the pin at any time.

## Hive reachability

1. Confirm the hive URL in Settings uses https and the token is the companion
   token for that hive.
2. A `403` or `401` answer means the token is wrong or revoked: set a new one in
   Settings. It is kept in the system keyring — but rule the credential store
   out before re-pasting anything, because a store that cannot be read sends an
   empty token, which the hive answers exactly like a wrong or revoked one. A
   build with [#338](https://github.com/hivecommons/quorum-companion/issues/338)
   says so itself: the call answers `cannot read the companion token from the
   OS credential store` instead of reaching the hive, and the Settings status
   line names the store instead of reporting "No token saved yet.". On earlier
   builds, and anywhere a `401` or `403` arrives for a token you know is good,
   check the store: on Linux a Secret Service provider must be installed and
   unlocked (GNOME Keyring, KWallet or KeePassXC — a keyring not unlocked at
   login, or D-Bus not ready when the app launched, leaves it locked), on macOS
   the keychain must be unlocked. Unlock or install it, restart the app, and
   only then re-paste the token.
3. A `409` with a message such as `ended` means the meeting already ended on the
   hive; start a new one.
4. Network errors on `audio send` and `text segment` hold the audio: it is
   retried every 750 ms for up to two minutes from the outage's start (one
   window message, one `network` line), then sent in order when the hive is
   back. Only past that hold, or after Stop, is a chunk or segment skipped and
   reported (one window message per outage; in the log, one line for the first
   skipped per channel and a counted summary per channel for the rest). Audio skipped
   that way is sent as digital silence for its span once the hive answers
   again, so the record keeps the gap visible instead of a hole that looks
   like speech ([#285](https://github.com/hivecommons/quorum-companion/issues/285));
   after Stop there is nothing to pay into, because the sender is done and the
   meeting's end is asked for separately. The `end meeting` operation has the
   same retry on the other side of Stop
   ([#368](https://github.com/hivecommons/quorum-companion/issues/368)): the
   request that ends the meeting on the hive is retried every 750 ms for up to
   two minutes when it cannot reach the hive or a proxy in front of a
   restarting hive answers for it
   ([#460](https://github.com/hivecommons/quorum-companion/issues/460)), so a
   Stop pressed during an outage still ends the meeting once the hive is
   back. The window stays
   quiet by design (Stop cannot wait on the request); the diagnostics log has
   one line with the operation `end meeting` at the retry's start
   and one at its final failure. What that retry cannot cover is decoded in
   "A meeting left live on the hive" below. Other
   operations (`poll replies`, `report speech`, `report turn`) are reported on
   the first failure, without retry; a failed `report turn` stops the turn
   signal for the rest of that meeting, and the diagnostics log says so in a
   second `report turn` line (`the turn signal stopped for this meeting`). Repeated warnings point at the person's
   network or at the hive being down, not at the app. The `end meeting`
   operation is never shown in the window at all: Stop, app quit and the
   capture helper dying on its own end the companion meeting with one request
   that carries its own short deadline (a few seconds, not the 30 s every
   other request allows), because Stop and quit wait on it
   ([#376](https://github.com/hivecommons/quorum-companion/issues/376)) — so
   during an outage the window returns to idle, and the app quits, within a
   few seconds of the press, with one `end meeting` line in the diagnostics
   log. A failed end is then retried in the background (see "A meeting left
   live on the hive" below,
   [#368](https://github.com/hivecommons/quorum-companion/issues/368)).
5. With "Transcribe on this computer" on, a `404` on every `text segment`
   (plus one `capability` line in the diagnostics log) is not a refusal: the
   hive takes no text segments. Follow
   [feature-missing.md](feature-missing.md).
6. If many people report the same status from the same hive, treat it as a hive
   incident and follow the hive's own runbooks.
7. A `cannot trust the hive's certificate` message is not reachability at all: the
   hive was reached and its certificate did not validate. The companion trusts
   only the public root set bundled in the app (not the operating system's
   store), so a hive whose certificate comes from a private or internal CA
   cannot be connected to yet
   ([#282](https://github.com/hivecommons/quorum-companion/issues/282)) — the
   URL and the token are fine, and nothing on this computer changes the answer.
   An expired or mis-issued public certificate shows the same message; renewing
   or fixing it on the hive side is the fix. A person behind an intercepting
   proxy that re-signs TLS (some employers run one) sees it too: the proxy's
   root is a private CA to the companion. And the root set itself can be the
   stale party: it is frozen at the app's build, so a hive whose certificate
   was re-issued under a root newer than the set an installed copy bundles —
   a hive-side certificate rotation — shows the same message while the hive
   is healthy and publicly certified. Discriminate before escalating to the
   hive's owners: if the same hive answers **Connected** for a companion on
   the newest release (or the hive's chain validates against a current
   public root set), the older copy's bundled set predates the hive's CA,
   and the fix is updating the companion to a release that carries a
   current one
   ([#337](https://github.com/hivecommons/quorum-companion/issues/337)) —
   not touching the hive, the URL or the token.
8. A `this hive cannot take this companion's audio` message is a format
   mismatch, not a reachability fault: the hive's handshake reports a
   `sample_rate` other than the 16000 Hz the companion records, or a
   `max_chunk_bytes` below the 32,000-byte chunks it sends
   ([#365](https://github.com/hivecommons/quorum-companion/issues/365)), so
   every audio POST the companion made would be refused (a refused chunk is
   lost; the sender moves on) or transcribed at the wrong rate. A build with
   #365 refuses the consent prompt and **Test connection** with the message;
   on earlier builds the mismatch passes both silently — a call's transcript
   comes out empty or garbled, with only generic
   `hive answered <status>` warnings — so check the handshake's two numbers
   against 16000 and 32000 before anything else. The URL and the token are
   fine, and nothing on this computer changes it: the hive side must take the
   companion's fixed stream (16 kHz mono s16le PCM in one-second, 32,000-byte
   chunks).

## Spoken replies

The message is playback-only: the call was captured and sent fine, and a
clip the hive handed over to speak could not be played. Each clip is played
by the capture helper's `play` mode into the device
picked in **Settings**, under **Betty's voice**, "Speak through" — a choice
fixed when the meeting starts, so a device that goes away after that fails
every clip for the rest of the call. The clip is reported to the hive as
failed (operation `report speech`), so Betty's line still arrives in the
window as text: the chat fallback is the designed behaviour, and only the
voice is lost. The message and one diagnostics line (component `speech`,
kind `speech`, operation `play reply`) appear only when the meeting opted
in ("Let Betty speak in this call" ticked with a device chosen) and
**Stop** was not pressed. The report reaching the hive is what turns the
line into chat, so a report that itself failed shows as its own warning and
follows Hive reachability, above.

This is the mid-call stage, after a device was chosen. A "Speak through"
picker that never fills in Settings is the earlier stage
([#369](https://github.com/hivecommons/quorum-companion/issues/369)), and a
Betty who never speaks with no window message at all is the hive-too-old
case ([feature-missing.md](feature-missing.md)).

The reason names the cause:

1. `playback_timed_out` — the helper did not finish within the clip's own
   length plus ten seconds, so the companion killed it: the helper or the
   device stalled (a hung player, a virtual device that stopped accepting
   audio). Press **Test Betty's voice** in **Settings** (it is refused while
   a call is running): if the three chimes play, start a new call; a
   recurrence with the test working is a defect in the helper — fix it on a
   branch with a test and a `CHANGELOG.md` line, as the "After" section
   asks.
2. A reason naming the device — on Linux `no output device <id>` or
   `cannot read the PipeWire graph to find <id>`, on Windows `cannot play:
   <reason>`, on macOS `playback failed: <reason>` (including "the output
   device changed or went away") — the helper refused the chosen device:
   the virtual audio device was removed, or was re-created with a new id by
   an update or reinstall of BlackHole, VB-CABLE or the PipeWire loopback,
   or the audio server lost it. Re-pick the device in **Speak through**
   (press **Refresh** to list the devices again), confirm with **Test
   Betty's voice**, and start a new call; the wiring itself is the README's
   "Betty's voice" section.
3. `cannot start the capture helper: <error>` — the helper binary is
   missing, an incomplete install: the same cause and fix as the capture
   helper section's step 6.
4. `unreadable_audio` — the clip's audio was not valid base64 when it
   arrived — or `unplayable_duration` — its `duration_ms` was longer than
   an hour or too large to time, refused before anything played so one
   broken clip cannot hold every later one. Both mean the hive's quorum
   sent a broken clip: nothing on this computer fixes them, and the line
   arrived as chat. Fix it on the hive side and file the defect there.

`stopped` (the person pressed **Stop**) and `barge_in` (the companion's own
trigger cut the clip short) never show as this message: both are by design
and reported, so the hive falls back to chat. `speech_not_allowed` and
`no_output_device` exist only in the report the hive sees — a meeting is
started with speech allowed only when the tick was on and a device was
chosen, so the window message cannot carry them.

## A meeting left live on the hive

A hive-side report of a companion meeting that shows live forever, with no
companion polling or streaming to it, means the end request never reached the
hive: the person pressed Stop (or the capture helper stopped or never started, or
the app quit)
during a network outage or a hive restart behind a proxy, and either it
outlasted the end request's own
two-minute retry ([#368](https://github.com/hivecommons/quorum-companion/issues/368))
or the app was quit during it, which ends the retrying with the
process. The window looked successful by design — Stop cannot wait on the
request — and the person's next capture is unaffected (it opens a new
meeting). The trail is the diagnostics log: one line with the operation
`end meeting` (component `send`) at the retry's start — kind `network`, or
`status` carrying a `502`, `503` or `504` when a gateway answered — and one
at its final failure if the hold ran out; a quit during the retrying leaves
only the first line. Both lines carry the same `capture` number, even when
the person's next call begins inside the retry's two-minute window
([#588](https://github.com/hivecommons/quorum-companion/issues/588)): the
number is pinned to the call that pressed Stop, not read from whichever call
is live when the line is written. Nothing on the companion side will settle the meeting later —
the meeting id is not kept — so settle it from the hive side: the meeting's
starter (the person, as their hive user) or a hive owner ends it on the hive,
in its meeting panel or through the same end route. Until then the hive shows
the meeting as live.

What the retry covers is a request that could not reach the hive, and one a
proxy in front of a hive that is restarting answered for it — a `502`, `503`
or `504`, whether it answers the first request or a later retry
([#460](https://github.com/hivecommons/quorum-companion/issues/460)); a hive
restart or redeploy typically looks like connection errors followed by
gateway statuses. Only an HTTP error answer from the hive itself ends the
attempts at once. The trail is an `end meeting` line of kind `status`
carrying the number. A `401`, `403` or `500` there means the hive may not
have ended the meeting: check the meeting panel once the hive is healthy and
end it there if it still shows live. No such line is shown in the window.

## Settings lost

The status line in Settings says the settings could not be read when the
settings file exists but cannot be parsed or read — most often a crash or
power loss while it was being saved on a build before
[#360](https://github.com/hivecommons/quorum-companion/issues/360), whose
save wrote the file in place (truncate-then-write) and could leave a half
file; the save is written to a temporary file and renamed since, the same
pattern the diagnostics log's compaction uses. Every setting falls back to
its default and the file is left untouched, so manual recovery (a backup of
the config folder, or fixing the file by hand) is still possible.

1. Confirm the cause after the fact in the diagnostics log: one `config`
   line, operation `load settings`, naming the reason. No such line with an
   empty hive URL means the app was never configured, not that settings
   were lost — the two cases this line exists to tell apart.
2. The companion token is not in the settings file: it is kept in the OS
   credential store under an account that is the hive URL, so it survives
   the loss and is stranded only while the URL is empty. Re-enter the same
   hive URL in Settings and save — the token is found again, no new one
   needed. **Test connection** with an empty token field (it uses the saved
   one) confirms the pairing is back.
3. Re-enter the host name and speech device and re-tick the toggles: they
   are not recoverable from anywhere else. Saving replaces the damaged file
   (atomically now), which is the fix when no backup exists.

## Consent

Never work around a failure by starting capture without the consent
confirmation, and never ask the person to hide the indicator. If a start is
refused with `confirm that everyone in the call was told and agreed`, the
consent box was not ticked; that is working as designed.

## After

- The person can start a call and the hive shows audio arriving.
- If the cause was a defect in the app, fix it on a branch with a test and a
  `CHANGELOG.md` line, as `CONTRIBUTING.md` asks.
