#!/usr/bin/env python3
"""Drives quorum-capture against a live headless PipeWire graph (see linux-capture-smoke.sh).

Subcommands (helper = path to quorum-capture):
  streams                       wait until the zoom and slack tone players are running streams
  list HELPER                   `list` shows both players, neither in a call
  capture HELPER APP PRESENT ABSENT [--no-pw-record]
                                capture APP; PRESENT Hz must be in the call channel, ABSENT Hz not
  capture-errors HELPER         unknown and not-running capture apps exit with their documented
                                code and one stderr line, and write nothing to stdout
  detect HELPER                 `detect` reports call_started then call_ended for a recorder, and
                                one unrecognized_app event for a recorder outside the table
  playback HELPER [--no-pw-play]
                                `outputs` lists the graph's sinks; `play` of a WAV into the ci_mic
                                null sink reaches that sink's monitor and not the default
                                output's, a non-WAV and a missing device each exit with one
                                stderr line, and with pw-play removed the paplay fallback plays
"""
import io
import json
import math
import os
import shutil
import struct
import subprocess
import sys
import tempfile
import threading
import time
import wave

from capture_frames import (
    CHANNEL_CALL,
    channel_samples,
    parse_frames,
    rms,
    tone_amplitude,
    whole_seconds_tail,
)

PRESENT_MIN = 4000.0  # the players use amplitude 12000; a captured tone is far above this
ABSENT_MAX = 400.0  # a tone that is not captured is ~0; leaking another app would be ~12000
NEED_SECONDS = 5  # of call audio to collect
CAPTURE_TIMEOUT = 60  # includes the helper's 6 s pw-record grace and 2 s poll
EXIT_TIMEOUT = 10
# The tone of the WAV `play` is checked with: not 440 or 1000 Hz, which the zoom and slack
# players send into ci_sink nonstop, so a clip that lands on the default output is tellable
# apart from them on ci_sink's monitor.
PLAY_TONE = 2000
PLAY_SECONDS = 2  # of clip; the whole smoke test needs one play per PATH
PLAY_TIMEOUT = 30  # includes the recorders' start and the 2 s clip; a hung player fails here


def fail(message):
    print(f"FAIL: {message}", flush=True)
    sys.exit(1)


def note(message):
    print(message, flush=True)


def pw_dump_nodes():
    out = subprocess.run(["pw-dump"], capture_output=True, text=True, timeout=20, check=True)
    return [o for o in json.loads(out.stdout) if o.get("type") == "PipeWire:Interface:Node"]


def stream_state():
    found = {}
    for node in pw_dump_nodes():
        info = node.get("info", {})
        props = info.get("props", {})
        if props.get("media.class") == "Stream/Output/Audio":
            found[props.get("application.process.binary", "?")] = info.get("state")
    return found


def cmd_streams():
    deadline = time.time() + 40
    state = {}
    while time.time() < deadline:
        state = stream_state()
        if state.get("zoom") == "running" and state.get("slack") == "running":
            note(f"output streams by application.process.binary: {state}")
            return
        time.sleep(1)
    fail(f"tone players never became running output streams: {state}")


def run_json(helper, *args, env=None):
    out = subprocess.run([helper, *args], capture_output=True, text=True, timeout=30, env=env)
    if out.returncode != 0:
        fail(f"{args} exited {out.returncode}: {out.stderr}")
    try:
        return json.loads(out.stdout)
    except ValueError as e:
        fail(f"{args} did not print one JSON document ({e}): {out.stdout!r}")


def cmd_list(helper):
    entries = run_json(helper, "list")
    if not isinstance(entries, list):
        fail(f"list is not a JSON array: {entries!r}")
    by_id = {e.get("bundle_id"): e for e in entries}
    for app in ("zoom", "slack"):
        if app not in by_id:
            fail(f"list does not show {app}: {entries}")
        if set(by_id[app]) != {"bundle_id", "app", "name", "in_call"}:
            fail(f"unexpected keys in {by_id[app]}")
        if by_id[app]["in_call"] is not False:
            fail(f"{app} is only playing, not recording, so in_call must be false: {entries}")
    note(f"list OK: {entries}")


def read_stderr(proc, lines):
    for raw in proc.stderr:
        lines.append(raw.decode(errors="replace").rstrip())


