#!/usr/bin/env bash
# Runs the #201 echo scorecard (the owner's direction of 2026-12-24): the two-channel synthetic
# fixture through the shipped suppression, then the judgement. The fixture is built by
# make-echo-fixture.py from the #148 synthetic fixture's quiet case; this script runs the
# ignored echo_scorecard test in src-tauri/src/echo.rs, which writes each case's mic back with
# the windows the suppressor judged as echo zeroed, and then score-echo.py reports the bar's two
# directions — the duplicated call speech left in mic and the person's own speech wrongly
# removed — per case and pooled. Every number is SYNTHETIC and provisional under #238; the
# consented recording #194's session hands over confirms them, and the real-call rerun stays on
# its checklist.
#
# --standalone compiles the same echo.rs through scripts/spike-b/harness instead of the app
# crate, for machines that cannot build src-tauri (Linux without the Tauri system libraries):
# the same test, included by path. The in-app run needs the staged smart-turn files any
# app-crate test needs (scripts/fetch-smart-turn.sh); the standalone run does not.
#
# Usage: score-echo.sh [--standalone] <echo-fixture-dir> [--json OUT]
set -euo pipefail

if [ "${1:-}" = "--standalone" ]; then
  STANDALONE=1
  shift
fi
case "${1:-}" in
  --*) printf 'usage: score-echo.sh [--standalone] <echo-fixture-dir> [--json OUT]\n' >&2; exit 2 ;;
esac
FIXTURE="${1:?usage: score-echo.sh [--standalone] <echo-fixture-dir> [--json OUT]}"
shift || true
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"

# The test binary runs with the crate's directory as its working directory (not this script's
# caller's), so a relative fixture path would miss; make it absolute.
FIXTURE="$(cd "$FIXTURE" && pwd)"
export QUORUM_ECHO_FIXTURE="$FIXTURE"

if [ -n "${STANDALONE:-}" ]; then
  ( cd "$ROOT" && cargo test --release --manifest-path scripts/spike-b/harness/Cargo.toml \
      echo_scorecard -- --ignored --nocapture )
else
  ( cd "$ROOT/src-tauri" && cargo test --release echo_scorecard -- --ignored --nocapture )
fi

python3 "$ROOT/scripts/synthetic-fixture/score-echo.py" "$FIXTURE" "$@"
