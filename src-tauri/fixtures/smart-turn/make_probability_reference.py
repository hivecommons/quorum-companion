#!/usr/bin/env python3
"""Generate probability_reference.json, the inference fixture for src-tauri/src/smart_turn.rs.

Records what the quorum sidecar (hivecommons/quorum `tools/smart-turn/server.py`) returns for two
known inputs, with the same onnxruntime session options (one thread each way, every graph
optimization, CPU) and the same model file the companion bundles:

- `silence`: one second of digital silence, whose features are -1.5 everywhere;
- `mel_reference`: the PCM in mel_reference.json, through `WhisperFeatureExtractor` exactly as
  make_mel_reference.py does.

Run it once with the model staged by scripts/fetch-smart-turn.sh and without PyTorch installed:

    python3 -m venv .venv && . .venv/bin/activate
    pip install numpy==2.5.5 transformers==5.25.1 onnxruntime==1.24.4
    python src-tauri/fixtures/smart-turn/make_probability_reference.py

The Rust test (`smart_turn::tests::scores_known_inputs_like_the_sidecar`) loads the bundled ONNX
Runtime, runs the companion's own front end and model, and must land within 2e-3 of these.
"""

from __future__ import annotations

import json
import os
import sys

import numpy as np
import onnxruntime as ort
from transformers import WhisperFeatureExtractor
from transformers.utils import is_torch_available

SAMPLE_RATE = 16_000
WINDOW_SAMPLES = 8 * SAMPLE_RATE
HERE = os.path.dirname(os.path.abspath(__file__))
MODEL = os.path.join(HERE, "..", "..", "smart-turn", "smart-turn-v3.2-cpu.onnx")
OUT = os.path.join(HERE, "probability_reference.json")


def features(audio: np.ndarray) -> np.ndarray:
    window = audio[-WINDOW_SAMPLES:]
    window = np.pad(window, (WINDOW_SAMPLES - window.shape[0], 0), mode="constant")
    return WhisperFeatureExtractor(chunk_length=8)(
        window,
        sampling_rate=SAMPLE_RATE,
        return_tensors="np",
        padding="max_length",
        max_length=WINDOW_SAMPLES,
        truncation=True,
        do_normalize=True,
    ).input_features.astype(np.float32)


def main() -> int:
    if is_torch_available():
        print("uninstall torch: the sidecar uses the numpy extractor path", file=sys.stderr)
        return 1
    options = ort.SessionOptions()
    options.inter_op_num_threads = 1
    options.intra_op_num_threads = 1
    options.graph_optimization_level = ort.GraphOptimizationLevel.ORT_ENABLE_ALL
    session = ort.InferenceSession(MODEL, sess_options=options, providers=["CPUExecutionProvider"])

    def probability(audio: np.ndarray) -> float:
        output = session.run(None, {"input_features": features(audio)})[0]
        return float(np.asarray(output).reshape(-1)[0])

    with open(os.path.join(HERE, "mel_reference.json"), encoding="utf-8") as handle:
        pcm = np.asarray(json.load(handle)["pcm_s16"], dtype=np.int16)
    reference = {
        "generator": "make_probability_reference.py",
        "onnxruntime": ort.__version__,
        "transformers": __import__("transformers").__version__,
        "silence": round(probability(np.zeros(SAMPLE_RATE, dtype=np.float32)), 6),
        "mel_reference": round(probability(pcm.astype(np.float32) / 32768.0), 6),
    }
    with open(OUT, "w", encoding="utf-8") as handle:
        json.dump(reference, handle, indent=2)
        handle.write("\n")
    print(f"wrote {OUT}: {reference}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
