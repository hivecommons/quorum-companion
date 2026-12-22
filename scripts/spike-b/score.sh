#!/usr/bin/env bash
# Scores the shared consented fixture through the local Parakeet pipeline (spike B,
# hivecommons/hive#21410). FIXTURE-PENDING: the fixture is the one quorum's
# tools/smart-turn/fixture/prepare.sh produces from the operator's recording
# (quorum-companion#148): phrase-NN.raw (mono 16 kHz s16le, one per utterance) plus
# transcript.jsonl. Until that recording exists this script has nothing to score; the smoke
# path below proves the plumbing on local `say` audio instead (never a scorecard number).
#
# --filter-ab scores the same fixture twice, with the default-on speech filter off and on
# (quorum-companion#160): the word error rate and hotword recall of each path, so the filter's
# cost to transcription is read from the two tables side by side. QUORUM_SPIKE_B_VAD_THRESHOLD
# and QUORUM_SPIKE_B_CHANNEL (mic, the default, or call) pass through to the filter-on run.
# --filter-ab --smoke runs that same off/on loop on the local `say` audio, so the filter-on
# path is proven end to end before the consented recording exists (still never a scorecard
# number). The synthetic fixture from scripts/spike-b/make-synthetic-fixture.sh fills the same
# row provisionally on synthetic audio (the direction recorded on #160); its numbers are
# labelled synthetic and provisional, and the consented recording (#148, session #194) still
# supersedes them.
#
# --standalone runs the harness through scripts/spike-b/harness instead of the app crate, for
# machines that cannot build src-tauri (Linux without the Tauri system libraries): the same
# scorecard test, compiled from the same modules by path. It needs the ONNX Runtime that
# scripts/fetch-smart-turn.sh stages, and a Parakeet model cache like the in-app run.
# Usage: score.sh <fixture-dir> [MODEL_DIR]   (or: score.sh --smoke [MODEL_DIR])
#        score.sh --filter-ab <fixture-dir> [MODEL_DIR]
#        score.sh --filter-ab --smoke [MODEL_DIR]
#        score.sh [--filter-ab] --standalone <fixture-dir> [MODEL_DIR]
set -euo pipefail

if [ "${1:-}" = "--filter-ab" ]; then
  FILTER_AB=1
  shift
fi
if [ "${1:-}" = "--standalone" ]; then
  STANDALONE=1
  shift
fi
if [ "${1:-}" = "--smoke" ]; then
  SMOKE=1
  shift
fi
case "${1:-}" in
  --*) printf 'usage: score.sh [--filter-ab] [--standalone] [<fixture-dir> | --smoke] [MODEL_DIR]\n' >&2; exit 2 ;;
esac

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
OUT="$ROOT/build/spike-b"
if [ -n "${SMOKE:-}" ]; then
  MODEL_DIR="${1:-$OUT/model}" # the smoke path takes no fixture dir
else
  MODEL_DIR="${2:-$OUT/model}"
fi
# The harness resolves the model dir from the crate's directory too; make it absolute when it
# exists (a fresh directory for the first-use download may not exist yet, so create it first).
mkdir -p "$MODEL_DIR"
MODEL_DIR="$(cd "$MODEL_DIR" && pwd)"
export QUORUM_SPIKE_B_MODEL_DIR="$MODEL_DIR"
mkdir -p "$OUT"

if [ -n "${STANDALONE:-}" ]; then
  # The bundled runtime's library name, as scripts/fetch-smart-turn.sh stages it per platform.
  case "$(uname -s)" in
    Darwin) RUNTIME_LIB=libonnxruntime.dylib ;;
    MINGW* | MSYS*) RUNTIME_LIB=onnxruntime.dll ;;
    *) RUNTIME_LIB=libonnxruntime.so ;;
  esac
  RUNTIME="$ROOT/src-tauri/smart-turn/$RUNTIME_LIB"
  if [ ! -f "$RUNTIME" ]; then
    echo "score.sh --standalone: $RUNTIME is missing; run scripts/fetch-smart-turn.sh first" >&2
    exit 2
  fi
  export QUORUM_SPIKE_B_RUNTIME="$RUNTIME"
