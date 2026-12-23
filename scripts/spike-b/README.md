# Spike B measurement harness (on-device Parakeet transcription)

The measurements behind `SPIKE-B.md` (hivecommons/hive#21410). `SPIKE-B.md` is not in this
tree: it lives on this repository's `spike/b-parakeet` branch, and `docs/design.md`'s "Local
transcription (spike B, off by default)" section holds the scorecard's procedure and bar.
Everything here is opt-in and run by hand; the ignored tests in `src-tauri/src/parakeet/scorecard.rs`
do the work and CI never runs them.

## What runs without the shared fixture

```bash
scripts/spike-b/measure.sh            # first use + soak; results in build/spike-b/
scripts/spike-b/score.sh --smoke      # plumbing check on local `say` audio (NOT a scorecard number)
scripts/spike-b/score.sh --filter-ab --smoke  # the same check through both speech-filter paths
```

`score.sh --filter-ab --smoke` runs the same off/on loop the fixture scoring below will run,
on the hotword-rich smoke lines: `smoke-hypotheses-filter-off.jsonl` and
`smoke-hypotheses-filter-on.jsonl`, each row carrying its `speech_filter` label, each scored
by `wer.py`. It proves the filter-on path end to end (#160) before the consented recording
exists — still synthetic `say` audio, never a scorecard number.

`measure.sh` measures, on the machine it runs on:

- the model download (size is pinned at 670,619,706 bytes; pass an empty directory as `$1` to
  time a fresh first-use download),
- the cold first load of the three ONNX sessions,
- one transcription of the test audio (a real-time factor),
- CPU (%), resident memory and duty cycle over a soak window (default 1800 s) of looped
  test audio, sampled from `ps` every 5 s.

Battery: run `measure.sh` on battery power and read `pmset -g batt` around it; on AC the
scorecard records the CPU duty cycle instead and says so.

## What waits for the shared fixture (hivecommons/quorum-companion#148)

The fixture was first planned on hivecommons/hive#21472, which closed without it. The
recording and the default it decides are now tracked on #148; see `docs/design.md`,
"Enablement decision".

```bash
scripts/spike-b/score.sh /path/to/fixture-dir
```

A synthetic multi-speaker fixture in the same layout, and the scripts that read `score.sh`'s
output against the shared Whisper model, are in `scripts/synthetic-fixture/`. Its first run is
recorded in `docs/design.md`, "Local transcription", as synthetic and provisional (#148, #238).

The fixture is the one quorum's `tools/smart-turn/fixture/prepare.sh` produces from the
operator's consented recording: `phrase-NN.raw` (mono 16 kHz s16le, one file per utterance)
plus `transcript.jsonl` (the hand-corrected reference). The harness transcribes every phrase
with the local pipeline and `wer.py` scores word error rate and hotword recall ("Betty",
"betty leave", "hive queue", repo names) against the references, plus the per-utterance
`stt_ms` that feeds the end-of-speech-to-final-segment number. Until the fixture lands those
rows in `SPIKE-B.md` (on the `spike/b-parakeet` branch) say fixture-pending.

```bash
scripts/spike-b/score.sh --filter-ab /path/to/fixture-dir
```

scores the default-on speech filter's cost to transcription (#160, the row `SPIKE-A.md` filled
with the synthetic measurement below, superseded by this recording): the same phrases
transcribed as recorded (`hypotheses-filter-off.jsonl`) and after `denoise::CaptureFilter`
(`hypotheses-filter-on.jsonl`, the mic chain at the shipped `vad_threshold` 0.5), each scored
per case by `wer.py --by-case`. Set `QUORUM_SPIKE_B_VAD_THRESHOLD` to try a lower threshold and
`QUORUM_SPIKE_B_CHANNEL=call` for the call chain (Silero only). Each hypothesis carries a
`speech_filter` field naming its path.

## The synthetic fixture (#160)

The direction recorded on #160 fills the filter-off/filter-on row on synthetic audio now,
provisionally, instead of waiting for the consented recording; the real-call rerun stays on
#194's checklist and supersedes whatever it finds.

```bash
scripts/spike-b/make-synthetic-fixture.sh <phrases-dir> build/spike-b/synthetic-fixture
scripts/spike-b/score.sh --filter-ab [--standalone] build/spike-b/synthetic-fixture
```

`<phrases-dir>` holds `phrase-NN.raw` plus `reference.txt`, the `make-test-audio.sh` convention
(on macOS its `say` lines; the committed numbers were synthesized with piper on Linux, which
has no `say` — see SPIKE-A.md's method note). The mixer normalizes every phrase to a fixed
speech RMS, so any voice gives the same levels, then places each phrase over the beds of
SPIKE-A's segmentation cases (quiet, noisy at ~5 dB SNR, soft speaker at a quarter level over a
~900 RMS bed), plus a no-speech case (the noisy bed alone, empty references, scored as inserted
words) and a music-bed case (speech over a synthetic chord bed at about -10 dB), and writes the
one fixture directory `score.sh --filter-ab` takes. The beds come from the same deterministic
generator as SPIKE-A's harness, so the same phrases give byte-identical cases.

## Running without the Tauri system libraries

`--standalone` runs the same measurements through `scripts/spike-b/harness/` — the scorecard
(`score.sh --standalone`) and the [#185](https://github.com/hivecommons/quorum-companion/issues/185)
capture-path resource soak (`scripts/resource-soak/measure.sh --standalone`) — with the app's
own `audio.rs`, `denoise.rs`, `echo.rs`, `parakeet/`, `resource_soak.rs`, `smart_turn.rs` and
`turn.rs` compiled by path, the `scripts/spike-a` pattern — for machines that cannot build
`src-tauri` (Linux without webkit2gtk and the other Tauri system libraries). It needs the ONNX
Runtime `scripts/fetch-smart-turn.sh` stages (the soak's smart-turn configuration loads it
too), and the scorecard needs a Parakeet model cache like the in-app run
(`build/spike-b/model` by default; the model is the pinned SHA-verified export). The committed
#160 numbers were produced this way and reproduced nothing else differently: same scorecard
code, same filter, same model.
