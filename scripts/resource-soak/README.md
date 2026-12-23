# Capture-path resource soak (#185)

The measurement behind `docs/design.md`'s "Resource envelope" section: what the capture path
costs the computer it runs on, as CPU percent and resident memory. The owner's direction on
[#185](https://github.com/hivecommons/quorum-companion/issues/185) (2026-12-22) split the
envelope — CPU and memory are measured now on synthetic audio, battery stays with the real
call on [#194](https://github.com/hivecommons/quorum-companion/issues/194) — and this is the
synthetic half.

Everything here is opt-in and run by hand; the ignored `capture_soak` test
(`src-tauri/src/resource_soak.rs`) does the work and CI never runs it.

```bash
scripts/resource-soak/measure.sh               # ten minutes per configuration
scripts/resource-soak/measure.sh --standalone  # same, through scripts/spike-b/harness,
                                               # for machines that cannot build src-tauri
scripts/resource-soak/measure.sh --standalone 60  # a one-minute plumbing check; never a
                                                  # scorecard number
```

The three configurations are the ones #185 names:

1. **filter off** — the reader's baseline: every byte passes through;
2. **filter on** — the shipping default: the echo suppressor, the mic chain (80 Hz high-pass,
   RNNoise, Silero VAD) and the call chain (Silero VAD);
3. **filter on with smart-turn on** — the same, plus the early-turn gate and a worker scoring
   every pause with the smart-turn model.

The test runs the exact per-frame work the capture session's reader thread does, on
two-channel TTS speech paced at real time — one second of call and mic audio per second of
wall clock — so a `ps` sampler reads the duty cycle a call would produce. `measure.sh` builds
the speech first (`make-audio.py`: Piper TTS, the `scripts/synthetic-fixture` tooling, its two
voices pinned by SHA-256 and downloaded into `build/resource-soak/voices`, and `piper-tts`
installed into a venv beside them when the system python does not import it): Silero keeps
real TTS speech, so the filter-on configurations send audio rather than digital silence and
the early-turn gate fires through the filter. The in-code formant generator the test falls
back to when the files are absent is rejected by Silero — right for the plumbing tests, and
`capture_soak` fails its hint floor on it rather than record a number a filter-on
configuration never earned. `scripts/fetch-smart-turn.sh` must have staged the ONNX Runtime
library and model (only the third configuration loads them).

Results land in `build/resource-soak/`: the test's log, the `ps` samples, and one `SOAK`
summary line per configuration — sample count, mean and peak CPU percent, mean and peak
resident memory.

What the soak does not measure, on purpose: the capture helper process, the sender and
replies threads (no hive is contacted), the window, and the battery. The real-call stretches
on #194 carry those. `ps`'s CPU percent is the process's lifetime average on Linux, so a
run's samples include the model load at the start; the soak loads the smart-turn model before
its window opens to keep that share small. The numbers a run produces are synthetic and
provisional under [#238](https://github.com/hivecommons/quorum-companion/issues/238); the
consented real call (#194) supersedes them.
