#!/usr/bin/env python3
"""Builds the synthetic multi-speaker fixture for the #148 scorecards.

SYNTHETIC. Text-to-speech voices on generated rooms, never a consented recording, and never to be
presented as one. Decided on hivecommons/quorum-companion#148 (the owner's direction of
2026-12-21): the smart-turn and local-transcription scorecards run on this fixture now, and every
number it produces is labelled synthetic and provisional under #238. The real-call rerun stays on
#194's checklist.

It reuses the existing tooling's lines: the hotword-rich `LINES` of scripts/spike-b/make-test-audio.sh
and the `phrases` of scripts/spike-a/make-fixture.sh are read from those scripts, so the three stay
in step, and the extra lines the cases need (mid-sentence pauses, trailing fillers, lines that do
not address Betty) are added here. Those scripts speak with macOS `say`; this one speaks with
Piper (`piper-tts`, its v0.0.2 GitHub-release voices), so it also runs on Linux.

Output, in the layout quorum's tools/smart-turn/fixture/ defines and prepare.sh produces:

  <out>/recording/case-<n>-<name>.wav   one 16 kHz mono 16-bit WAV per case (the "recording")
  <out>/recording/manifest.json         cases, speakers, addressed lines (manifest.schema.json)
  <out>/recording/transcript.jsonl      one object per utterance (transcript.schema.json), plus
                                        `case` and `pauses` (seconds into the case WAV, the
                                        known gaps inside the turn)
  <out>/phrase-NN.raw                   mono 16 kHz s16le, cut at each utterance's start/end
                                        exactly as prepare.sh cuts them
  <out>/transcript.jsonl                a copy, next to the phrases (what score.sh reads)

The cases follow quorum's fixture README: quiet, soft speaker, noisy room, laptop speakers (a
Betty answer clip played into the microphone), overlapping speakers, and addressed requests. Turn
boundaries are exact because every utterance is placed on its case track at a known offset.

Piper's synthesis samples noise inside the model, so two runs give slightly different audio; the
results this run produced are kept with the scorecard output, not the audio.

Usage: make-fixture.py <out-dir> --voices <piper-voice-dir> [--seed N]
"""

from __future__ import annotations

import argparse
import json
import os
import re
import sys
import wave
from math import gcd
from pathlib import Path

import numpy as np
from scipy.signal import butter, resample_poly, sosfilt

RATE = 16_000
ROOT = Path(__file__).resolve().parents[2]

# Piper v0.0.2 release voices (github.com/rhasspy/piper/releases/tag/v0.0.2), one per role.
VOICES = {
    "A": "voice-en-us-lessac-medium/en-us-lessac-medium.onnx",
    "B": "voice-en-us-ryan-medium/en-us-ryan-medium.onnx",
    "S": "voice-en-us-amy-low/en-us-amy-low.onnx",  # the soft speaker
    "BETTY": "voice-en-gb-southern_english_female-low/en-gb-southern_english_female-low.onnx",
}

# Speech level on the case track (dBFS RMS of the voiced part), and the soft speaker's.
SPEECH_DBFS = -20.0
SOFT_DBFS = -32.0
GAP_S = 1.5  # silence between turns on a case track
LEAD_S = 0.8


def bash_array(script: Path, name: str) -> list[str]:
    """The double-quoted items of a bash array `name=( ... )` in `script`."""
    text = script.read_text(encoding="utf-8")
    match = re.search(rf"^{name}=\((.*?)^\)", text, re.S | re.M)
    if not match:
        sys.exit(f"{script}: no {name}=( ... ) array")
    return re.findall(r'"([^"]*)"', match.group(1))


TEST_AUDIO_LINES = bash_array(ROOT / "scripts/spike-b/make-test-audio.sh", "LINES")
SPIKE_A_PHRASES = bash_array(ROOT / "scripts/spike-a/make-fixture.sh", "phrases")


def line(fragment: str, pool: list[str]) -> str:
    """The one line of `pool` containing `fragment`, so a reworded source fails loudly."""
    hits = [item for item in pool if fragment in item]
    if len(hits) != 1:
        sys.exit(f"expected one line containing {fragment!r}, found {hits}")
    return hits[0]


