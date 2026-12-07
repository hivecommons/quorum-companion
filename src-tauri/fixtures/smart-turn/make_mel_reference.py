#!/usr/bin/env python3
"""Generate mel_reference.json, the parity fixture for src-tauri/src/smart_turn.rs.

The companion's smart-turn front end must produce the same log-mel features as the quorum
sidecar (hivecommons/quorum `tools/smart-turn/server.py`), which feeds smart-turn v3.2 with
HuggingFace's `WhisperFeatureExtractor(chunk_length=8)`, `do_normalize=True`, after left-padding
the audio to 8 s. This script runs exactly that on a fixed, generated input and records the
input PCM plus the expected features for the frames the test checks.

Run it once, with the versions quorum pins in `tools/smart-turn/requirements.txt` and without
PyTorch installed (the sidecar uses transformers' numpy path, not the torch one):

    python3 -m venv .venv && . .venv/bin/activate
    pip install numpy==2.5.5 transformers==5.25.1
    python src-tauri/fixtures/smart-turn/make_mel_reference.py

Regenerate only when the upstream extractor or the model's preprocessing changes; the Rust test
(`smart_turn::tests::matches_whisper_feature_extractor`) fails if the front end drifts.
"""

from __future__ import annotations

import json
import os
import sys

import numpy as np
import transformers
from transformers import WhisperFeatureExtractor
from transformers.utils import is_torch_available

SAMPLE_RATE = 16_000
WINDOW_SAMPLES = 8 * SAMPLE_RATE
# Half a second of input: it lands in the last 50 frames after left padding.
INPUT_SAMPLES = SAMPLE_RATE // 2
# Two frames inside the padding, then every frame from just before the input starts to the end.
FRAMES = [0, 400] + list(range(745, 800))
OUT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "mel_reference.json")


def make_input() -> np.ndarray:
    """A voiced glide (120 to 220 Hz, eight harmonics) with a 150 ms pause, plus light noise."""
    t = np.arange(INPUT_SAMPLES) / SAMPLE_RATE
    phase = 2 * np.pi * np.cumsum(np.linspace(120.0, 220.0, INPUT_SAMPLES)) / SAMPLE_RATE
    voiced = sum(np.sin(h * phase) / h for h in range(1, 9))
    envelope = np.where((t > 0.2) & (t < 0.35), 0.0, 1.0)
    noise = np.random.default_rng(21472).normal(0.0, 0.01, INPUT_SAMPLES)
    signal = 0.3 * voiced * envelope + noise
    return np.clip(np.round(signal * 32768.0), -32768, 32767).astype(np.int16)


def main() -> int:
    if is_torch_available():
        print("uninstall torch: the sidecar uses the numpy extractor path", file=sys.stderr)
        return 1
    pcm = make_input()
    audio = pcm.astype(np.float32) / 32768.0
    window = np.pad(audio, (WINDOW_SAMPLES - audio.shape[0], 0), mode="constant")
    features = WhisperFeatureExtractor(chunk_length=8)(
        window,
        sampling_rate=SAMPLE_RATE,
        return_tensors="np",
        padding="max_length",
        max_length=WINDOW_SAMPLES,
        truncation=True,
        do_normalize=True,
    ).input_features[0]
    assert features.shape == (80, 800), features.shape
    reference = {
        "generator": "make_mel_reference.py",
        "numpy": np.__version__,
        "transformers": transformers.__version__,
        "pcm_s16": pcm.tolist(),
        "frames": FRAMES,
        "features": [[round(float(v), 6) for v in features[:, f]] for f in FRAMES],
    }
    with open(OUT, "w", encoding="utf-8") as handle:
        json.dump(reference, handle, separators=(",", ":"))
        handle.write("\n")
    print(f"wrote {OUT}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
