#!/usr/bin/env python3
"""The smart-turn false-early-end scorecard on a phrase fixture, across thresholds (#148).

Two probes, both through quorum's own detector (tools/smart-turn/server.py: the pinned
smart-turn-v3.2-cpu.onnx, Whisper features, left padding to 8 s), which the companion's in-process
front end is held to by the parity tests in src-tauri/src/smart_turn.rs:

1. quorum's C1 scorecard, unchanged: tools/smart-turn/score.py's `probe` on every phrase-NN.raw
   (prefixes at 40/60/80 percent plus 100 ms of silence are mid-turn pauses, a `complete` there is
   a false early end; the whole phrase plus 100 ms is the true end), here also split by case and
   swept over more thresholds.
2. The companion's own trigger: each case WAV is walked through a copy of the pause gate in
   src-tauri/src/turn.rs (20 ms frames, RMS 500 is speech, an utterance with 300 ms of speech that
   has been quiet for 100 ms is scored on its trailing 8 s, 500 ms of silence closes it), and every
   point the gate scores is judged against the fixture's transcript: before a speaker on the
   transcript finished their turn is a mid-turn signal (a `complete` there is a false early end),
   after the turn's last word is its end. The audio is the recording as captured, with the speech
   filter off, as the #194 session records it.

The bar this is read against is in docs/design.md, "Enablement decision" item 2: zero false early
ends at the operating threshold, on every case, while the early end still beats the 500 ms
silence rule on most of the addressed phrases.

Usage: score-turn.py <fixture-dir> --quorum <quorum checkout> [--model PATH] [--json OUT]
"""

from __future__ import annotations

import argparse
import glob
import json
import os
import sys
import wave
from collections import defaultdict

import numpy as np

THRESHOLDS = (0.5, 0.6, 0.7, 0.8, 0.9, 0.95, 0.98, 0.99)
RATE = 16_000

# src-tauri/src/turn.rs
FRAME_MS = 20
FRAME_SAMPLES = RATE * FRAME_MS // 1000
SPEECH_RMS = 500.0
MIN_SPEECH_MS = 300
SILENCE_MS = 500
EARLY_MS = 100
MAX_SEGMENT_MS = 20_000
WINDOW_SAMPLES = 8 * RATE
# A pause that starts this close to a turn's recorded end is the end, not a mid-turn pause: the
# 20 ms frame grid and the -50 dBFS trim of the last word.
END_SLACK_S = 0.06


