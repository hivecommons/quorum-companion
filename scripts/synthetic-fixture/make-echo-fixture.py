#!/usr/bin/env python3
"""Builds the two-channel synthetic echo fixture for the #201 scorecard.

SYNTHETIC. Text-to-speech voices on a generated speaker path, never a consented recording, and
never to be presented as one. Under the owner's direction on
hivecommons/quorum-companion#201 (2026-12-24) the echo scorecard runs on this fixture without
waiting for the real call: the numbers it produces are labelled synthetic and provisional under
#238, and the consented recording #194's session hands over confirms them.

The two channels, from the existing project audio:

- `call.raw` is the #148 synthetic fixture's quiet case as is (`recording/case-1-quiet.wav`,
  speaker A at -20 dBFS, eight turns over 35 s), built by `make-fixture.py` — the far end of the
  call.
- `mic.raw` is what the person's microphone hears on laptop speakers: their own speech (speaker
  B, six utterances from the spike scripts' lines — two alone in the call's gaps, three over the
  call's speech with a "Betty leave" among them, one straddling a gap and the turn after it)
  mixed with the call delayed and attenuated the way laptop speakers reach a microphone.

The speaker path is not `make-fixture.py`'s `room()`: that model (a 4th-order 300-6000 Hz
bandpass plus a reverberant tail normalized to unit energy, so the tail carries ~99% of the
power) is the far-conversation model of the noisy case, and it decorrelates a copy of its input
to a correlation of ~0.2 — below the suppression's 0.6 match threshold, which would measure the
model, not the suppression. A laptop's own speaker and microphone are centimetres apart on the
same chassis, so the direct path dominates: `speaker_path()` below is a 2nd-order 250 Hz
high-pass (a small driver's roll-off) followed by a 20 ms exponentially decaying early-reflection
tail at a quarter of the direct path's energy. On the fixture's speech that path keeps a
best-lag correlation of ~0.6 with the call — around the shipped threshold, so the scorecard
measures on which side of it a laptop echo lands. The sensitivity is real and named in the
results: a steeper roll-off decorrelates further, and the real recording judges the model.

The cases: SPIKE-A's pure delayed copy (a calibration row — the unit tests' shape), then delays
across the range the suppressor searches and levels across a quiet, SPIKE-A's half-amplitude and
a loud echo, plus the quiet-under-echo limit the Echo section names:

  case                     delay  echo level     own speech
  echo-250ms-pure           250 ms  0.5 gain     -20 dBFS (SPIKE-A's laptop-speakers case)
  echo-80ms-26db             80 ms  -26 dBFS     -20 dBFS
  echo-250ms-26db           250 ms  -26 dBFS     -20 dBFS
  echo-450ms-26db           450 ms  -26 dBFS     -20 dBFS
  echo-250ms-32db           250 ms  -32 dBFS     -20 dBFS
  echo-250ms-22db           250 ms  -22 dBFS     -20 dBFS
  soft-own-250ms-26db       250 ms  -26 dBFS     -32 dBFS (the soft speaker's level)

Output, raw s16le mono 16 kHz, the format the capture helpers emit:

  <out>/case-<n>-<name>/call.raw   the call channel, as is
  <out>/case-<n>-<name>/mic.raw    the person's own speech + the delayed, attenuated call
  <out>/case-<n>-<name>/own.raw    the person's own speech alone (ground truth)
  <out>/case-<n>-<name>/echo.raw   the delayed, attenuated call alone (ground truth)
  <out>/echo-manifest.json         the ground truth: case params, own-utterance spans, call spans

Piper's synthesis samples noise inside the model, so two runs give slightly different audio;
the recorded results are kept with the scorecard output, not the audio.

Usage: make-echo-fixture.py <fixture-dir> <out-dir> --voices <piper-voice-dir> [--seed N]
"""

from __future__ import annotations

import argparse
import importlib.util
import json
import sys
import wave
from pathlib import Path

import numpy as np
from scipy.signal import butter, sosfilt

RATE = 16_000
SPEECH_DBFS = -20.0
SOFT_DBFS = -32.0
# The reflection tail: 20 ms, decaying to -60 dB, a quarter of the direct path's energy.
TAIL_MS = 20
TAIL_ENERGY = 0.25
# A small driver's roll-off: 2nd-order high-pass at 250 Hz.
SPEAKER_HZ = 250.0

spec = importlib.util.spec_from_file_location(
    "make_fixture", Path(__file__).resolve().parent / "make-fixture.py"
)
make_fixture = importlib.util.module_from_spec(spec)
spec.loader.exec_module(make_fixture)

