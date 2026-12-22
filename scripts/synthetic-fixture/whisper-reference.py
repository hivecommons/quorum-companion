#!/usr/bin/env python3
"""Transcribes a phrase fixture the way quorum's shared Whisper service would, for the #148
local-transcription comparison.

The shared service is quorum's realtime tier: faster-whisper `base.en`, int8 on CPU, at the
pinned snapshot 3d3d5dee26484f91867d81cb899cfcf72b96be6c of Systran/faster-whisper-base.en
(quorum deploy/hive-oke/transcription.yaml). This runs that model locally with the request quorum
sends for a companion utterance (quorum src/transcribe.ts): temperature 0, the prompt and the
hotwords built from the meeting's name hint ("Betty") and DEFAULT_TRANSCRIBE_HOTWORDS. It is a
stand-in for the deployed service, not the service itself: the service's own decoding defaults
are not reproduced beyond what quorum sends.

Writes the same hypotheses JSONL the spike B harness writes (scripts/spike-b/score.sh), so
scripts/spike-b/wer.py scores both engines alike.

Usage: whisper-reference.py <fixture-dir> <model-dir> <hypotheses-out.jsonl>
"""

from __future__ import annotations

import glob
import json
import os
import sys
import time

import numpy as np
from faster_whisper import WhisperModel

# quorum src/config.ts DEFAULT_TRANSCRIBE_HOTWORDS, as of hivecommons/quorum main on 2026-12-22.
HOTWORDS = (
    "Betty, leave, hive, hive queue, pull request, PR, issue, board pressure, crux, dibs, docs, "
    "homebrew-hive, hotshot, pluk, promptargs, rationguard, quorum, vexa, quorum-companion, "
    "Kubernetes, KubeCon, CNCF, Spektacular, Spek, Plaud, RFC, inbox, spoke, hub"
)
HINTS = ["Betty"]
PROMPT_MAX_CHARS = 400


def dedupe(words: list[str]) -> list[str]:
    seen, out = set(), []
    for word in (w.strip() for w in words):
        if word and word.lower() not in seen:
            seen.add(word.lower())
            out.append(word)
    return out


def joined(words: list[str], limit: int) -> str:
    out = ""
    for word in words:
        nxt = f"{out}, {word}" if out else word
        if len(nxt) > limit:
            break
        out = nxt
    return out


def main() -> int:
    fixture, model_dir, out = sys.argv[1:4]
    vocabulary = [w.strip() for w in HOTWORDS.split(",")]
    words = dedupe(HINTS + vocabulary)
    prompt = joined(words, PROMPT_MAX_CHARS - 1) + "."  # buildPrompt
    hotwords = joined(dedupe([h.split()[0] for h in HINTS] + vocabulary), PROMPT_MAX_CHARS)
    model = WhisperModel(model_dir, device="cpu", compute_type="int8")
    rows = [json.loads(l) for l in open(os.path.join(fixture, "transcript.jsonl"))]
    phrases = sorted(glob.glob(os.path.join(fixture, "phrase-*.raw")))
    with open(out, "w", encoding="utf-8") as sink:
        for path, row in zip(phrases, rows):
            audio = np.fromfile(path, dtype="<i2").astype(np.float32) / 32768.0
            started = time.perf_counter()
            segments, _ = model.transcribe(
                audio, language="en", temperature=0.0, initial_prompt=prompt, hotwords=hotwords
            )
            text = " ".join(s.text.strip() for s in segments).strip()
            sink.write(
                json.dumps(
                    {
                        "utterance": row["utterance"],
                        "case_file": row["case_file"],
                        "speaker": row["speaker"],
                        "reference": row["text"],
                        "text": text,
                        "audio_ms": int(audio.size / 16),
                        "stt_ms": int((time.perf_counter() - started) * 1000),
                        "engine": "faster-whisper base.en int8 (shared-service stand-in)",
                    }
                )
                + "\n"
            )
    print(f"wrote {len(rows)} hypotheses to {out}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