def cmd_capture(helper, app, present, absent, no_pw_record):
    present, absent = float(present), float(absent)
    env = dict(os.environ)
    shim = None
    if no_pw_record:
        # A PATH that has every tool the helper uses except pw-record, so spawning it fails
        # the way it does on a machine without it. `which` proves the tool is really gone.
        shim = tempfile.mkdtemp()
        for tool in ("pw-dump", "pactl", "parec"):
            path = shutil.which(tool)
            if not path:
                fail(f"{tool} is not installed")
            os.symlink(path, os.path.join(shim, tool))
        env["PATH"] = shim
        if shutil.which("pw-record", path=shim):
            fail("pw-record is still reachable")
    proc = subprocess.Popen(
        [helper, "capture", app],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        env=env,
    )
    log = []
    threading.Thread(target=read_stderr, args=(proc, log), daemon=True).start()
    buf = bytearray()

    def pump():
        while True:
            chunk = proc.stdout.read1(65536)
            if not chunk:
                return
            buf.extend(chunk)

    threading.Thread(target=pump, daemon=True).start()
    deadline = time.time() + CAPTURE_TIMEOUT
    call = []
    while time.time() < deadline and proc.poll() is None:
        try:
            frames, _ = parse_frames(bytes(buf))
        except ValueError as e:
            proc.kill()
            fail(f"stdout is not a frame stream: {e}")
        call = channel_samples(frames, CHANNEL_CALL)
        if len(call) >= NEED_SECONDS * 16_000:
            break
        time.sleep(0.5)
    died = proc.poll()
    proc.stdin.close()  # the app going away: the helper must exit by itself
    try:
        code = proc.wait(timeout=EXIT_TIMEOUT)
    except subprocess.TimeoutExpired:
        proc.kill()
        fail("helper did not exit within 10 s of stdin closing")
    stderr = "\n".join(log)
    print(f"--- helper stderr ({app}, no_pw_record={no_pw_record}) ---\n{stderr}\n---", flush=True)
    if died is not None:
        fail(f"helper exited early with {died}")
    if code != 0:
        fail(f"helper exit code {code} after stdin closed, expected 0")
    if len(call) < NEED_SECONDS * 16_000:
        fail(f"only {len(call)} call samples arrived, expected {NEED_SECONDS * 16_000}")
    tail = whole_seconds_tail(call)
    got_present = tone_amplitude(tail, present)
    got_absent = tone_amplitude(tail, absent)
    note(
        f"call channel: {len(call)} samples, rms {rms(tail):.0f}, "
        f"{present:.0f} Hz amplitude {got_present:.0f}, {absent:.0f} Hz amplitude {got_absent:.0f}"
    )
    if got_present < PRESENT_MIN:
        fail(f"the {present:.0f} Hz tone of {app} is not in the call channel")
    if got_absent > ABSENT_MAX:
        fail(f"the {absent:.0f} Hz tone of another app leaked into the {app} capture")
    backends = [ln for ln in log if "recording" in ln and "stream" in ln]
    if not backends:
        fail("helper never logged which recorder it used")
    last = backends[-1]
    note(f"recorder that delivered the audio: {last}")
    if no_pw_record and "(Pulse)" not in last:
        fail(f"pw-record was removed, so the parec fallback must record: {last}")
    if no_pw_record and any("(PipeWire)" in ln and "recording" in ln for ln in log):
        fail("PipeWire recorder was used although pw-record was removed")
    print("::notice::capture OK: backend=" + last.rsplit("(", 1)[-1].rstrip(")"), flush=True)