def overlap_line(fragment: str) -> str:
    """The one turn of make-fixture's OVERLAP_TURNS holding `fragment`, so a reworded source
    fails loudly."""
    turns = [part for entry in make_fixture.OVERLAP_TURNS for _, parts in entry[:2]
             for part in parts if isinstance(part, str)]
    hits = [turn for turn in turns if fragment in turn]
    if len(hits) != 1:
        sys.exit(f"expected one OVERLAP_TURNS line containing {fragment!r}, found {hits}")
    return hits[0]


# The person's own speech, from the lines make-fixture's overlap turns already speak (and the
# spike scripts' "leave" line): two alone in the call's gaps, three over the call's speech — the
# "leave" one among them, the bar's named case — and one straddling the gap before the call's
# last turn.
OWN_TURNS = [
    (overlap_line("Great, thank you."), "gap"),
    (overlap_line("Good idea."), "gap"),
    (overlap_line("I will take the docs issue"), "over"),
    (make_fixture.line("Betty leave, we are done", make_fixture.TEST_AUDIO_LINES), "over"),
    (overlap_line("No, it expired yesterday."), "over"),
    (overlap_line("And send them to everyone."), "straddle"),
]

# (name, delay ms, echo level, path) — the pure case is SPIKE-A's: a copy delayed by 250 ms at
# 0.5 gain, no speaker path, the shape echo.rs's own unit tests use.
CASES = [
    ("echo-250ms-pure", 250, None, "pure"),
    ("echo-80ms-26db", 80, -26.0, "speaker"),
    ("echo-250ms-26db", 250, -26.0, "speaker"),
    ("echo-450ms-26db", 450, -26.0, "speaker"),
    ("echo-250ms-32db", 250, -32.0, "speaker"),
    ("echo-250ms-22db", 250, -22.0, "speaker"),
    ("soft-own-250ms-26db", 250, -26.0, "speaker"),
]


def speaker_path(call: np.ndarray, rng: np.random.Generator) -> np.ndarray:
    """The laptop speaker and microphone chain: a small driver's roll-off plus early
    reflections, the direct path dominant (unlike `room()`, the far-conversation model)."""
    sos = butter(2, SPEAKER_HZ, btype="highpass", fs=RATE, output="sos")
    rolled = sosfilt(sos, call).astype(np.float32)
    n = int(TAIL_MS * RATE / 1000)
    tail = rng.standard_normal(n) * np.exp(-6.9 * np.arange(n) / n)
    tail = tail / np.sqrt(np.sum(tail**2)) * np.sqrt(TAIL_ENERGY)
    return np.convolve(rolled, np.concatenate([[1.0], tail])).astype(np.float32)


def read_wav(path: Path) -> np.ndarray:
    with wave.open(str(path), "rb") as handle:
        assert handle.getnchannels() == 1 and handle.getsampwidth() == 2, f"{path}: not mono s16"
        assert handle.getframerate() == RATE, f"{path}: not {RATE} Hz"
        return np.frombuffer(handle.readframes(handle.getnframes()), "<i2").astype(np.float32) / 32768.0


def write_raw(path: Path, audio: np.ndarray) -> None:
    pcm = (np.clip(audio, -1.0, 32767 / 32768) * 32768).astype("<i2")
    path.write_bytes(pcm.tobytes())


def rms(audio: np.ndarray) -> float:
    return float(np.sqrt(np.mean(audio**2)) + 1e-12)


