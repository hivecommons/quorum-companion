#!/usr/bin/env python3
"""Word error rate and hotword recall for spike B (hivecommons/hive#21410).

Scores the hypotheses the scorecard harness emits (hypotheses.jsonl: one JSON object per
utterance with `text`, `reference` and `stt_ms`) against their references. With
--smoke it instead scores a plain reference text file (one line per utterance) against a
single hypothesis block, for the local `say` smoke test only. With --by-case it groups the
rows by their `case_file` and scores each group separately, the form the speech filter's
filter-off/filter-on row (quorum-companion#160) is read in: one block per fixture case.
The defaults' accuracy numbers come from the shared consented fixture
(quorum-companion#148); the synthetic fixture's numbers (quorum-companion#160,
scripts/spike-b/make-synthetic-fixture.sh) are the provisional row recorded in SPIKE-A.md,
superseded by that recording. An utterance set whose references are all empty (the
no-speech case) has no reference words: its score reports inserted words instead of a
ratio.

Usage:
  wer.py hypotheses.jsonl
  wer.py --by-case hypotheses.jsonl
  wer.py --smoke reference.txt hypothesis.txt
"""

import json
import re
import sys

# The words the RFC's scorecard cares about: wake words, the leave phrase, the project's
# vocabulary. Recall is per term: how many reference occurrences appear in the hypothesis.
HOTWORDS = [
    "betty",
    "betty leave",
    "hive queue",
    "quorum",
    "hive",
    "pull request",
    "homebrew-hive",
    "vllm-d",
    "rfc",
    "issue",
]


def words(text: str) -> list[str]:
    return re.findall(r"[a-z0-9]+(?:[-'][a-z0-9]+)*", text.lower())


def wer(ref: str, hyp: str) -> tuple[int, int]:
    """Levenshtein distance over words; returns (errors, reference words)."""
    r, h = words(ref), words(hyp)
    d = [[0] * (len(h) + 1) for _ in range(len(r) + 1)]
    for i in range(len(r) + 1):
        d[i][0] = i
    for j in range(len(h) + 1):
        d[0][j] = j
    for i in range(1, len(r) + 1):
        for j in range(1, len(h) + 1):
            d[i][j] = min(
                d[i - 1][j] + 1,
                d[i][j - 1] + 1,
                d[i - 1][j - 1] + (r[i - 1] != h[j - 1]),
            )
    return d[len(r)][len(h)], len(r)


def hotword_recall(ref: str, hyp: str) -> dict[str, tuple[int, int]]:
    """Per hotword: (occurrences in the reference, of which present in the hypothesis)."""
    r, h = ref.lower(), hyp.lower()
    out = {}
    for term in HOTWORDS:
        n = r.count(term)
        kept = h.count(term) if n else 0
        out[term] = (n, min(kept, n) if n else 0)
    return out


def score(pairs: list[tuple[str, str]], stt_ms: list[int]) -> None:
    errors = total = 0
    recall = {t: [0, 0] for t in HOTWORDS}
    for ref, hyp in pairs:
        e, t = wer(ref, hyp)
        errors += e
        total += t
        for term, (n, kept) in hotword_recall(ref, hyp).items():
            recall[term][0] += n
            recall[term][1] += kept
    print(f"utterances {len(pairs)}")
    if total:
        print(f"wer {errors / total:.3f} ({errors} errors over {total} reference words)")
    else:
        # A no-speech case: nothing was said, so every hypothesis word is an insertion and
        # there is no ratio to take.
        print(f"wer n/a ({errors} inserted words over 0 reference words)")
    for term, (n, kept) in recall.items():
        if n:
            print(f"hotword {term!r} recall {kept}/{n} = {kept / n:.2f}")
    if stt_ms:
        stt_ms.sort()
        n = len(stt_ms)
        print(
            f"stt_ms median {stt_ms[n // 2]} p95 {stt_ms[int(n * 0.95)]} max {stt_ms[-1]}"
        )


def main() -> None:
    args = [a for a in sys.argv[1:]]
    by_case = False
    if args and args[0] == "--by-case":
        by_case = True
        args = args[1:]
    if len(args) == 3 and args[0] == "--smoke":
        refs = open(args[1]).read().splitlines()
        hyps = [l for l in open(args[2]).read().splitlines() if l.strip()]
        print("SMOKE (synthetic speech; not the fixture number)")
        score(list(zip(refs, hyps))[: len(hyps)], [])
        return
    rows = []
    with open(args[0]) as f:
        for line in f:
            if not line.strip():
                continue
            rows.append(json.loads(line))
    if by_case:
        cases = {}
        for row in rows:
            cases.setdefault(row.get("case_file", ""), []).append(row)
        for case_file in cases:
            print(f"case {case_file}")
            score([(r["reference"], r["text"]) for r in cases[case_file]],
                  [r.get("stt_ms", 0) for r in cases[case_file]])
        return
    score([(r["reference"], r["text"]) for r in rows],
          [r.get("stt_ms", 0) for r in rows])


if __name__ == "__main__":
    main()
