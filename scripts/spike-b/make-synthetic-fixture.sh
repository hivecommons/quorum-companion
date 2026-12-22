#!/usr/bin/env bash
# Builds the synthetic fixture that scores the speech filter's cost to transcription
# (quorum-companion#160): the WER / hotword-recall row SPIKE-A.md left unclaimed, filled on
# synthetic audio per the direction recorded on that issue (measure it now on synthetic audio,
# do not wait for the real recording; provisional under #238, superseded by the #194 session).
#
# The fixture is SYNTHETIC, exactly like SPIKE-A's: it is not a consented recording and must not
# be presented as one. The consented real call (#148, session #194) still decides the default;
# this row is the provisional synthetic evidence the direction asks for.
#
# Input: <phrases-dir> holds phrase-NN.raw (16 kHz mono s16le, one file per utterance) plus
# reference.txt (one line per phrase, the known transcript) — the convention
# scripts/spike-b/make-test-audio.sh writes. On macOS its lines come from `say`; this run's
# phrases came from piper on Linux (recorded in SPIKE-A.md), because `say` does not exist there.
# The mixer normalizes each phrase to a fixed speech RMS, so any TTS gives the same levels.
#
# Output: <out-dir> is one spike-b fixture directory (phrase-NN.raw plus transcript.jsonl, the
# unit scripts/spike-b/score.sh --filter-ab consumes): the whole phrase set once per case, in
# phrase order, cases in the order below, `case_file` naming the case:
#
#   quiet     the phrase over silence (400 ms of bed each side)
#   noisy     the phrase over the pink-ish bed of SPIKE-A's noisy case (~5 dB SNR)
#   soft      the phrase at a quarter level over the ~900 RMS bed of SPIKE-A's soft case
#   nospeech  the noisy bed with no speech and empty references (scores inserted words)
#   music     the phrase over a synthetic tone bed (a chord progression, ~-10 dB)
#
# The beds use the same deterministic generator SPIKE-A's harness uses (xorshift64 white noise
# through a one-pole lowpass), seeded fixed and consumed continuously through each case, so the
# same phrases always produce byte-identical fixture files.
#
# Usage: make-synthetic-fixture.sh <phrases-dir> <out-dir>
set -euo pipefail

in=${1:?usage: make-synthetic-fixture.sh <phrases-dir> <out-dir>}
out=${2:?usage: make-synthetic-fixture.sh <phrases-dir> <out-dir>}
[ -f "$in/reference.txt" ] || { echo "$in/reference.txt is required (one line per phrase)" >&2; exit 1; }

python3 - "$in" "$out" <<'PY'
import json
import math
import os
import struct
import sys

SR = 16_000
# The speech level every phrase is normalized to (int16 RMS), so the cases' SNRs hold for any
# TTS voice. A quarter of it is SPIKE-A's soft-speaker level (~1500 over a ~900 RMS bed).
SPEECH_RMS = 6000.0
PAD_MS = 400

in_dir, out_dir = sys.argv[1], sys.argv[2]