def gate_hints(pcm: np.ndarray) -> list[tuple[int, np.ndarray]]:
    """(sample index, trailing 8 s as float32) for every pause turn.rs's Gate would score."""
    hints = []
    is_open = hinted = False
    speech_ms = silent_ms = utterance_ms = 0
    for frame in range(pcm.size // FRAME_SAMPLES):
        chunk = pcm[frame * FRAME_SAMPLES : (frame + 1) * FRAME_SAMPLES].astype(np.float64)
        speech = np.sqrt(np.mean(chunk**2)) >= SPEECH_RMS
        if not is_open:
            if not speech:
                continue
            is_open, speech_ms, silent_ms, utterance_ms, hinted = True, 0, 0, 0, False
        utterance_ms += FRAME_MS
        if speech:
            speech_ms += FRAME_MS
            silent_ms = 0
            hinted = False
        else:
            silent_ms += FRAME_MS
            if not hinted and silent_ms >= EARLY_MS and speech_ms >= MIN_SPEECH_MS:
                hinted = True
                end = (frame + 1) * FRAME_SAMPLES
                tail = pcm[max(0, end - WINDOW_SAMPLES) : end].astype(np.float32) / 32768.0
                hints.append((end, tail))
        if silent_ms >= SILENCE_MS or utterance_ms >= MAX_SEGMENT_MS:
            is_open, speech_ms, silent_ms, utterance_ms, hinted = False, 0, 0, 0, False
    return hints


def classify(pause_start: float, rows: list[dict]) -> tuple[str, dict | None]:
    """`mid` when a turn on the transcript is still going, `end` right after one ended."""
    live = [r for r in rows if r["start"] <= pause_start < r["end"] - END_SLACK_S]
    if live:
        return "mid", live[0]
    ended = [r for r in rows if r["end"] - END_SLACK_S <= pause_start <= r["end"] + 0.5]
    if ended:
        return "end", max(ended, key=lambda r: r["end"])
    return "other", None


def walk(detector, fixture: str, rows: list[dict]) -> dict:
    recording = os.path.join(fixture, "recording")
    by_case = defaultdict(list)
    for row in rows:
        by_case[row["case_file"]].append(row)
    points = []
    for case_file, case_rows in by_case.items():
        with wave.open(os.path.join(recording, case_file)) as handle:
            pcm = np.frombuffer(handle.readframes(handle.getnframes()), dtype="<i2")
        for end, tail in gate_hints(pcm):
            pause_start = (end - EARLY_MS * RATE // 1000) / RATE
            kind, row = classify(pause_start, case_rows)
            probability, _ = detector.predict(tail)
            points.append(
                {
                    "case": case_rows[0]["case"],
                    "at_s": round(end / RATE, 3),
                    "kind": kind,
                    "utterance": row["utterance"] if row else None,
                    "addressed": bool(row and row["addressed"]),
                    "probability": probability,
                }
            )
    cases = sorted({r["case"] for r in rows}, key=[r["case"] for r in rows].index)
    table = {}
    for threshold in THRESHOLDS:
        per_case = {}
        for case in cases + ["all"]:
            pts = [p for p in points if case in ("all", p["case"])]
            turns = [r for r in rows if case in ("all", r["case"])]
            addressed = [r for r in turns if r["addressed"]]
            early = {p["utterance"] for p in pts if p["kind"] == "end" and p["probability"] >= threshold}
            per_case[case] = {
                "mid_points": sum(p["kind"] == "mid" for p in pts),
                "false_early_ends": sum(
                    p["kind"] == "mid" and p["probability"] >= threshold for p in pts
                ),
                "turns_cut_early": len(
                    {p["utterance"] for p in pts if p["kind"] == "mid" and p["probability"] >= threshold}
                ),
                "end_points": sum(p["kind"] == "end" for p in pts),
                "early_true_ends": len(early),
                "turns": len(turns),
                "addressed_early_ends": sum(r["utterance"] in early for r in addressed),
                "addressed": len(addressed),
                "other_points_complete": sum(
                    p["kind"] == "other" and p["probability"] >= threshold for p in pts
                ),
            }
        table[str(threshold)] = per_case
    return {"points": points, "thresholds": table}


def quorum_probe(detector, score, phrases, rows) -> dict:
    result = score.probe(detector, phrases)
    mids = [result["mid"][str(f)] for f in score.MID_FRACTIONS]
    full = result["full"]
    cases = sorted({r["case"] for r in rows}, key=[r["case"] for r in rows].index)
    table = {}
    for threshold in THRESHOLDS:
        per_case = {}
        for case in cases + ["all"]:
            idx = [i for i, r in enumerate(rows) if case in ("all", r["case"])]
            addressed = [i for i in idx if rows[i]["addressed"]]
            per_case[case] = {
                "false_early_ends": sum(m[i] >= threshold for m in mids for i in idx),
                "mid_probes": len(mids) * len(idx),
                "true_ends": sum(full[i] >= threshold for i in idx),
                "phrases": len(idx),
                "addressed_true_ends": sum(full[i] >= threshold for i in addressed),
                "addressed": len(addressed),
            }
        table[str(threshold)] = per_case
    result["thresholds_by_case"] = table
    result["max_mid_probability"] = max(max(m) for m in mids)
    return result


def main() -> int:
    parser = argparse.ArgumentParser(description="smart-turn false-early-end scorecard (#148)")
    parser.add_argument("fixture")
    parser.add_argument("--quorum", required=True, help="a hivecommons/quorum checkout")
    parser.add_argument("--model", default=os.environ.get("SMART_TURN_MODEL"))
    parser.add_argument("--json", default=None)
    args = parser.parse_args()

    sys.path.insert(0, os.path.join(args.quorum, "tools", "smart-turn"))
    import score  # quorum's tools/smart-turn/score.py, and through it server.Detector

    rows = [json.loads(l) for l in open(os.path.join(args.fixture, "transcript.jsonl"))]
    phrases = score.load_phrases(args.fixture)
    if len(phrases) != len(rows) or not phrases:
        sys.exit(f"{len(phrases)} phrases but {len(rows)} transcript rows in {args.fixture}")
    detector = score.Detector(args.model or score.DEFAULT_MODEL)

    result = {
        "synthetic": True,
        "quorum_c1": quorum_probe(detector, score, phrases, rows),
        "gate_walk": walk(detector, args.fixture, rows),
    }

    c1 = result["quorum_c1"]["thresholds_by_case"]
    gw = result["gate_walk"]["thresholds"]
    cases = list(c1["0.5"])
    print(f"SYNTHETIC fixture: {len(phrases)} phrases, cases {', '.join(cases[:-1])}")
    print("\nquorum score.py probe: false early ends (mid probes) / true ends, per case")
    print(f"{'th':>5}  " + "  ".join(f"{c:>16}" for c in cases))
    for th in THRESHOLDS:
        cells = [f"{c1[str(th)][c]['false_early_ends']}/{c1[str(th)][c]['mid_probes']} {c1[str(th)][c]['true_ends']}/{c1[str(th)][c]['phrases']}" for c in cases]
        print(f"{th:>5}  " + "  ".join(f"{x:>16}" for x in cells))
    print("\nturn.rs gate walk: false early ends (mid points) / early true ends (turns), per case")
    print(f"{'th':>5}  " + "  ".join(f"{c:>16}" for c in cases))
    for th in THRESHOLDS:
        cells = [f"{gw[str(th)][c]['false_early_ends']}/{gw[str(th)][c]['mid_points']} {gw[str(th)][c]['early_true_ends']}/{gw[str(th)][c]['turns']}" for c in cases]
        print(f"{th:>5}  " + "  ".join(f"{x:>16}" for x in cells))
    print("\naddressed phrases ended early (score.py full probe | gate walk):")
    for th in THRESHOLDS:
        a, g = c1[str(th)]["all"], gw[str(th)]["all"]
        print(f"{th:>5}  {a['addressed_true_ends']}/{a['addressed']}  |  {g['addressed_early_ends']}/{g['addressed']}")
    mid_max = max(
        result["quorum_c1"]["max_mid_probability"],
        max((p["probability"] for p in result["gate_walk"]["points"] if p["kind"] == "mid"), default=0),
    )
    result["max_mid_probability_any_probe"] = mid_max
    print(f"\nhighest mid-turn probability on any probe: {mid_max:.4f}")
    print("sanity: silence {silence:.3f}, noise {noise:.3f}".format(**result["quorum_c1"]["sanity"]))
    if args.json:
        with open(args.json, "w", encoding="utf-8") as handle:
            json.dump(result, handle, indent=2)
        print(f"wrote {args.json}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
