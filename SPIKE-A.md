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

### Limitation: word error rate is not measured here

WER and hotword recall ("Betty", "betty leave", "hive queue", repo names) need the shared Whisper
service or a local STT model on a consented, hand-corrected recording. Neither is available in
this environment, so WER is the one scorecard row this document does **not** claim. The harness
and fixture are committed so that row can be filled on the shared fixture without redoing the
work. Everything below is deterministic and reproducible.

The row is tracked on [#160](https://github.com/hivecommons/quorum-companion/issues/160) and is
scored on the same consented recording [#148](https://github.com/hivecommons/quorum-companion/issues/148)
asks for: `scripts/spike-b/score.sh --filter-ab <fixture-dir>` transcribes every phrase with the
filter off and on (the mic chain, at the shipped `vad_threshold` 0.5) and prints the word error
rate and hotword recall of each path. See `docs/design.md`, "Speech filter", for the bar and the
outcomes. The soft-speaker recall drop below is the case to watch.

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
  boundaries do not change in the quiet case, so this is edge trimming, not lost words. The
  0.5 threshold can be lowered in Settings for very quiet speakers.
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