def read_phrases():
    names = sorted(n for n in os.listdir(in_dir)
                   if n.startswith("phrase-") and n.endswith(".raw"))
    lines = [l.strip() for l in open(os.path.join(in_dir, "reference.txt"))
             if l.strip()]
    if len(names) != len(lines):
        sys.exit(f"{len(names)} phrase files but {len(lines)} reference lines")
    pcm = []
    orig_rms = []
    for n in names:
        with open(os.path.join(in_dir, n), "rb") as f:
            raw = f.read()
        samples = list(struct.unpack(f"<{len(raw)//2}h", raw[:len(raw)//2*2]))
        # Trim leading/trailing silence below -50 dB, keeping 50 ms of margin — the same cut
        # make-fixture.sh's ffmpeg silenceremove makes, so a phrase's edges are speech.
        thresh = 32768.0 * 10 ** (-50 / 20)
        speech = [i for i, s in enumerate(samples) if abs(s) >= thresh]
        if speech:
            pad = SR * 50 // 1000
            lo = max(0, speech[0] - pad)
            hi = min(len(samples), speech[-1] + 1 + pad)
            samples = samples[lo:hi]
        # Normalize to the fixed speech level (the level the cases' SNRs are stated against).
        rms = math.sqrt(sum(s*s for s in samples) / len(samples)) if samples else 0.0
        orig_rms.append(round(rms))
        gain = (SPEECH_RMS / rms) if rms > 0 else 1.0
        pcm.append([max(-32768, min(32767, int(s*gain))) for s in samples])
    return names, lines, pcm, orig_rms

class Bed:
    """The deterministic pink-ish bed of SPIKE-A's harness: xorshift64 white noise through a
    one-pole lowpass (white*0.3 + lp*3.0), scaled to a target RMS. The state runs continuously
    through a case, so consecutive takes differ but the whole case is reproducible."""
    def __init__(self, rms):
        self.state = 0x2545F4914F6CDD1D
        self.lp = 0.0
        self.rms = rms

    def take(self, n):
        out = []
        for _ in range(n):
            self.state ^= (self.state << 13) & 0xFFFFFFFFFFFFFFFF
            self.state ^= self.state >> 7
            self.state ^= (self.state << 17) & 0xFFFFFFFFFFFFFFFF
            white = (self.state / 0xFFFFFFFFFFFFFFFF) * 2.0 - 1.0
            self.lp = 0.98 * self.lp + 0.02 * white
            out.append(white * 0.3 + self.lp * 3.0)
        cur = math.sqrt(sum(v*v for v in out) / len(out)) if out else 0.0
        gain = (self.rms / cur) if cur > 0 else 0.0
        return [v * gain for v in out]

class Music:
    """A synthetic music-like bed: a repeating four-chord progression (root triads plus a bass
    tone an octave down, 1.5 s per chord with a slow fade between), scaled to a target RMS.
    Tones, not a recording: no licensing, fully deterministic."""
    CHORDS = [(220.0, 261.63, 329.63), (174.61, 220.0, 261.63),
              (196.0, 246.94, 293.66), (261.63, 329.63, 392.0)]
    CHORD_S = 1.5

    def __init__(self, rms):
        self.rms = rms
        self.pos = 0

    def _sample(self, t):
        chord = self.CHORDS[int(t / self.CHORD_S) % len(self.CHORDS)]
        # Fade the triad in and out over each chord; the bass runs through.
        beat = (t % self.CHORD_S) / self.CHORD_S
        env = min(1.0, beat / 0.1, (1.0 - beat) / 0.1)
        v = 0.6 * math.sin(2*math.pi*chord[0]/2*t)
        for f in chord:
            v += env * math.sin(2*math.pi*f*t)
        return v / 3.0

    def take(self, n):
        out = [self._sample((self.pos + i) / SR) for i in range(n)]
        self.pos += n
        cur = math.sqrt(sum(v*v for v in out) / len(out)) if out else 0.0
        gain = (self.rms / cur) if cur > 0 else 0.0
        return [v * gain for v in out]

names, lines, pcm, orig_rms = read_phrases()
pad_n = SR * PAD_MS // 1000

# Each case consumes its own bed generator, so cases are independent and reproducible.
noisy_rms = SPEECH_RMS * 10 ** (-5.0 / 20.0)   # SPIKE-A's noisy case: ~5 dB SNR
cases = [
    ("quiet",    None),               # silence: the phrase as spoken, with digital-silence pads
    ("noisy",    Bed(noisy_rms)),
    ("soft",     Bed(900.0)),          # SPIKE-A's soft case: quarter level over ~900 RMS
    ("nospeech", Bed(noisy_rms)),      # the noisy bed alone; empty references
    ("music",    Music(SPEECH_RMS * 0.3)),  # ~-10 dB music-like bed
]

os.makedirs(out_dir, exist_ok=True)
transcript = []
n = 0
for case_name, bed in cases:
    speech_gain = 0.25 if case_name == "soft" else 1.0
    for i, phrase in enumerate(pcm):
        n += 1
        length = len(phrase) + 2 * pad_n
        bed_pcm = bed.take(length) if bed else [0.0] * length
        if case_name == "nospeech":
            speech = [0.0] * length
        else:
            # The phrase sits between the two bed pads, where the utterance would be.
            speech = ([0.0] * pad_n + [s * speech_gain for s in phrase]
                      + [0.0] * (length - pad_n - len(phrase)))
        mixed = [max(-32768, min(32767, int(b + s))) for b, s in zip(bed_pcm, speech)]
        with open(os.path.join(out_dir, f"phrase-{n:03d}.raw"), "wb") as f:
            f.write(struct.pack(f"<{len(mixed)}h", *mixed))
        text = "" if case_name == "nospeech" else lines[i]
        transcript.append({"utterance": f"u{n:03d}", "case_file": case_name,
                           "speaker": "A", "text": text, "start": 0, "end": 0,
                           "addressed": False})

with open(os.path.join(out_dir, "transcript.jsonl"), "w") as f:
    for row in transcript:
        f.write(json.dumps(row) + "\n")

print(f"fixture: {n} phrases ({len(pcm)} per case over {len(cases)} cases) in {out_dir}")
print(f"phrases normalized to RMS {SPEECH_RMS:.0f} (was {orig_rms}); "
      f"noisy and nospeech bed RMS {noisy_rms:.0f}, soft bed RMS 900 at quarter speech, "
      f"music bed RMS {SPEECH_RMS*0.3:.0f}")
PY
