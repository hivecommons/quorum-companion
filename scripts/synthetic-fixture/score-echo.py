#!/usr/bin/env python3
"""Judges the shipped echo suppression on the two-channel synthetic fixture (#201).

SYNTHETIC. The numbers this prints come from text-to-speech voices on a generated speaker path,
never from a consented recording, and are provisional under #238; the recording #194's session
hands over confirms them. The owner's direction on #201 (2026-12-24) asked for exactly this
judgement without waiting for the call.

It reads the fixture `make-echo-fixture.py` wrote and the `mic-suppressed.raw` the ignored
`echo_scorecard` test in `src-tauri/src/echo.rs` wrote (run by `score-echo.sh`), and reports the
bar's two directions (docs/design.md, "Echo decision"), per case and pooled:

- **left in** — the duplicated call speech remaining in mic: the share of the mic's 100 ms
  windows that hold only the delayed call (the fixture's own-speech track is silent in them)
  that the suppression did not silence, and the share of that echo's energy still present in
  the suppressed output — a window the suppression keeps, it keeps whole.
- **wrongly removed** — the person's own speech: the share of the windows holding the person's
  own speech that were silenced, alone and over the call split out, the share of the own
  speech's energy lost, and every utterance fully or partly removed, a "betty leave" spoken
  over the call among them.

The window grid is the suppressor's own (1600 samples from the stream start) and the activity
threshold is the fixture's -50 dBFS trim level, so a window is labelled from what is actually in
it, not from the placements that put it there.

Usage: score-echo.py <echo-fixture-dir> [--json OUT]
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

import numpy as np

RATE = 16_000
# src-tauri/src/echo.rs: the judged unit, 100 ms.
WINDOW = 1_600
# make-fixture.py trims utterances at -50 dBFS; quieter than that is silence to the fixture.
ACTIVE = 10 ** (-50 / 20)


def read_raw(path: Path) -> np.ndarray:
    return np.frombuffer(path.read_bytes(), "<i2").astype(np.float32) / 32768.0


def windows(signal: np.ndarray) -> np.ndarray:
    """The suppressor's window grid: 100 ms windows from the stream start."""
    return signal[: len(signal) // WINDOW * WINDOW].reshape(-1, WINDOW)


def active(win: np.ndarray) -> np.ndarray:
    return win.max(axis=1) > ACTIVE


def silenced(win: np.ndarray) -> np.ndarray:
    return ~(win.any(axis=1))


def judge(case_dir: Path, meta: dict) -> dict:
    mic = windows(read_raw(case_dir / "mic.raw"))
    own = windows(read_raw(case_dir / "own.raw"))
    echo = windows(read_raw(case_dir / "echo.raw"))
    out = windows(read_raw(case_dir / "mic-suppressed.raw"))
    assert len(out) == len(mic), f"{case_dir}: the suppressor dropped audio"

    own_active, echo_active, quiet = active(own), active(echo), silenced(out)
    # The two directions of the bar, on the windows the ground truth labels.
    echo_only = echo_active & ~own_active  # the duplicated call speech
    kept = ~quiet
    left_in_windows = echo_only & kept
    left_residual = float(np.sum(out[echo_only] ** 2))
    left_before = float(np.sum(mic[echo_only] ** 2))
    own_windows = own_active  # the person's own speech, alone or over the call
    removed = own_windows & quiet
    own_lost = float(np.sum(own[removed] ** 2))
    own_total = float(np.sum(own[own_windows] ** 2))

    utterances = []
    for utterance in meta["utterances"]:
        first, last = int(utterance["start"] * RATE), int(utterance["end"] * RATE)
        span = np.zeros(len(mic), dtype=bool)
        span[first // WINDOW : last // WINDOW + (1 if last % WINDOW else 0)] = True
        hit = span & own_active
        utterances.append({
            **utterance,
            "windows": int(hit.sum()),
            "silenced": int((hit & quiet).sum()),
        })

    return {
        "case": meta["case"],
        "delay_ms": meta["delay_ms"],
        "echo": meta["echo"],
        "own_dbfs": meta["own_dbfs"],
        "left_in": {
            "echo_only_windows": int(echo_only.sum()),
            "not_silenced": int(left_in_windows.sum()),
            "share": round(float(left_in_windows.sum() / max(echo_only.sum(), 1)), 4),
            "energy_residual": left_residual,
            "energy_before": left_before,
            "energy_share": round(left_residual / (left_before + 1e-12), 4),
        },
        "wrongly_removed": {
            "own_windows": int(own_windows.sum()),
            "alone_windows": int((own_windows & ~echo_active).sum()),
            "silenced": int(removed.sum()),
            "silenced_alone": int((removed & ~echo_active).sum()),
            "silenced_over_call": int((removed & echo_active).sum()),
            "share": round(float(removed.sum() / max(own_windows.sum(), 1)), 4),
            "energy_lost": own_lost,
            "energy_total": own_total,
            "energy_share": round(own_lost / (own_total + 1e-12), 4),
            "utterances_fully_removed": [u["text"] for u in utterances if u["silenced"] == u["windows"] and u["windows"]],
            "utterances_partly_removed": [u["text"] for u in utterances if 0 < u["silenced"] < u["windows"]],
        },
        "utterances": utterances,
    }


def report(rows: list[dict]) -> str:
    lines = [
        "Echo scorecard (SYNTHETIC, provisional under #238; the recording #194 hands over confirms)",
        "",
        "left in  = duplicated call speech in mic windows that hold only the delayed call:",
        "           the share not silenced, and the echo energy still present after suppression",
        "removed  = the person's own-speech windows silenced (alone / over the call), and the",
        "           own-speech energy lost; then the utterances fully or partly removed",
        "",
        f"{'case':<22} {'delay':>5}  {'left in':>8} {'energy':>7}  {'own win':>7} {'removed':>9}  {'energy':>7}  utterances hit",
    ]
    for r in rows:
        left, gone = r["left_in"], r["wrongly_removed"]
        hit = gone["utterances_fully_removed"] + gone["utterances_partly_removed"]
        lines.append(
            f"{r['case']:<22} {r['delay_ms']:>4}ms  "
            f"{100 * left['share']:>7.1f}% {100 * left['energy_share']:>6.1f}%  "
            f"{gone['own_windows']:>7} {gone['silenced']:>4}/{gone['own_windows']:<4}  "
            f"{100 * gone['energy_share']:>6.1f}%  {', '.join(hit) if hit else '-'}"
        )
    total = {
        "echo_only": sum(r["left_in"]["echo_only_windows"] for r in rows),
        "left_in": sum(r["left_in"]["not_silenced"] for r in rows),
        "left_energy": sum(r["left_in"]["energy_residual"] for r in rows),
        "left_before": sum(r["left_in"]["energy_before"] for r in rows),
        "own": sum(r["wrongly_removed"]["own_windows"] for r in rows),
        "removed": sum(r["wrongly_removed"]["silenced"] for r in rows),
        "removed_alone": sum(r["wrongly_removed"]["silenced_alone"] for r in rows),
        "own_energy": sum(r["wrongly_removed"]["energy_lost"] for r in rows),
        "own_total": sum(r["wrongly_removed"]["energy_total"] for r in rows),
    }
    lines += [
        f"{'TOTAL':<22}       "
        f"{100 * total['left_in'] / max(total['echo_only'], 1):>7.1f}% "
        f"{100 * total['left_energy'] / max(total['left_before'], 1e-12):>6.1f}%  "
        f"{total['own']:>7} {total['removed']:>4}/{total['own']:<4}  "
        f"{100 * total['own_energy'] / max(total['own_total'], 1e-12):>6.1f}%",
        "",
        f"Own speech silenced while alone (no echo in the window): {total['removed_alone']} of "
        f"{total['own']} own windows. Every own-speech utterance the suppression removed, fully "
        "or partly:",
    ]
    for r in rows:
        for u in r["utterances"]:
            if u["silenced"]:
                lines.append(
                    f"  {r['case']}: {u['silenced']}/{u['windows']} windows, "
                    f"{'over the call' if u['over_call'] else 'alone'}"
                    f"{', the leave phrase' if u['leave'] else ''}: {u['text']}"
                )
    lines.append("")
    return "\n".join(lines)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("fixture", help="the echo fixture directory make-echo-fixture.py wrote")
    parser.add_argument("--json", help="write the full numbers here")
    args = parser.parse_args()

    fixture = Path(args.fixture)
    manifest = json.loads((fixture / "echo-manifest.json").read_text())
    rows = []
    for index, meta in enumerate(manifest["cases"], start=1):
        case_dir = fixture / f"case-{index}-{meta['case']}"
        if not (case_dir / "mic-suppressed.raw").exists():
            sys.exit(f"{case_dir}: no mic-suppressed.raw; run score-echo.sh first")
        rows.append(judge(case_dir, meta))

    print(report(rows), end="")
    if args.json:
        Path(args.json).write_text(json.dumps({
            "synthetic": True,
            "fixture_manifest": manifest,
            "cases": rows,
        }, indent=2) + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
