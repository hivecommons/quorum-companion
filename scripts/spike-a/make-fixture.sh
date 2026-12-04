#!/usr/bin/env bash
# Builds the synthetic Spike A fixture: real TTS speech (macOS `say`) as 16 kHz mono s16le, one
# file per phrase, with the leading/trailing silence trimmed. The harness places the phrases at
# known offsets over generated noise beds, so the ground truth is exact.
#
# The fixture is SYNTHETIC. It is not a consented recording and must not be presented as one.
#
# Usage: scripts/spike-a/make-fixture.sh <out-dir>
set -euo pipefail

out=${1:?usage: make-fixture.sh OUTDIR}
mkdir -p "$out"

if ! command -v say >/dev/null; then
  echo "say (macOS) is required to synthesize the fixture" >&2
  exit 1
fi
if ! command -v ffmpeg >/dev/null; then
  echo "ffmpeg is required" >&2
  exit 1
fi

phrases=(
  "Hello everyone, let's start the meeting."
  "Betty, what is the status of the hive queue?"
  "Please summarize the action items from last week."
  "The deployment to the west cluster is blocked on the certificate."
  "Betty leave the meeting."
)

i=0
for phrase in "${phrases[@]}"; do
  aiff="$out/phrase-$i.aiff"
  say -v Samantha -o "$aiff" "$phrase"
  ffmpeg -y -loglevel error -i "$aiff" \
    -af "silenceremove=start_periods=1:start_threshold=-50dB:start_silence=0.05,areverse,silenceremove=start_periods=1:start_threshold=-50dB:start_silence=0.05,areverse" \
    -ar 16000 -ac 1 -f s16le "$out/phrase-$i.raw"
  rm -f "$aiff"
  i=$((i + 1))
done

echo "wrote $i phrase files to $out"
