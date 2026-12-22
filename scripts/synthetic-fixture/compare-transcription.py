#!/usr/bin/env python3
"""Reads the local engine against the shared service, per case, against the #148 bar.

Takes two hypotheses files over the same fixture (the local Parakeet engine's, from
scripts/spike-b/score.sh, and the shared Whisper service's, or whisper-reference.py's stand-in)
and scores each case with scripts/spike-b/wer.py's own word error rate and hotword recall. The
bar (docs/design.md, "Local transcription"): the local engine transcribes every "betty leave" the
shared service transcribes on the same audio, and its word error rate and hotword recall are
within a few points of the shared service's on every case.

"betty leave" is judged per utterance on words, punctuation dropped (wer.py's `words`), so
"Betty, leave." counts as the phrase: the hive matches the leave phrase with word boundaries,
not on the comma. wer.py's own hotword column counts the raw substring and is printed as is.

Usage: compare-transcription.py <local.jsonl> <shared.jsonl> [--json OUT]
"""

from __future__ import annotations

import importlib.util
import json
import sys
from pathlib import Path

spec = importlib.util.spec_from_file_location(
    "wer", Path(__file__).resolve().parents[1] / "spike-b" / "wer.py"
)
wer = importlib.util.module_from_spec(spec)
spec.loader.exec_module(wer)


def load(path: str) -> dict[str, dict]:
    return {r["utterance"]: r for r in map(json.loads, open(path)) if r}


def has_leave(text: str) -> bool:
    w = wer.words(text)
    return any(a == "betty" and b == "leave" for a, b in zip(w, w[1:]))


def summary(rows: list[dict]) -> dict:
    errors = total = 0
    recall = {t: [0, 0] for t in wer.HOTWORDS}
    for row in rows:
        e, t = wer.wer(row["reference"], row["text"])
        errors += e
        total += t
        for term, (n, kept) in wer.hotword_recall(row["reference"], row["text"]).items():
            recall[term][0] += n
            recall[term][1] += kept
    n_hot = sum(n for n, _ in recall.values())
    kept_hot = sum(k for _, k in recall.values())
    return {
        "wer": errors / total if total else 0.0,
        "errors": errors,
        "words": total,
        "hotword_recall": kept_hot / n_hot if n_hot else None,
        "hotwords": {t: v for t, v in recall.items() if v[0]},
    }


def main() -> int:
    local, shared = load(sys.argv[1]), load(sys.argv[2])
    if local.keys() != shared.keys():
        sys.exit("the two hypotheses files cover different utterances")
    cases = list(dict.fromkeys(r["case_file"] for r in local.values()))
    result = {"synthetic": True, "cases": {}}
    print(f"{'case':<28} {'local wer':>9} {'shared wer':>10} {'local hot':>9} {'shared hot':>10}")
    for case in cases + ["all"]:
        ids = [u for u, r in local.items() if case in ("all", r["case_file"])]
        a, b = summary([local[u] for u in ids]), summary([shared[u] for u in ids])
        result["cases"][case] = {"local": a, "shared": b}
        fmt = lambda x: "-" if x is None else f"{x:.3f}"
        print(f"{case:<28} {a['wer']:>9.3f} {b['wer']:>10.3f} {fmt(a['hotword_recall']):>9} {fmt(b['hotword_recall']):>10}")

    leaves = [u for u, r in local.items() if has_leave(r["reference"])]
    rows = []
    for u in leaves:
        rows.append({"utterance": u, "reference": local[u]["reference"],
                     "local": local[u]["text"], "shared": shared[u]["text"],
                     "local_has": has_leave(local[u]["text"]),
                     "shared_has": has_leave(shared[u]["text"])})
    missed = [r for r in rows if r["shared_has"] and not r["local_has"]]
    result["betty_leave"] = {"utterances": rows, "missed_by_local_only": len(missed)}
    print("\n'betty leave' per utterance (words, punctuation dropped):")
    for r in rows:
        print(f"  {r['utterance']}  local {'yes' if r['local_has'] else 'NO '}  shared "
              f"{'yes' if r['shared_has'] else 'NO '}  | {r['local']!r} | {r['shared']!r}")
    print(f"missed by the local engine where the shared one heard it: {len(missed)}")
    print("\nper-hotword recall, all cases (local | shared):")
    for term in wer.HOTWORDS:
        a = result["cases"]["all"]["local"]["hotwords"].get(term)
        b = result["cases"]["all"]["shared"]["hotwords"].get(term)
        if a or b:
            print(f"  {term:<14} {a[1]}/{a[0]}  |  {b[1]}/{b[0]}")
    if len(sys.argv) > 3 and sys.argv[3] == "--json":
        Path(sys.argv[4]).write_text(json.dumps(result, indent=2) + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