# A turn is a list of parts; a float between parts is a pause inside the turn, in seconds. The
# pauses are under the 500 ms silence rule, so without smart-turn the segmenter keeps the turn
# whole: an early end there is the failure smart-turn adds, not one the baseline already has.
CORE_TURNS = [
    [line("what is on the schedule", TEST_AUDIO_LINES)],
    [line("status of the hive queue", SPIKE_A_PHRASES)],
    ["I was going to say,", 0.35, "actually, hold on,", 0.45, "the answer is Thursday."],
    ["The deployment to the west cluster", 0.4, "is blocked on the certificate."],
    ["I opened a pull request on the quorum repository, um, yeah."],
    ["Please summarize the action items from last week, you know."],
    [line("homebrew-hive", TEST_AUDIO_LINES)],
    [line("start the meeting", SPIKE_A_PHRASES)],
]

ADDRESSED_TURNS = [
    ("A", [line("draft an issue", TEST_AUDIO_LINES)]),
    ("B", [line("summarize the RFC", TEST_AUDIO_LINES)]),
    ("A", [line("Betty leave, we are done", TEST_AUDIO_LINES)]),
    ("B", ["Can you check the hive queue for me please?"]),
    ("A", ["Betty, what did we decide", 0.4, "about the release?"]),
    ("B", ["The vllm-d deployment on the cluster is slow."]),
    ("A", ["Betty, remind me what the action items are."]),
    ("B", ["Hey Betty, who owns the certificate fix?"]),
    ("A", ["I think we should wait for the next release."]),
    ("B", [line("Betty leave the meeting", SPIKE_A_PHRASES)]),
    ("A", ["Betty, open an issue for the flaky test."]),
    ("B", ["Let me share my screen for a second."]),
    ("A", ["Betty, can you check", 0.3, "the hive queue for me please?"]),
    ("B", ["That sounds good to me."]),
    ("A", ["Thanks Betty. Betty leave."]),
]

BETTY_ANSWERS = [
    "The next item on the schedule is the release review at three.",
    "I filed the issue and linked it to the pull request.",
    "The hive queue has four items waiting for review.",
]
LAPTOP_TURNS = [
    ["Okay, thanks. Let's move on to the deployment."],
    ["Betty, add that to the notes please."],
    ["Wait,", 0.35, "which pull request was that?"],
]

# (first speaker's turn, second speaker's turn, seconds the second starts before the first ends)
OVERLAP_TURNS = [
    (("A", ["I think the certificate expires on Friday, so we have time."]),
     ("B", ["No, it expired yesterday."]), 0.9),
    (("B", ["The queue was empty this morning when I looked."]),
     ("A", ["Betty, what is in the hive queue now?"]), 0.7),
    (("A", ["Can we ship the release", 0.35, "before the holidays?"]),
     ("B", ["Only if the tests pass."]), 0.5),
    (("B", ["I will take the docs issue and the flaky test."]),
     ("A", ["Great, thank you."]), 1.0),
    (("A", ["Let's ask Betty to summarize the meeting at the end."]),
     ("B", ["Good idea."]), 0.6),
    (("B", ["Betty, please draft the action items."]),
     ("A", ["And send them to everyone."]), 0.8),
]


