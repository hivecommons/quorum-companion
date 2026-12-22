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

scores the default-on speech filter's cost to transcription (#160, the row `SPIKE-A.md` leaves
unclaimed): the same phrases transcribed as recorded (`hypotheses-filter-off.jsonl`) and after
`denoise::CaptureFilter` (`hypotheses-filter-on.jsonl`, the mic chain at the shipped
`vad_threshold` 0.5), each scored by `wer.py`. Set `QUORUM_SPIKE_B_VAD_THRESHOLD` to try a lower
threshold and `QUORUM_SPIKE_B_CHANNEL=call` for the call chain (Silero only). Each hypothesis
carries a `speech_filter` field naming its path.
