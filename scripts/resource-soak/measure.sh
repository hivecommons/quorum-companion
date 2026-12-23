#!/usr/bin/env bash
# The #185 resource-envelope measurement on synthetic audio: what the capture path costs the
# computer it runs on, as CPU percent and resident memory, in the three configurations the
# issue names — filter off, filter on, and filter on with smart-turn on. Modelled on
# scripts/spike-b/measure.sh: it runs the ignored capture_soak test
# (src-tauri/src/resource_soak.rs) once per configuration and samples ps for CPU and resident
# memory while the test feeds two-channel TTS speech through the capture path at real time
# (one second of call and mic audio per second of wall clock).
#
# The speech is built first by make-audio.py (Piper TTS, the scripts/synthetic-fixture
# tooling): Silero keeps real TTS speech, so the filter-on configurations send audio rather
# than digital silence and the early-turn gate fires through the filter — the in-code formant
# generator the test falls back to is rejected by Silero, and capture_soak fails its hint
# floor on it rather than record a number. The two Piper voices are pinned by SHA-256 and
# downloaded once into build/resource-soak/voices; piper-tts is installed into a venv beside
# them when the system python does not already import it.
#
# What the soak measures is the reader thread's own work — the echo suppressor, both
# speech-filter chains, the early-turn gate and the chunker, plus smart-turn's scoring worker
# when on — and nothing beside it: no capture helper process, no sender or replies threads,
# no hive, no window, no battery. The real-call stretches on #194 carry those, and every
# number here is synthetic and provisional under #238.
#
# --standalone runs the soak through scripts/spike-b/harness instead of the app crate, for
# machines that cannot build src-tauri (Linux without the Tauri system libraries): the same
# test, compiled from the same modules by path. Both need the ONNX Runtime library and model
# that scripts/fetch-smart-turn.sh stages (only the smart-turn configuration loads them).
# Usage: measure.sh [--standalone] [SOAK_SECS]   (default 600 s per configuration)
set -euo pipefail

STANDALONE=0
if [ "${1:-}" = "--standalone" ]; then
  STANDALONE=1
  shift
fi
SOAK_SECS="${1:-600}"

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
OUT="$ROOT/build/resource-soak"
mkdir -p "$OUT" "$OUT/voices"

# The machine the numbers were taken on, recorded with them (docs/design.md, "Resource
# envelope").
{
  uname -s -r -m
  case "$(uname -s)" in
    Darwin) sysctl -n machdep.cpu.brand_string 2>/dev/null || true ;;
    Linux) grep -m1 "^model name" /proc/cpuinfo || true ;;
  esac
} | tee "$OUT/machine.txt"

# The python that can speak: the system's when it already imports piper, else a venv with the
# version the recorded run used, pinned as the repo pins every other download.
PIPER_TTS_VERSION=1.9.2
PY="$(command -v python3)"
if ! "$PY" -c "import piper_tts" >/dev/null 2>&1; then
  if [ ! -x "$OUT/venv/bin/python" ]; then
    "$PY" -m venv "$OUT/venv"
    "$OUT/venv/bin/pip" install -q "piper-tts==$PIPER_TTS_VERSION"
  fi
  PY="$OUT/venv/bin/python"
fi

# The two voices make-audio.py speaks with (Piper v0.0.2, the scripts/synthetic-fixture
# voices), pinned by SHA-256 and unpacked each into its own `voice-<name>/` directory — the
# layout make-fixture.py's voices follow, so `$OUT/voices` is a voice dir either script takes —
# as fetch-smart-turn.sh pins the models it stages.
sha256() { # fetch-smart-turn.sh's wrapper: stock macOS has shasum, not sha256sum
  if command -v sha256sum >/dev/null; then
    sha256sum "$1" | cut -d' ' -f1
  else
    shasum -a 256 "$1" | cut -d' ' -f1
  fi
}
fetch_voice() { # $1 = voice name, $2 = sha256
  local name="$1" sha="$2" dir="$OUT/voices/voice-$1"
  if [ ! -f "$dir/.staged" ]; then
    echo "== fetching the $name voice (pinned by SHA-256) =="
    rm -rf "$dir"
    curl -fsSL --retry 3 "https://github.com/rhasspy/piper/releases/download/v0.0.2/voice-$name.tar.gz" \
      -o "$OUT/voices/voice-$name.tar.gz"
    local got
    got="$(sha256 "$OUT/voices/voice-$name.tar.gz")"
    if [ "$got" != "$sha" ]; then
      echo "SHA-256 mismatch for the $name voice: got $got, expected $sha" >&2
      rm -f "$OUT/voices/voice-$name.tar.gz"
      exit 1
    fi
    mkdir -p "$dir"
    tar xzf "$OUT/voices/voice-$name.tar.gz" -C "$dir"
    touch "$dir/.staged"
  fi
}
fetch_voice en-us-ryan-low 049e6e5bad07870fb1d25ecde97bac00f9c95c90589b2fef4b0fbf23c88770ce
fetch_voice en-us-amy-low 5c3e3480e7d71ce219943c8a711bb9c21fd48b8f8e87ed7fb5c6649135ab7608