def cmd_capture_errors(helper):
    entries = run_json(helper, "list")
    not_running = "teams-for-linux"
    if any(entry.get("bundle_id") == not_running for entry in entries):
        fail(f"{not_running} is unexpectedly running in the smoke-test graph: {entries}")

    for app, code, reason in (
        (
            "no-such-meeting-app",
            64,
            "quorum-capture: unknown meeting app no-such-meeting-app",
        ),
        (
            not_running,
            2,
            f"quorum-capture: cannot capture {not_running}: it is not running",
        ),
    ):
        proc = subprocess.Popen(
            [helper, "capture", app],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        try:
            try:
                actual = proc.wait(timeout=EXIT_TIMEOUT)
            except subprocess.TimeoutExpired:
                proc.kill()
                fail(f"capture {app} did not exit within {EXIT_TIMEOUT} s")
            stdout = proc.stdout.read()
            stderr = proc.stderr.read()
        finally:
            proc.stdin.close()
            if proc.poll() is None:
                proc.kill()
                proc.wait()
        lines = stderr.decode(errors="replace").splitlines()
        if actual != code or lines != [reason] or stdout:
            fail(
                f"capture {app} must exit {code} with one {reason!r} stderr line and an empty "
                f"stdout: exit {actual}, stderr {stderr!r}, stdout {stdout!r}"
            )
        note(f"capture {app} error OK: exit {code}, {reason!r}, empty stdout")


def play_wav():
    """A WAV the helper accepts (PCM, 16-bit, mono, 24 kHz — the format speech.rs writes),
    holding PLAY_SECONDS of the play tone."""
    frames = bytearray()
    for n in range(24_000 * PLAY_SECONDS):
        frames += struct.pack("<h", int(12_000 * math.sin(2 * math.pi * PLAY_TONE * n / 24_000)))
    out = io.BytesIO()
    with wave.open(out, "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(24_000)
        w.writeframes(bytes(frames))
    return out.getvalue()


def run_play(helper, device, data, env):
    """`play device` with data on stdin; a helper that hangs (a player aimed at a missing
    node, the case the sink-exists check guards against) fails on the timeout instead."""
    try:
        return subprocess.run(
            [helper, "play", device],
            input=data,
            capture_output=True,
            timeout=PLAY_TIMEOUT,
            env=env,
        )
    except subprocess.TimeoutExpired:
        fail(f"play {device} did not finish within {PLAY_TIMEOUT} s")


def read_samples(path):
    data = open(path, "rb").read()
    if len(data) % 2:
        data = data[:-1]
    return list(struct.unpack(f"<{len(data) // 2}h", data))


def cmd_playback(helper, no_pw_play):
    env = dict(os.environ)
    shim = None
    if no_pw_play:
        # A PATH that has every tool the helper uses except pw-play, so spawning it fails the
        # way it does on a machine where pw-play cannot play (an older one that cannot read
        # stdin, for example). `which` proves the tool is really gone.
        shim = tempfile.mkdtemp()
        for tool in ("pw-dump", "pactl", "parec", "paplay"):
            path = shutil.which(tool)
            if not path:
                fail(f"{tool} is not installed")
            os.symlink(path, os.path.join(shim, tool))
        env["PATH"] = shim
        if shutil.which("pw-play", path=shim):
            fail("pw-play is still reachable")

    entries = run_json(helper, "outputs", env=env)
    if not isinstance(entries, list) or any(
        set(e) != {"id", "name", "virtual"}
        or not isinstance(e["id"], str)
        or not isinstance(e["name"], str)
        or not isinstance(e["virtual"], bool)
        for e in entries
    ):
        fail(f"invalid outputs: {entries!r}")
    ids = {e["id"] for e in entries}
    for sink in ("ci_sink", "ci_mic"):
        if sink not in ids:
            fail(f"outputs does not list the {sink} null sink: {entries}")
    note(f"outputs OK: {entries}")

    wav = play_wav()
    # The error paths the app surfaces raw (speech.rs reports "the capture helper exited with
    # {status}"): each must exit its documented code with exactly one stderr line and nothing
    # on stdout. The WAV is checked before the graph, so a non-WAV exits 65 even for a device
    # that exists; a valid WAV for a device not in the graph exits 2.
    for data, device, code, why in (
        (b"not a WAV", "ci_sink", 65, "a non-WAV"),
        (wav, "no-such-sink", 2, "a device not in the graph"),
    ):
        result = run_play(helper, device, data, env)
        if (
            result.returncode != code
            or result.stdout
            or len(result.stderr.decode(errors="replace").splitlines()) != 1
        ):
            fail(
                f"play of {why} must exit {code} with one stderr line and an empty stdout: "
                f"exit {result.returncode}, stderr {result.stderr!r}, stdout {result.stdout!r}"
            )
    note("play error paths OK: exit 65 for a non-WAV, exit 2 for a device not in the graph")

    # Real playback into ci_mic, the silent null sink — the Betty-sink shape (design.md: a null
    # sink whose monitor stands in for the microphone the meeting app picks). Both monitors are
    # recorded while the helper plays, so the clip is proven to reach the sink it was aimed at
    # and only that sink: ci_sink is the default output and carries the players' tones, so a
    # clip that lands there instead is a leak onto the person's speakers.
    work = tempfile.mkdtemp()
    files = {}
    procs = {}
    for sink in ("ci_mic", "ci_sink"):
        files[sink] = open(os.path.join(work, f"{sink}.raw"), "wb")
        procs[sink] = subprocess.Popen(
            [
                "parec", "--record", "--raw", "--format=s16le", "--rate=16000",
                "--channels=1", f"--device={sink}.monitor",
            ],
            stdout=files[sink],
            stderr=subprocess.DEVNULL,
        )
    try:
        time.sleep(1)  # let both recorders open their streams
        result = run_play(helper, "ci_mic", wav, env)
        time.sleep(1)  # let the monitors deliver the last samples
    finally:
        for proc in procs.values():
            proc.terminate()
        for proc in procs.values():
            proc.wait(timeout=EXIT_TIMEOUT)
        for f in files.values():
            f.close()
    mic = whole_seconds_tail(read_samples(os.path.join(work, "ci_mic.raw")))
    speakers = whole_seconds_tail(read_samples(os.path.join(work, "ci_sink.raw")))
    got_tone = tone_amplitude(mic, PLAY_TONE)
    got_leak = tone_amplitude(speakers, PLAY_TONE)
    got_player = tone_amplitude(speakers, 440)  # zoom plays into ci_sink nonstop
    note(
        f"ci_mic.monitor: {len(mic)} samples, {PLAY_TONE} Hz amplitude {got_tone:.0f}; "
        f"ci_sink.monitor: {len(speakers)} samples, {PLAY_TONE} Hz {got_leak:.0f}, "
        f"440 Hz {got_player:.0f}"
    )
    err = result.stderr.decode(errors="replace")
    print(f"--- helper stderr (play, no_pw_play={no_pw_play}) ---\n{err}\n---", flush=True)
    if result.returncode != 0 or result.stdout:
        fail(
            f"play into ci_mic exited {result.returncode} with stdout {result.stdout!r}: {err!r}"
        )
    if got_tone < PRESENT_MIN:
        fail(f"the {PLAY_TONE} Hz clip did not reach the ci_mic monitor it was aimed at")
    if got_player < PRESENT_MIN:
        fail("ci_sink.monitor carries no player tone, so the leak check below proves nothing")
    if got_leak > ABSENT_MAX:
        fail(
            f"the clip played on ci_sink, the default output, instead of only ci_mic "
            f"({PLAY_TONE} Hz amplitude {got_leak:.0f})"
        )
    if no_pw_play and "played with paplay" not in err:
        fail(f"pw-play was removed, so the paplay fallback must play the clip: {err!r}")
    backend = "paplay fallback" if "played with paplay" in err else "pw-play"
    print(f"::notice::play OK: backend={backend}", flush=True)


def read_json_line(proc, deadline):
    while time.time() < deadline:
        line = proc.stdout.readline()
        if line:
            return json.loads(line)
    fail("no detect event before the deadline")


def cmd_detect(helper):
    rec = os.environ["QC_RECORDER"]  # a copy of parec named zoom, started here
    stray = os.environ["QC_UNRECOGNIZED"]  # a copy of parec named after no table entry
    proc = subprocess.Popen(
        [helper, "detect"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE
    )
    record_cmd = [
        "--record", "--raw", "--format=s16le", "--rate=16000", "--channels=1",
        "--device=ci_mic.monitor",
    ]
    recorder = subprocess.Popen(
        [rec, *record_cmd],
        stdout=subprocess.DEVNULL,
    )
    stray_name = os.path.basename(stray)
    try:
        started = read_json_line(proc, time.time() + 30)
        if started != {"event": "call_started", "bundle_id": "zoom", "app": "zoom"}:
            fail(f"unexpected first event {started}")
        note(f"detect: {started}")
        entries = run_json(helper, "list")
        zoom = [e for e in entries if e.get("bundle_id") == "zoom"]
        if not zoom or zoom[0]["in_call"] is not True:
            fail(f"list does not show zoom in a call while it records: {entries}")
        recorder.terminate()
        recorder.wait(timeout=10)
        ended = read_json_line(proc, time.time() + 30)
        if ended != {"event": "call_ended", "bundle_id": "zoom", "app": "zoom"}:
            fail(f"unexpected second event {ended}")
        note(f"detect: {ended}")
        # A recorder outside the meeting-app table is not a call: it is reported once, as an
        # unrecognized microphone user (#257), and never as call_started.
        unrecognized = subprocess.Popen(
            [stray, *record_cmd],
            stdout=subprocess.DEVNULL,
        )
        try:
            reported = read_json_line(proc, time.time() + 30)
            if reported != {"event": "unrecognized_app", "bundle_id": stray_name}:
                fail(f"unexpected event for the unrecognized recorder {stray_name}: {reported}")
            note(f"detect: {reported}")
        finally:
            unrecognized.kill()
    finally:
        recorder.kill()
        proc.stdin.close()
        try:
            proc.wait(timeout=EXIT_TIMEOUT)
        except subprocess.TimeoutExpired:
            proc.kill()
            fail("detect did not exit when stdin closed")


def main(argv):
    if argv[:1] == ["streams"]:
        cmd_streams()
    elif argv[:1] == ["list"] and len(argv) == 2:
        cmd_list(argv[1])
    elif argv[:1] == ["capture"] and len(argv) in (5, 6):
        cmd_capture(*argv[1:5], no_pw_record=argv[5:] == ["--no-pw-record"])
    elif argv[:1] == ["capture-errors"] and len(argv) == 2:
        cmd_capture_errors(argv[1])
    elif argv[:1] == ["detect"] and len(argv) == 2:
        cmd_detect(argv[1])
    elif argv[:1] == ["playback"] and len(argv) in (2, 3):
        cmd_playback(argv[1], no_pw_play=argv[2:] == ["--no-pw-play"])
    else:
        fail(__doc__)


if __name__ == "__main__":
    main(sys.argv[1:])
