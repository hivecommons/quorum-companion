#!/usr/bin/env python3
"""Builds the two-channel TTS speech the #185 capture-path soak feeds.

SYNTHETIC. Text-to-speech voices, never a consented recording, and never to be presented as
one. The owner's direction on hivecommons/quorum-companion#185 (2026-12-22) split the resource
envelope: CPU and memory are measured now, on synthetic audio, and this script builds that
audio. Every number it feeds is labelled synthetic and provisional under #238; the real-call
stretches on #194 supersede them.

It speaks with Piper (`piper-tts`, its v0.0.2 GitHub-release voices), the
`scripts/synthetic-fixture/make-fixture.py` tooling, but the two 16 kHz low voices — one per
channel, so the channels are two different speakers that never correlate, which the echo
suppressor's cross-channel search sees as no echo — so no resampling is needed and the output
is raw s16le mono 16 kHz, the format the capture helpers emit:

  <out>/call.raw   the meeting app's channel
  <out>/mic.raw    the microphone channel, opening with two seconds of silence so the two
                   channels do not pause together

The lines are the hotword-rich `LINES` of scripts/spike-b/make-test-audio.sh plus a few
meeting-shaped ones, spoken as phrases separated by 1.2 s pauses — every pause over the
early-turn gate's 100 ms window, so each one hands the trailing 8 s to the smart-turn scorer,
and the commas inside phrases give the mid-turn pauses a real conversation has. Piper's
synthesis samples noise inside the model, so two runs give slightly different audio; the soak
measures cost, which that does not move.

Usage: make-audio.py <out-dir> --voices <piper-voice-dir> [--phrases N]
"""

from __future__ import annotations

import argparse
import struct
import sys
from pathlib import Path

from piper_tts import PiperVoice

RATE = 16_000
# The v0.0.2 release voices (github.com/rhasspy/piper/releases/tag/v0.0.2), one per channel.
VOICES = {
    "call": "voice-en-us-ryan-low/en-us-ryan-low.onnx",
    "mic": "voice-en-us-amy-low/en-us-amy-low.onnx",
}
# The spike B test lines, read to stay in step with them, plus meeting-shaped extras with
# mid-phrase pauses.
BASE_LINES = [
    "Betty, what is on the schedule today?",
    "Can you check the hive queue for me please?",
    "Betty leave, we are done for now.",
    "I opened a pull request on the quorum repository.",
    "The homebrew-hive tap needs an update.",
    "Let's ask Betty to summarize the RFC.",
    "The vllm-d deployment on the cluster is slow.",
    "Betty, please draft an issue for the docs.",
]
EXTRA_LINES = [
    "Right, so, let me share my screen quickly.",
    "I think we covered this last week, but it came up again.",
    "Could you say that again, the connection dropped a word?",
    "That sounds good to me, let's write it down.",
    "I'll take the action item and report back tomorrow.",
    "Before we wrap up, does anyone have anything else?",
]
PAUSE_S = 1.2
MIC_LEAD_S = 2.0


def synthesize(voice: PiperVoice, lines: list[str]) -> bytes:
    pcm = bytearray()
    silence = struct.pack("<h", 0) * int(RATE * PAUSE_S)
    for line in lines:
        for chunk in voice.synthesize(line):
            pcm += chunk.audio_int16_array.tobytes()
        pcm += silence
    return bytes(pcm)


def rms(pcm: bytes) -> float:
    count = len(pcm) // 2
    if count == 0:
        return 0.0
    total = 0
    for (value,) in struct.iter_unpack("<h", pcm):
        total += value * value
    return (total / count) ** 0.5


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path, help="directory to write call.raw and mic.raw into")
    parser.add_argument(
        "--voices", required=True, type=Path, help="directory holding the Piper voices"
    )
    parser.add_argument(
        "--phrases",
        type=int,
        default=14,
        help="phrases per channel (default 14, about a minute of audio; at most 56)",
    )
    args = parser.parse_args()

    lines = (BASE_LINES + EXTRA_LINES) * 4  # the pool --phrases draws from
    if not 1 <= args.phrases <= len(lines):
        # Truncating silently would print the requested count beside fewer phrases, and the
        # summary line is what an operator records beside the numbers.
        parser.error(f"--phrases must be between 1 and {len(lines)}, not {args.phrases}")
    args.out.mkdir(parents=True, exist_ok=True)
    lead = struct.pack("<h", 0) * int(RATE * MIC_LEAD_S)
    for channel, rel in VOICES.items():
        voice = PiperVoice.load(str(args.voices / rel))
        if voice.config.sample_rate != RATE:
            print(
                f"{rel} is {voice.config.sample_rate} Hz, not {RATE}; the soak feeds 16 kHz",
                file=sys.stderr,
            )
            return 2
        channel_lines = lines[: args.phrases]
        pcm = synthesize(voice, channel_lines)
        if channel == "mic":
            pcm = lead + pcm
        path = args.out / f"{channel}.raw"
        path.write_bytes(pcm)
        print(
            f"{path}: {len(pcm) // 2 / RATE:.1f} s, {args.phrases} phrases, "
            f"RMS {rms(pcm):.0f} (the early-turn gate counts 500 as speech)"
        )
    return 0


if __name__ == "__main__":
    sys.exit(main())