if [ ! -f "$OUT/call.raw" ] || [ ! -f "$OUT/mic.raw" ]; then
  "$PY" "$ROOT/scripts/resource-soak/make-audio.py" "$OUT" --voices "$OUT/voices"
fi

# $1 = name, $2 = QUORUM_SOAK_FILTER, $3 = QUORUM_SOAK_SMART_TURN
run_soak() {
  name="$1"
  echo "== $name: ${SOAK_SECS}s of two-channel TTS speech through the capture path =="
  if [ "$STANDALONE" -eq 1 ]; then
    ( cd "$ROOT" &&
      QUORUM_SOAK_FILTER="$2" QUORUM_SOAK_SMART_TURN="$3" QUORUM_SOAK_SECS="$SOAK_SECS" \
      QUORUM_SOAK_AUDIO_CALL="$OUT/call.raw" QUORUM_SOAK_AUDIO_MIC="$OUT/mic.raw" \
      QUORUM_SOAK_SMART_TURN_DIR="$ROOT/src-tauri/smart-turn" \
      cargo test --release --manifest-path scripts/spike-b/harness/Cargo.toml \
        capture_soak -- --ignored --nocapture ) \
      > "$OUT/$name.log" 2>&1 &
  else
    ( cd "$ROOT/src-tauri" &&
      QUORUM_SOAK_FILTER="$2" QUORUM_SOAK_SMART_TURN="$3" QUORUM_SOAK_SECS="$SOAK_SECS" \
      QUORUM_SOAK_AUDIO_CALL="$OUT/call.raw" QUORUM_SOAK_AUDIO_MIC="$OUT/mic.raw" \
      cargo test --release capture_soak -- --ignored --nocapture ) \
      > "$OUT/$name.log" 2>&1 &
  fi
  SOAK_PID=$!
  TEST_PID=""
  : > "$OUT/$name-ps.log"
  while kill -0 "$SOAK_PID" 2>/dev/null; do
    # The test binary is cargo's child; its name is the crate's with a hash (quorum_companion-
    # or spike_b_harness-...), and ps truncates comm, so match the prefix.
    if [ -z "$TEST_PID" ]; then
      for pid in $(pgrep -f capture_soak 2>/dev/null); do
        if [ "$pid" != "$SOAK_PID" ] && ps -p "$pid" -o comm= 2>/dev/null | grep -Eq "quorum|spike_b_harn"; then
          TEST_PID="$pid"
          break
        fi
      done
    fi
    if [ -n "$TEST_PID" ] && kill -0 "$TEST_PID" 2>/dev/null; then
      ps -p "$TEST_PID" -o pid=,%cpu=,rss=,etime= >> "$OUT/$name-ps.log"
    fi
    sleep 5
  done
  wait "$SOAK_PID" || ( cat "$OUT/$name.log"; exit 1 )
  # The per-hint progress lines (turn_hint, singular) would bury the summary; keep the
  # turn_hints summary line design.md's smart-turn verdict rests on.
  grep SCORECARD "$OUT/$name.log" | grep -v '^SCORECARD turn_hint ' || true

  python3 - "$OUT/$name-ps.log" "$name" <<'EOF'
import sys
rows = [l.split() for l in open(sys.argv[1]) if l.strip()]
if rows:
    cpu = [float(r[1]) for r in rows]
    rss = [int(r[2]) for r in rows]
    print(
        f"SOAK {sys.argv[2]} samples {len(cpu)} "
        f"cpu_mean {sum(cpu)/len(cpu):.1f} cpu_peak {max(cpu):.1f} "
        f"rss_mean_mb {sum(rss)/len(rss)/1024:.0f} rss_peak_mb {max(rss)/1024:.0f}"
    )
EOF
}

run_soak filter-off        off off
run_soak filter-on         on  off
run_soak filter-on-smart   on  on

echo "results in $OUT"
