# Synthetic fixture and the #148 scorecards

**Synthetic.** Every number here comes from text-to-speech voices on generated rooms, not from a
consented recording. Under the owner's direction on
[#148](https://github.com/hivecommons/quorum-companion/issues/148) (2026-12-21), the smart-turn and
local-transcription scorecards run on this fixture without waiting for the real call. The results
are recorded in `docs/design.md` ("Enablement decision" and "Local transcription") as synthetic
and provisional under [#238](https://github.com/hivecommons/quorum-companion/issues/238). The
real-call rerun stays on [#194](https://github.com/hivecommons/quorum-companion/issues/194)'s
checklist, and the same scripts score that fixture once `prepare.sh` has made it.

## Build the fixture

```bash
python3 scripts/synthetic-fixture/make-fixture.py /tmp/fixture --voices /path/to/piper-voices
```

Needs `numpy`, `scipy` and `piper-tts`, plus four Piper v0.0.2 voices from
`github.com/rhasspy/piper/releases/tag/v0.0.2`, each unpacked into its own directory:
`voice-en-us-lessac-medium` (speaker A), `voice-en-us-ryan-medium` (B), `voice-en-us-amy-low`
(the soft speaker) and `voice-en-gb-southern_english_female-low` (Betty's answers on laptop
speakers). The lines come from `scripts/spike-b/make-test-audio.sh` (`LINES`) and
`scripts/spike-a/make-fixture.sh` (`phrases`), plus the extra lines the cases need. The builder
writes quorum's fixture layout: `recording/case-N-<name>.wav`, `manifest.json`,
`transcript.jsonl`, and `phrase-NN.raw` cut at each utterance's start and end the way
`tools/smart-turn/fixture/prepare.sh` cuts them. It produces six cases, 54 phrases:

| case | turns | what it covers |
| ---- | ----- | -------------- |
| quiet | 8 | speaker A, clean: 2 addressed, 2 with pauses of 0.35–0.45 s inside the turn, 2 with trailing fillers |
| soft | 8 | the same lines from a soft speaker at −32 dBFS (A speaks at −20) |
| noisy | 8 | the same lines over a pink bed at −36 dBFS and a reverberant far conversation at −38 |
| laptop-speakers | 3 | a Betty answer clip played into the microphone, A talking over its tail |
| overlap | 12 | A and B overlapping by 0.5–1.0 s; three of the lines name Betty |
| addressed | 15 | 10 lines that address Betty, three "betty leave" among them, and 5 that do not |

The pauses inside a turn are shorter than the 500 ms silence rule, so without smart-turn the
segmenter keeps those turns whole. Piper samples noise inside its model, so each build differs
slightly; the transcript, the manifest and the hypotheses of the recorded run are in `results/`.

## Smart-turn: false early ends across thresholds

```bash
SMART_TURN_MODEL=src-tauri/smart-turn/smart-turn-v3.2-cpu.onnx \
  python3 scripts/synthetic-fixture/score-turn.py /tmp/fixture --quorum /path/to/quorum --json out.json
```

This uses quorum's `tools/smart-turn/score.py` and its `Detector` (`requirements.txt` there).
It reports two probes, each per case, at thresholds from 0.5 to 0.99. The first is quorum's own
C1 probe, unchanged. The second walks each case WAV through a copy of `turn.rs`'s pause gate and
judges each point the companion would score against the transcript.

## Local transcription: `score.sh` against the shared service

```bash
scripts/spike-b/score.sh /tmp/fixture                      # local Parakeet → build/spike-b/hypotheses.jsonl
python3 scripts/synthetic-fixture/whisper-reference.py /tmp/fixture /path/to/faster-whisper-base.en shared.jsonl
python3 scripts/synthetic-fixture/compare-transcription.py build/spike-b/hypotheses.jsonl shared.jsonl
```

`whisper-reference.py` runs quorum's shared-service model (faster-whisper `base.en` int8, at the
snapshot quorum pins) with the prompt and hotwords quorum sends. It needs `faster-whisper`.
`compare-transcription.py` scores both hypothesis files per case with `scripts/spike-b/wer.py` and
judges "betty leave" per utterance.

### How the recorded run was made

The recorded run was on Linux (x86_64), where the app crate does not build without the WebKitGTK
development libraries. `score.sh`'s harness, the ignored `spike_b_fixture` test in
`src-tauri/src/parakeet/scorecard.rs`, ran with the filter off from a scratch crate. That crate
compiled `parakeet/`, `denoise.rs`, `smart_turn.rs` and `ort_runtime.rs` unchanged through
`#[path]`, with a two-variant `audio::Channel` stub and the dependency versions of
`src-tauri/Cargo.toml`. `wer.py` then scored its output, as `score.sh` does.

HuggingFace was unreachable from that host, so the models came from mirrors and were checked
against the pins before use:

- the four Parakeet files against the SHA-256 pins in `parakeet/engine.rs`;
- `smart-turn-v3.2-cpu.onnx` against `scripts/fetch-smart-turn.sh`'s pin;
- the ONNX Runtime 1.24.4 archive against the same script's pin;
- faster-whisper `base.en`'s `model.bin` against the HuggingFace blob hash of
  Systran/faster-whisper-base.en.
