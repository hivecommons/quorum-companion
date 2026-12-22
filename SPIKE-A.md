# Spike A scorecard: Silero VAD + RNNoise in the companion capture path

RFC: [hivecommons/hive#21408](https://github.com/hivecommons/hive/issues/21408). Spike:
[hivecommons/hive#21409](https://github.com/hivecommons/hive/issues/21409).

This records the measurements behind the change that ships with this PR. The stage itself is not
behind a decision gate: it is on by default, switchable off in Settings, and the numbers below
are the evidence.

## What changed

`src-tauri/src/denoise.rs` runs between the capture helper and the one-second chunker:

- **mic**: first-order high-pass at 80 Hz, then RNNoise (`nnnoiseless`, BSD-3) at its native
  48 kHz, then Silero VAD (`silero-vad-crs`, MIT; weights embedded, no ONNX Runtime).
- **call**: Silero VAD only.
- Non-speech 32 ms windows, plus a two-window hangover after speech, are emitted as **digital
  silence**. The sample count is unchanged, so quorum's segmenter and the upload contract are
  untouched.
- `noise_suppression` (default on) and `vad_threshold` (default 0.5) are in `settings.json` and
  Settings. Off means the bytes pass through exactly as before. If the model cannot load, the
  stage fails open: high-pass and RNNoise still run and every window is kept.

The `nnnoiseless` and `silero-vad-crs` crates are used directly. No Meetily code is copied, and
Natively's source was not read (RFC Q1). Attribution is in `NOTICE`.

## Method

The fixture is **synthetic and clearly marked as such**. It is not a consented recording.

- Real TTS speech: five phrases from macOS `say` (`scripts/spike-a/make-fixture.sh`), trimmed and
  converted to 16 kHz mono s16le.
- The harness (`scripts/spike-a`) places the phrases at known offsets and mixes generated noise
  beds, so segmentation ground truth is exact.
- Five cases: quiet, noisy (pink-ish noise at ~5 dB SNR, floor well above RMS 500), soft speaker
  (speech at a quarter level, ~1350 RMS, over ~900 RMS noise), laptop speakers (delayed 250 ms
  echoed copy at 0.5 gain), and two speakers overlapping.
- Three pipelines per case: `today` (pass through), `quorum-gate` (quorum v0.7.2
  `QUORUM_NOISE_SUPPRESSION=gate`, RMS 500 and 300 ms hangover, the best currently-shipped
  server-side energy gate), and `companion` (this stage).
- Segmentation is scored with a direct port of `quorum/src/companion/segmenter.ts` defaults
  (RMS 500, 500 ms silence, 300 ms minimum speech, 20 s maximum — quorum's
  `companionMaxSegmentS: 20`, the same cap the companion's own mirrors use:
  `MAX_SEGMENT_MS` in `src-tauri/src/turn.rs` and `DEFAULT_MAX_SEGMENT_MS` in
  `src-tauri/src/parakeet/segment.rs`, both 20 s). The committed numbers below were produced
  with an earlier harness build whose cap was 30 s; the fixture's phrases run a few seconds
  each with 800 ms gaps, so the cap never binds on any case and the scorecard is unchanged by
  the correction.

Reproduce (Apple silicon, release build):

```
scripts/spike-a/make-fixture.sh /tmp/spike-a-fixture
cd scripts/spike-a && cargo run --release -- /tmp/spike-a-fixture
```

### Cost to transcription: WER and hotword recall (synthetic, provisional)

The row this document originally left unclaimed is now measured — on synthetic audio and
provisionally, per the direction recorded on
[#160](https://github.com/hivecommons/quorum-companion/issues/160) (measure it now on synthetic
audio, do not wait for the real recording). That direction supersedes, for this row only, the
rule that synthetic audio never stands in for the recording. The finding rests on one synthetic
fixture — one TTS voice, one STT engine, each case hit once — so under the #238 evidence-basis
ruling it is **provisional**: the consented real call (session
[#194](https://github.com/hivecommons/quorum-companion/issues/194), whose rerun of the same
command stays on that session's checklist, not here) confirms or revises it, and any verdict on
the default carries its revisit with it. The verdict below is judged against the bar recorded
for this row before the numbers were read (#249, #239): the filter-on path loses no
"betty leave" that the filter-off path transcribes, and its "Betty" recall and word error rate
stay within a few points of filter off on every case.

Method (`scripts/spike-b/make-synthetic-fixture.sh`, `scripts/spike-b/score.sh --filter-ab`):

- The eight hotword lines of `scripts/spike-b/make-test-audio.sh` — "Betty" in four of them,
  "betty leave" in one, the wake vocabulary ("hive queue", repo names) in the rest —
  synthesized with piper 1.9.2 (voice `en_US-lessac-medium`; the run was on Linux, which has no
  macOS `say`), resampled to 16 kHz mono s16le. The mixer normalizes every phrase to RMS 6000
  first, so the case levels hold for any voice.
- Five cases, each phrase sitting between 400 ms of bed on each side: **quiet** (digital
  silence), **noisy** (the pink-ish bed above at ~5 dB SNR), **soft** (speech at a quarter
  level, ~1500 RMS, over the ~900 RMS bed — the segmentation scorecard's soft speaker),
  **nospeech** (the noisy bed alone, empty references, scored as inserted words) and **music**
  (speech over a synthetic chord bed at ~-10 dB). The beds use the same deterministic generator
  as the segmentation harness, so the same phrases give byte-identical fixture files.
- `scripts/spike-b/score.sh --filter-ab --standalone build/spike-b/synthetic-fixture`
  transcribed every phrase with the bundled Parakeet engine twice — as mixed (filter off) and
  through `denoise::CaptureFilter` (filter on: the mic chain, 80 Hz high-pass + RNNoise +
  Silero, at the shipped `vad_threshold` 0.5) — and `QUORUM_SPIKE_B_VAD_THRESHOLD=0.35` reran
  the filter-on path at a lower threshold. `--standalone` compiles the app's own scorecard,
  filter and engine modules by path (`scripts/spike-b/harness`) for machines that cannot build
  `src-tauri` (Linux without the Tauri system libraries); the test, the filter and the model are
  otherwise exactly the app's. The model is the pinned export, SHA-verified on load.
- Reproduction note: the pinned HuggingFace revision `8f23f0c0…` no longer resolves — the
  upstream repository's history was rewritten (a later "Update INT8 decoder quantization"
  commit replaced the int8 artifacts), so a fresh `download()` currently fails. The
  byte-identical pinned artifacts are still reachable at revision `676e7dfc730a` and were
  verified against all four SHA-256 pins before this run; the pin itself needs moving to a
  live revision, recorded on [#160](https://github.com/hivecommons/quorum-companion/issues/160).

```
scripts/spike-b/make-test-audio.sh build/spike-b/phrases   # macOS `say`; any TTS elsewhere
scripts/spike-b/make-synthetic-fixture.sh build/spike-b/phrases build/spike-b/synthetic-fixture
scripts/spike-b/score.sh --filter-ab --standalone build/spike-b/synthetic-fixture
QUORUM_SPIKE_B_VAD_THRESHOLD=0.35 scripts/spike-b/score.sh --filter-ab --standalone \
  build/spike-b/synthetic-fixture
```

Results — word error rate over the case's eight phrases (61 reference words), recall of "Betty"
(four occurrences) and "betty leave" (one), and, for the no-speech case, inserted words (it has
no reference words to err against):

| case | WER off | WER on (0.5) | WER on (0.35) | "Betty" off → on (0.5 / 0.35) | "betty leave" off → on (0.5) |
|---|---:|---:|---:|---|---|
| quiet | 4.9% | 8.2% | 8.2% | 4/4 → 4/4 / 4/4 | 1/1 → 1/1 |
| noisy | 19.7% | 19.7% | 19.7% | 2/4 → 1/4 / 1/4 | 0/1 → 0/1 |
| soft | 18.0% | 18.0% | 18.0% | 2/4 → 1/4 / 1/4 | 0/1 → 0/1 |
| nospeech | 0 inserted | 0 inserted | 0 inserted | - | - |
| music | 8.2% | 9.8% | 9.8% | 4/4 → 4/4 / 4/4 | 1/1 → 1/1 |

**Verdict against the bar: missed on "Betty" recall in the noisy and soft cases, held
elsewhere; the default-on filter's transcription cost is real and concentrated exactly where
the filter exists to help.** Reading the row:

- **"betty leave": held.** The filter-off path transcribes it only in the quiet and music
  cases (the room noise costs it before the filter ever runs: "Ready Lee" in noisy and soft),
  and the filter-on path keeps it in both. No "betty leave" that filter off transcribes is
  lost to the filter — but in the cases where noise already costs it, the filter does not
  recover it either.
- **"Betty" recall: missed in noisy and soft** (2/4 → 1/4 in both, a 25-point drop; held at
  4/4 in quiet and music). The mechanism is visible in the transcripts: Silero's edge trimming
  clips the wake word's onset, and "Betty" comes back as "Fetty" or "Eddie" on the filter-on
  path — the same edge-trimming the segmentation scorecard measured as frame-recall loss, now
  priced in words. Half of the wake words the unfiltered path still catches through noise are
  lost to the filter on top of the noise.
- **WER: within the bar's "a few points" on every case** — identical error counts in noisy and
  soft (12 and 11 of 61 words), +1 word in music (8.2% → 9.8%), +2 words in quiet (4.9% →
  8.2%, the edge of "a few points" on a 61-word sample). The quiet-case cost is the edge
  trimming again; the noise cases are dominated by the noise itself, which is why their error
  counts do not move.
- **No hallucinated words on silence**: the no-speech case inserts nothing on either path, so
  the filter's digital-silence windows add no false text where the bed is pure noise.
- **The lower threshold (0.35) buys nothing back**: every case's WER and every hotword count is
  the same at 0.35 as at 0.5 (37 of 40 transcripts identical; the three that differ change only
  how an already-mis-heard word renders — "Ready B" for "Ready Lee", "ducs" for "ducks", one
  comma), so the soft-speaker frames Silero drops at 0.5 are still dropped at 0.35 and the wake
  word's onset is still clipped. Lowering the default `vad_threshold` is therefore not the fix
  this row proposes.

The segmentation gain is unchanged by this row: in the noisy and soft cases the filter still
recovers five utterances where the energy segmenter merges them into one. What the row adds is
the price: the wake word's onset in exactly those cases. The proposal this row leaves for a
maintainer (the guardrail on #160 keeps this PR from changing any default): lengthen the Silero
hangover or add an onset guard so a speech onset releases the windows before it, which targets
the clipped-onset mechanism the transcripts show, rather than lowering the threshold, which the
0.35 rerun shows does not reach it. Until that ruling, the default stays on and Settings lowers
the threshold or switches the filter off per person. All numbers above are synthetic and
provisional under #238; the #194 session's rerun on the consented recording supersedes them.

## Results

Utterances the segmenter produced, and split/merge errors against the known truth
(5 phrases per case; 4 truth intervals in the overlap case). `recall` is the share of 20 ms
frames inside truth intervals that still reach the segmenter above RMS 500; `noise%` is the share
of non-speech frames below it. CPU is the whole stage including model construction, per second
of audio, on Apple silicon release.

| case | pipeline | utt | split | merge | recall | noise% | ms/audio-s | RTF |
|---|---|---:|---:|---:|---:|---:|---:|---:|
| quiet | today | 5 | 0 | 0 | 85.5% | 100.0% | 0 | - |
| quiet | quorum-gate | 5 | 0 | 0 | 85.5% | 100.0% | 0 | - |
| quiet | **companion** | 5 | 0 | 0 | 81.1% | 100.0% | 11.3 | 1373x |
| noisy | today | 1 | 0 | **4** | 100.0% | 0.0% | 0 | - |
| noisy | quorum-gate | 1 | 0 | **4** | 100.0% | 0.0% | 0 | - |
| noisy | **companion** | **5** | 0 | **0** | 77.7% | 100.0% | 12.0 | 1297x |
| soft | today | 1 | 0 | **4** | 100.0% | 0.0% | 0 | - |
| soft | quorum-gate | 1 | 0 | **4** | 100.0% | 0.0% | 0 | - |
| soft | **companion** | **5** | 0 | **0** | 66.6% | 100.0% | 11.8 | 1318x |
| laptop | today | 5 | 0 | 0 | 97.6% | 78.5% | 0 | - |
| laptop | quorum-gate | 5 | 0 | 0 | 97.6% | 78.5% | 0 | - |
| laptop | **companion** | 5 | 0 | 0 | 95.5% | 78.0% | 11.7 | 1328x |
| overlap | today | 1 | 0 | 4 | 84.5% | 100.0% | 0 | - |
| overlap | quorum-gate | 1 | 0 | 4 | 84.5% | 100.0% | 0 | - |
| overlap | **companion** | 1 | 0 | 4 | 81.2% | 100.0% | 11.7 | 1095x |

Peak RSS of the harness: 16 MB. Harness release binary (both crates, embedded weights and the
rig): 2.08 MB. ONNX Runtime is not linked or shipped; the Silero weights are ~2.2 MB of static
data and RNNoise's ~88 KB. Expect the app bundle to grow by roughly 2 MB, not the 15-20 MB an
`ort`-based build would add. The Tauri bundle size is measured by CI, not here.

## Reading the results

- **Where the stage adds value.** In a noisy room the energy-based pipelines (today's companion,
  and the shipped v0.7.2 gate) merge every phrase into one utterance: the noise floor never
  falls below RMS 500, so the silence window never closes. The model-based stage separates all
  five. The same holds for a soft speaker under a noise bed the energy gate cannot separate. This
  is exactly the failure mode the RFC described, and the shipped gate does not cover it: the gate
  is a fixed threshold, and the companion had no gate at all.
- **Where the v0.7.2 gate does cover the case.** Against stationary noise that sits *below* RMS
  500, the energy gate already trims non-speech frames correctly, and so does this stage. The
  gate is also far cheaper (microseconds per frame). The companion stage earns its place only
  where the threshold cannot separate speech from noise, and by denoising speech frames with
  RNNoise before they are uploaded.
- **Cost of the trade.** Speech-frame recall drops by up to ~5 points on clean speech and ~10 on
  the soft case, because Silero's 32 ms windows trim utterance edges. Utterance counts and
  boundaries do not change in the quiet case, so this is edge trimming, not lost words — and
  the transcription row above prices it: on synthetic audio the trimming costs ~3 WER points in
  the quiet case and the wake word's onset in the noisy and soft ones ("Betty" returning as
  "Fetty" or "Eddie"), which is the miss the recorded bar flags. The 0.5 threshold can be
  lowered in Settings for very quiet speakers, though the 0.35 rerun above shows that buys none
  of it back.
- **Echo is unchanged.** The delayed copy on the laptop-speaker case is speech, so Silero keeps
  it: non-speech RMS went from 1129 to 1064. Neither Silero nor RNNoise cancels echo. The laptop
  row confirms the RFC's warning: echo still needs its own fix (voice processing on the
  microphone, or dropping `mic` segments that duplicate `call`), which is not in this spike.
- **Overlap is unchanged** (as expected): continuous overlapping speech cannot be split by a VAD.
  Turn-taking is Spike C's job.
- **Latency.** Output lags input by up to 64 ms: one 32 ms window while a window fills, plus a
  one-window (32 ms) look-back so a speech onset releases the window before it instead of
  clipping the first sound. The 500 ms silence window is untouched, so end-of-speech to final
  segment moves by at most that 64 ms. CPU is about 1 ms per audio second of model inference at
  steady state; the figures above include one-time model construction and are still over 1000x
  realtime.

## Licensing

`NOTICE` lists Silero (MIT), `silero-vad-crs` and its vendored C port (MIT), `nnnoiseless`
(BSD-3-Clause), and RNNoise (BSD-3-Clause). No Meetily source was copied; no Natively source was
read. This repository has no FOSSA workflow, so no FOSSA scan ran; the two new crates are MIT and
BSD-3-Clause and both are recorded in `NOTICE`. A FOSSA scan is still the gate before a downstream
project with that requirement adopts them.

## Contract impact

None. Same frame protocol, same sample count, same `POST /companion/audio` body. Quorum's
segmenter needs no change, and the hive's consent, attribution and segment events are untouched.

## What Spike C needs next

C (smart-turn v3) runs in the companion (RFC Q2: not a second native dependency of the quorum
bundle) and needs:

1. An end-of-turn hook where this stage already runs: when Silero has just ended a speech window
   and quorum's `QUORUM_COMPANION_EARLY_MS` pause is reached, score the trailing ~8 s with
   smart-turn and, if the turn is complete, tell the hive to finalize early. That is a **new
   additive event** (a "turn complete" hint with the channel and sample offset), not a change to
   the audio call. smart-turn v3 is Whisper Tiny based, about 8M parameters and about 8 MB in its
   int8 CPU export (BSD-2-Clause), and only runs after Silero has already reported silence.
2. `ort` in the companion, pinned: `silero` 0.7.0 compiles only with `ort = "=2.0.0-rc.12"`
   (rc.15 changed `Session::builder`), and its ONNX Runtime must be bundled and located at
   runtime, so macOS `.app`/Windows `.msi`/Linux `.deb` packaging all need the dylib and rpath
   work. That packaging cost is the main open question for C, not the model itself.
3. Barge-in (RFC Q5): quorum cancels a queued clip when the turn model reports a new speaker.
   The hook is quorum's companion `say` chain (`src/companion/adapter.ts`: `sayChain` and
   `PendingSpeech.settle`): a new-speaker signal settles the pending say with a `cancelled`
   outcome, and the outbox gains an additive `cancel_speech` field so the companion stops the clip
   it is playing. That is a `quorum.contract/v1.x` addition, in quorum and the companion, not in
   this repo.
4. The same fixture can score C: add `live.persona_timings` for the addressed phrases and count
   false early ends against the truth intervals.
