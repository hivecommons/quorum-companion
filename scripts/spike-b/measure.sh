#!/usr/bin/env bash
# The spike B scorecard measurements that do not need the shared fixture
# (hivecommons/hive#21410). Runs the ignored scorecard tests in src-tauri/src/parakeet/
# scorecard.rs and collects:
#   - model download size and time (first use; re-run with an empty MODEL_DIR to measure it),
#   - first-load time on this machine,
#   - one transcription of the test audio (correctness smoke + real-time factor),
#   - CPU and memory over a soak window (default 30 minutes), sampled from ps.
# Battery: run this on battery power and read `pmset -g batt` before and after; on AC the
# scorecard records the CPU duty cycle instead (SPIKE-B.md, on this repository's
# spike/b-parakeet branch, says which was measured).
# Usage: measure.sh [MODEL_DIR] ; env SOAK_SECS=1800 AUDIO=.../test.raw
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
OUT="$ROOT/build/spike-b"
MODEL_DIR="${1:-$OUT/model}"
SOAK_SECS="${SOAK_SECS:-1800}"
export QUORUM_SPIKE_B_MODEL_DIR="$MODEL_DIR"
export QUORUM_SPIKE_B_SOAK_SECS="$SOAK_SECS"

mkdir -p "$OUT"
if [ ! -f "$OUT/test.raw" ]; then
  "$ROOT/scripts/spike-b/make-test-audio.sh" "$OUT"
fi
export QUORUM_SPIKE_B_AUDIO="$OUT/test.raw"

echo "== first use: download (when the cache is empty), cold load, one transcription =="
( cd "$ROOT/src-tauri" && cargo test --release spike_b_first_use -- --ignored --nocapture ) \
  2>&1 | tee "$OUT/first-use.log" | grep SCORECARD

echo "== soak: ${SOAK_SECS}s of looped test audio, CPU and memory sampled every 5 s =="
( cd "$ROOT/src-tauri" && cargo test --release spike_b_soak -- --ignored --nocapture ) \
  > "$OUT/soak.log" 2>&1 &
SOAK_PID=$!
TEST_PID=""
: > "$OUT/soak-ps.log"
while kill -0 "$SOAK_PID" 2>/dev/null; do
  # The test binary is cargo's child; its name is the crate's with a hash (quorum_companion-...).
  if [ -z "$TEST_PID" ]; then
    for pid in $(pgrep -f spike_b_soak 2>/dev/null); do
      if [ "$pid" != "$SOAK_PID" ] && ps -p "$pid" -o comm= 2>/dev/null | grep -q quorum; then
        TEST_PID="$pid"
        break
      fi
    done
  fi
  if [ -n "$TEST_PID" ] && kill -0 "$TEST_PID" 2>/dev/null; then
    ps -p "$TEST_PID" -o pid=,%cpu=,rss=,etime= >> "$OUT/soak-ps.log"
  fi
  sleep 5
done
wait "$SOAK_PID" || ( cat "$OUT/soak.log"; exit 1 )
grep SCORECARD "$OUT/soak.log"

echo "== battery (read on this machine; on AC this stays 100%) =="
pmset -g batt | tee -a "$OUT/soak.log"

python3 - "$OUT/soak-ps.log" <<'EOF'
import sys
rows = [l.split() for l in open(sys.argv[1]) if l.strip()]
if rows:
    cpu = [float(r[1]) for r in rows]
    rss = [int(r[2]) for r in rows]
    cpu.sort(); rss.sort()
    n = len(cpu)
    print(f"SCORECARD soak_samples {n} cpu_median {cpu[n//2]:.1f} cpu_p95 {cpu[int(n*0.95)]:.1f} rss_median_mb {rss[n//2]/1024:.0f} rss_max_mb {max(rss)/1024:.0f}")
EOF
echo "results in $OUT"