class Speaker:
    def __init__(self, voice_dir: Path, rel: str) -> None:
        from piper_tts import PiperVoice

        self.voice = PiperVoice.load(str(voice_dir / rel))
        self.rate = self.voice.config.sample_rate

    def say(self, text: str) -> np.ndarray:
        """`text` as float32 at 16 kHz, leading and trailing silence trimmed at -50 dBFS (the
        trim scripts/spike-a/make-fixture.sh applies)."""
        audio = np.concatenate(
            [chunk.audio_int16_array for chunk in self.voice.synthesize(text)]
        ).astype(np.float32) / 32768.0
        if self.rate != RATE:
            g = gcd(RATE, self.rate)
            audio = resample_poly(audio, RATE // g, self.rate // g).astype(np.float32)
        loud = np.flatnonzero(np.abs(audio) > 10 ** (-50 / 20))
        return audio[loud[0] : loud[-1] + 1] if loud.size else audio


def rms_dbfs(audio: np.ndarray) -> float:
    voiced = audio[np.abs(audio) > 10 ** (-40 / 20)]
    return 20 * np.log10(np.sqrt(np.mean(voiced**2)) + 1e-12) if voiced.size else -120.0


def at_level(audio: np.ndarray, dbfs: float) -> np.ndarray:
    return audio * 10 ** ((dbfs - rms_dbfs(audio)) / 20)


def render(speaker: Speaker, parts: list, dbfs: float) -> tuple[np.ndarray, str, list]:
    """A turn's audio, its text and its inner pauses as (start, end) seconds from the turn start."""
    pieces, words, pauses, t = [], [], [], 0
    for part in parts:
        if isinstance(part, float):
            n = int(part * RATE)
            pauses.append((t / RATE, (t + n) / RATE))
            pieces.append(np.zeros(n, dtype=np.float32))
        else:
            audio = speaker.say(part)
            pieces.append(audio)
            words.append(part)
            n = audio.size
        t += n
    return at_level(np.concatenate(pieces), dbfs), " ".join(words), pauses


def pink_noise(n: int, rng: np.random.Generator) -> np.ndarray:
    spectrum = np.fft.rfft(rng.standard_normal(n))
    spectrum /= np.sqrt(np.maximum(np.arange(spectrum.size), 1))
    noise = np.fft.irfft(spectrum, n)
    return (noise / np.sqrt(np.mean(noise**2))).astype(np.float32)


def room(audio: np.ndarray, rng: np.random.Generator, rt60: float = 0.35) -> np.ndarray:
    """A laptop speaker heard by the laptop's own microphone: band-limited to 300-6000 Hz and
    convolved with an exponentially decaying noise tail."""
    sos = butter(4, [300, 6000], btype="bandpass", fs=RATE, output="sos")
    n = int(rt60 * RATE)
    impulse = rng.standard_normal(n) * np.exp(-6.9 * np.arange(n) / n)
    impulse[0] = 1.0
    wet = np.convolve(sosfilt(sos, audio), impulse / np.sqrt(np.sum(impulse**2)))
    return wet.astype(np.float32)


def fit(audio: np.ndarray, n: int) -> np.ndarray:
    return np.pad(audio, (0, max(0, n - audio.size)))[:n]


class Track:
    """One case track and the utterances placed on it."""

    def __init__(self) -> None:
        self.audio = np.zeros(int(LEAD_S * RATE), dtype=np.float32)
        self.utterances: list[dict] = []

    def place(self, audio: np.ndarray, at: int) -> None:
        end = at + audio.size
        if end > self.audio.size:
            self.audio = np.pad(self.audio, (0, end - self.audio.size))
        self.audio[at:end] += audio

    def turn(self, who: str, audio, text: str, pauses: list, at: int | None = None) -> int:
        at = self.audio.size if at is None else at
        self.place(audio, at)
        self.utterances.append(
            {
                "speaker": who,
                "text": text,
                "start": round(at / RATE, 3),
                "end": round((at + audio.size) / RATE, 3),
                "pauses": [[round(at / RATE + a, 3), round(at / RATE + b, 3)] for a, b in pauses],
                "addressed": bool(re.search(r"\bbetty\b", text, re.I)),
            }
        )
        return at + audio.size

    def gap(self, seconds: float = GAP_S) -> None:
        self.audio = np.pad(self.audio, (0, int(seconds * RATE)))


def build(voice_dir: Path, seed: int) -> list[tuple[str, dict, Track]]:
    rng = np.random.default_rng(seed)
    speakers = {role: Speaker(voice_dir, rel) for role, rel in VOICES.items()}
    cases = []

    def solo(name: str, who: str, dbfs: float, meta: dict) -> Track:
        track = Track()
        for parts in CORE_TURNS:
            audio, text, pauses = render(speakers[who], parts, dbfs)
            track.turn(who, audio, text, pauses)
            track.gap()
        cases.append((name, meta, track))
        return track

    solo("quiet", "A", SPEECH_DBFS, {"device": "synthetic, clean", "noise": "none", "speakers": ["A"]})
    soft = solo("soft", "S", SOFT_DBFS,
                {"device": "synthetic, clean", "noise": "pink -60 dBFS", "speakers": ["S"]})
    soft.audio += at_level(pink_noise(soft.audio.size, rng), -60)
    noisy = solo("noisy", "A", SPEECH_DBFS,
                 {"device": "synthetic, clean", "noise": "pink -36 dBFS plus far babble",
                  "speakers": ["A"]})
    # The room: a steady pink bed plus a far conversation (speaker B, reverberant, -38 dBFS),
    # about 16 dB under the speech, the level of a fan or a second conversation in the room.
    babble = np.concatenate([render(speakers["B"], [t], -38)[0] for t in TEST_AUDIO_LINES])
    babble = room(np.tile(babble, noisy.audio.size // babble.size + 1)[: noisy.audio.size], rng)
    noisy.audio += at_level(pink_noise(noisy.audio.size, rng), -36) + at_level(fit(babble, noisy.audio.size), -38)

    laptop = Track()
    for answer, parts in zip(BETTY_ANSWERS, LAPTOP_TURNS):
        clip = room(at_level(speakers["BETTY"].say(answer), -24), rng)
        start = laptop.audio.size
        laptop.place(clip, start)
        audio, text, pauses = render(speakers["A"], parts, SPEECH_DBFS)
        # A starts over the last 0.6 s of the clip's direct sound: the echo row.
        at = start + clip.size - int(0.6 * RATE) - int(0.35 * RATE)
        laptop.turn("A", audio, text, pauses, at=at)
        laptop.gap()
    cases.append(("laptop-speakers",
                  {"device": "synthetic laptop speaker into the microphone", "noise": "none",
                   "speakers": ["A"], "echo": "Betty answer clips"}, laptop))

    overlap = Track()
    for (w1, p1), (w2, p2), lead in OVERLAP_TURNS:
        a1, t1, s1 = render(speakers[w1], p1, SPEECH_DBFS)
        a2, t2, s2 = render(speakers[w2], p2, SPEECH_DBFS - 2)
        end1 = overlap.turn(w1, a1, t1, s1)
        overlap.turn(w2, a2, t2, s2, at=end1 - int(lead * RATE))
        overlap.gap()
    cases.append(("overlap", {"device": "synthetic, clean", "noise": "none",
                              "speakers": ["A", "B"]}, overlap))

    addressed = Track()
    for who, parts in ADDRESSED_TURNS:
        audio, text, pauses = render(speakers[who], parts, SPEECH_DBFS)
        addressed.turn(who, audio, text, pauses)
        addressed.gap()
    cases.append(("addressed", {"device": "synthetic, clean", "noise": "none",
                                "speakers": ["A", "B"]}, addressed))
    return cases


def write_wav(path: Path, audio: np.ndarray) -> None:
    pcm = (np.clip(audio, -1.0, 32767 / 32768) * 32768).astype("<i2")
    with wave.open(str(path), "wb") as out:
        out.setnchannels(1)
        out.setsampwidth(2)
        out.setframerate(RATE)
        out.writeframes(pcm.tobytes())


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("out")
    parser.add_argument("--voices", required=True, help="directory holding the Piper voices")
    parser.add_argument("--seed", type=int, default=148)
    args = parser.parse_args()

    out = Path(args.out)
    recording = out / "recording"
    recording.mkdir(parents=True, exist_ok=True)
    for stale in out.glob("phrase-*.raw"):
        stale.unlink()

    manifest = {"synthetic": True, "cases": []}
    rows, n = [], 0
    for index, (name, meta, track) in enumerate(build(Path(args.voices), args.seed), start=1):
        case_file = f"case-{index}-{name}.wav"
        track.audio = np.pad(track.audio, (0, int(LEAD_S * RATE)))
        write_wav(recording / case_file, track.audio)
        pcm = (np.clip(track.audio, -1.0, 32767 / 32768) * 32768).astype("<i2")
        addressed_lines = []
        for utterance in track.utterances:
            n += 1
            row = {"utterance": f"u{n:03d}", "case_file": case_file, "case": name, **utterance}
            rows.append(row)
            if row["addressed"]:
                addressed_lines.append({"start": row["start"], "end": row["end"]})
            # prepare.sh: ffmpeg -ss start -to end, so the phrase is exactly the utterance.
            cut = pcm[int(round(row["start"] * RATE)) : int(round(row["end"] * RATE))]
            (out / f"phrase-{n:02d}.raw").write_bytes(cut.tobytes())
        manifest["cases"].append(
            {"case": name, "file": case_file, **meta, "addressed": addressed_lines,
             "duration_s": round(track.audio.size / RATE, 3)}
        )

    with open(recording / "transcript.jsonl", "w", encoding="utf-8") as handle:
        for row in rows:
            handle.write(json.dumps(row) + "\n")
    (out / "transcript.jsonl").write_bytes((recording / "transcript.jsonl").read_bytes())
    (recording / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")
    print(f"wrote {n} phrases in {len(manifest['cases'])} cases to {out} (SYNTHETIC)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