def own_starts(call_turns: list[dict]) -> list[int]:
    """Where each own utterance starts (sample offsets), against the call's turns.

    In the gaps after the call's first and third turn; over the call's speech, from 1.0 s into
    its fourth turn, 1.2 s into its sixth (the "leave" one) and 0.4 s into its seventh; and
    0.7 s before its last turn starts, so that utterance straddles the gap and the turn.
    """
    turn = call_turns
    gap_after = lambda i: int(turn[i]["end"] * RATE) + int(0.15 * RATE)  # noqa: E731
    return [
        gap_after(0),
        gap_after(2),
        int(turn[3]["start"] * RATE) + int(1.0 * RATE),
        int(turn[5]["start"] * RATE) + int(1.2 * RATE),
        int(turn[6]["start"] * RATE) + int(0.4 * RATE),
        int(turn[7]["start"] * RATE) - int(0.7 * RATE),
    ]


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("fixture", help="the #148 fixture directory make-fixture.py wrote")
    parser.add_argument("out")
    parser.add_argument("--voices", required=True, help="directory holding the Piper voices")
    parser.add_argument("--seed", type=int, default=201)
    args = parser.parse_args()

    fixture = Path(args.fixture)
    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)

    # The call channel, as is: the quiet case WAV and its transcript spans.
    rows = [json.loads(line) for line in open(fixture / "recording" / "transcript.jsonl")]
    quiet = [row for row in rows if row["case"] == "quiet"]
    assert len(quiet) == 8, f"expected the quiet case's eight turns, found {len(quiet)}"
    call = read_wav(fixture / "recording" / quiet[0]["case_file"])
    call_turns = [(row["start"], row["end"]) for row in quiet]
    n = call.size  # the mic runs on the call's timeline; the echo's tail past it is cut

    # The person's own speech: speaker B, the same rendering for every case (the soft case only
    # lowers its level), placed against the call's turns.
    speaker = make_fixture.Speaker(Path(args.voices), make_fixture.VOICES["B"])
    own_audio = [make_fixture.at_level(speaker.say(text), SPEECH_DBFS) for text, _ in OWN_TURNS]
    starts = own_starts(quiet)

    # One speaker path, shared by every speaker case, cut per case at its delay: path[k] is the
    # call's sample k through the speaker and microphone chain, so the echo at delay d is
    # path[k - d].
    rng = np.random.default_rng(args.seed)
    path = speaker_path(call, rng)
    voiced = np.concatenate([path[int(s * RATE) : int(e * RATE)] for s, e in call_turns])

    manifest = {
        "synthetic": True,
        "seed": args.seed,
        "fixture": "the #148 synthetic fixture (make-fixture.py); its quiet case is the call channel",
        "call": {
            "case": "quiet",
            "file": quiet[0]["case_file"],
            "turns": [{"start": s, "end": e} for s, e in call_turns],
            "speech_dbfs": SPEECH_DBFS,
        },
        "speaker_path": {
            "model": f"2nd-order {SPEAKER_HZ:.0f} Hz high-pass plus a {TAIL_MS} ms "
                     f"early-reflection tail at {TAIL_ENERGY:.2f} of the direct path's energy",
            "note": "not room(): that is the far-conversation model and decorrelates a copy "
                    "to ~0.2, below the suppression's match threshold",
        },
        "cases": [],
    }

    for index, (name, delay_ms, echo_dbfs, path_kind) in enumerate(CASES, start=1):
        case_dir = out / f"case-{index}-{name}"
        case_dir.mkdir(parents=True, exist_ok=True)
        delay = int(delay_ms * RATE / 1000)

        if path_kind == "pure":
            echo = np.zeros(n, dtype=np.float32)
            echo[delay:] = call[: n - delay] * 0.5
        else:
            echo = np.zeros(n, dtype=np.float32)
            echo[delay:] = path[: n - delay] * (10 ** (echo_dbfs / 20) / rms(voiced))

        own_level = SOFT_DBFS if name.startswith("soft-own") else SPEECH_DBFS
        own = np.zeros(n, dtype=np.float32)
        utterances = []
        for (text, kind), audio, start in zip(OWN_TURNS, own_audio, starts):
            end = min(start + audio.size, n)
            own[start:end] += audio[: end - start]
            spans = [(max(start, int(s * RATE)), min(end, int(e * RATE))) for s, e in call_turns]
            overlap = sum(b - a for a, b in spans if b > a)
            utterances.append({
                "text": text,
                "kind": kind,
                "start": round(start / RATE, 3),
                "end": round(end / RATE, 3),
                "over_call": overlap > int(0.05 * RATE),
                "leave": "leave" in text.lower(),
            })
        own = own * 10 ** ((own_level - SPEECH_DBFS) / 20)

        write_raw(case_dir / "call.raw", call)
        write_raw(case_dir / "own.raw", own)
        write_raw(case_dir / "echo.raw", echo)
        write_raw(case_dir / "mic.raw", own + echo)
        manifest["cases"].append({
            "case": name,
            "delay_ms": delay_ms,
            "echo": "0.5 gain (SPIKE-A's case)" if echo_dbfs is None else f"{echo_dbfs:.0f} dBFS",
            "echo_dbfs": echo_dbfs,
            "own_dbfs": own_level,
            "utterances": utterances,
        })

    (out / "echo-manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")
    print(f"wrote {len(CASES)} echo cases to {out} (SYNTHETIC)")
    for case in manifest["cases"]:
        alone = [u["text"] for u in case["utterances"] if u["kind"] == "gap" and not u["over_call"]]
        if len(alone) < 2:
            print(f"warning: {case['case']}: only {len(alone)} of the two gap utterances are "
                  "alone; the call's turns moved", file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main())