fi

run_harness() { # $1 = fixture dir, $2 = hypotheses file, $3 = speech filter (off by default)
  if [ -n "${STANDALONE:-}" ]; then
    ( cd "$ROOT" && \
      QUORUM_SPIKE_B_FIXTURE="$1" QUORUM_SPIKE_B_HYPOTHESES="$2" \
      QUORUM_SPIKE_B_FILTER="${3:-off}" \
      cargo test --release --manifest-path scripts/spike-b/harness/Cargo.toml \
        spike_b_fixture -- --ignored --nocapture ) 2>&1 | grep SCORECARD
  else
    ( cd "$ROOT/src-tauri" && \
      QUORUM_SPIKE_B_FIXTURE="$1" QUORUM_SPIKE_B_HYPOTHESES="$2" \
      QUORUM_SPIKE_B_FILTER="${3:-off}" \
      cargo test --release spike_b_fixture -- --ignored --nocapture ) 2>&1 | grep SCORECARD
  fi
}

if [ -n "${SMOKE:-}" ]; then
  if [ ! -f "$OUT/test.raw" ]; then
    "$ROOT/scripts/spike-b/make-test-audio.sh" "$OUT"
  fi
  mkdir -p "$OUT/smoke"
  rm -f "$OUT/smoke/phrase-"*.raw
  cp "$OUT"/phrase-*.raw "$OUT/smoke/"
  n=0
  : > "$OUT/smoke/transcript.jsonl"
  while IFS= read -r line; do
    n=$((n + 1))
    printf '{"utterance":"u%03d","case_file":"smoke.wav","speaker":"A","text":"%s","start":0,"end":0,"addressed":false}\n' \
      "$n" "$line" >> "$OUT/smoke/transcript.jsonl"
  done < "$OUT/reference.txt"
  if [ -n "${FILTER_AB:-}" ]; then
    # The same off/on loop the fixture scoring runs, on the hotword-rich smoke lines, so the
    # filter-on path is proven before the consented fixture exists (#160).
    for filter in off on; do
      run_harness "$OUT/smoke" "$OUT/smoke-hypotheses-filter-$filter.jsonl" "$filter"
      echo "SMOKE speech filter $filter (synthetic speech; not the fixture number)"
      python3 "$ROOT/scripts/spike-b/wer.py" "$OUT/smoke-hypotheses-filter-$filter.jsonl"
    done
  else
    run_harness "$OUT/smoke" "$OUT/smoke-hypotheses.jsonl"
    echo "SMOKE (synthetic speech; not the fixture number)"
    python3 "$ROOT/scripts/spike-b/wer.py" "$OUT/smoke-hypotheses.jsonl"
  fi
  exit 0
fi

FIXTURE="${1:?usage: score.sh [--filter-ab] [--standalone] <fixture-dir> [MODEL_DIR] (or --smoke, or --filter-ab --smoke)}"
# The test binary runs with the crate's directory as its working directory (not this script's
# caller's), so a relative fixture path would miss; make it absolute.
FIXTURE="$(cd "$FIXTURE" && pwd)"
if [ -n "${FILTER_AB:-}" ]; then
  for filter in off on; do
    run_harness "$FIXTURE" "$OUT/hypotheses-filter-$filter.jsonl" "$filter"
    echo "SPEECH FILTER $filter"
    # Per case: the #160 row is read case by case (the bar is "on every case"), and both the
    # synthetic fixture (make-synthetic-fixture.sh) and the consented recording carry their
    # case in each row's case_file.
    python3 "$ROOT/scripts/spike-b/wer.py" --by-case "$OUT/hypotheses-filter-$filter.jsonl"
  done
  exit 0
fi
run_harness "$FIXTURE" "$OUT/hypotheses.jsonl"
python3 "$ROOT/scripts/spike-b/wer.py" "$OUT/hypotheses.jsonl"
