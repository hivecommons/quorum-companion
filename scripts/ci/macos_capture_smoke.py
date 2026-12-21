#!/usr/bin/env python3
"""Smoke test of the macOS quorum-capture helper on a hosted macOS runner.

Usage: macos_capture_smoke.py HELPER

A hosted runner cannot give the helper the macOS privacy grants a real capture needs (Screen &
System Audio Recording for ScreenCaptureKit, Microphone for AVAudioEngine), has no meeting app and
usually no audio input, so no call audio flows here: the real capture path stays with
docs/verify-macos.md. Like the Windows script's degraded mode, this checks everything that does
not need those grants, on the binary the app bundle ships:

  usage     a missing argument or an unknown subcommand exits 64 with the usage line on stderr and
            nothing on stdout.
  list      prints one JSON array of objects with the fields the app reads.
  detect    runs its poll loop for a few polls, writes only well-formed JSON event lines on stdout
            (none at all is the expected case: nothing uses the microphone), and exits 0 by itself
            when its stdin closes — the app going away.
  capture   of an app that is not running exits 2 with a "cannot capture" line on stderr (whether
            it got as far as "is not running" or stopped at the missing privacy grant), and its
            stdout holds nothing but whole frames; never a crash, never a hang.

The pure logic the real paths depend on (the app table, the two-poll grace, the frame header, the
WAV parser) is unit-tested separately by scripts/test-macos-core.sh.
"""
import json
import os
import signal
import subprocess
import sys
import threading
import time

from capture_frames import parse_frames

EXIT_TIMEOUT = 15
CAPTURE_TIMEOUT = 60
DETECT_POLLS = 3
POLL_SECONDS = 2
NOT_RUNNING = "dev.hivecommons.quorum-companion.smoke-not-running"
DETECT_EVENTS = {"call_started", "call_ended", "unrecognized_app"}


def fail(message):
    print(f"FAIL: {message}", flush=True)
    sys.exit(1)


def note(message):
    print(message, flush=True)


def describe(code):
    if code < 0:
        return f"killed by signal {signal.Signals(-code).name}"
    return f"exit {code}"


class Helper:
    def __init__(self, helper, *args):
        self.proc = subprocess.Popen(
            [helper, *args],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        self.buf = bytearray()
        self.log = []
        self._out = threading.Thread(target=self._pump_out, daemon=True)
        self._err = threading.Thread(target=self._pump_err, daemon=True)
        self._out.start()
        self._err.start()

    def _pump_out(self):
        while True:
            chunk = self.proc.stdout.read1(65536)
            if not chunk:
                return
            self.buf.extend(chunk)

    def _pump_err(self):
        for raw in self.proc.stderr:
            self.log.append(raw.decode(errors="replace").rstrip())

    def stderr(self):
        return "\n".join(self.log)

    def wait(self, timeout):
        """The exit code, or None if the helper is still running after `timeout` seconds."""
        try:
            code = self.proc.wait(timeout=timeout)
        except subprocess.TimeoutExpired:
            return None
        self._out.join(5)
        self._err.join(5)
        return code

    def close_stdin(self):
        try:
            self.proc.stdin.close()
        except OSError:
            pass

    def kill(self):
        self.proc.kill()
        self.proc.wait()


def run(helper, *args):
    """Runs one helper invocation that should finish on its own, stdin closed from the start."""
    h = Helper(helper, *args)
    h.close_stdin()
    code = h.wait(EXIT_TIMEOUT)
    if code is None:
        h.kill()
        fail(f"`{' '.join(args)}` did not finish within {EXIT_TIMEOUT} s")
    return code, bytes(h.buf), h.stderr()


def check_usage(helper):
    for args in ([], ["capture"], ["play"], ["record"]):
        code, out, err = run(helper, *args)
        shown = " ".join(args) or "(no arguments)"
        if code != 64:
            fail(f"`{shown}` should be a usage error (exit 64), got {describe(code)}; stderr: {err}")
        if out:
            fail(f"`{shown}` wrote to stdout: {out[:200]!r}")
        if "usage: quorum-capture" not in err:
            fail(f"`{shown}` did not print the usage line on stderr: {err!r}")
    note("ok   usage errors: exit 64, usage line on stderr, stdout empty")


def check_list(helper):
    code, out, err = run(helper, "list")
    if code != 0:
        fail(f"`list` exited {describe(code)}; stderr: {err}")
    try:
        entries = json.loads(out)
    except ValueError:
        fail(f"`list` did not print JSON: {out[:200]!r}")
    if not isinstance(entries, list):
        fail(f"`list` printed {type(entries).__name__}, not an array")
    for entry in entries:
        if not isinstance(entry, dict):
            fail(f"`list` entry is not an object: {entry!r}")
        for field, kind in (("bundle_id", str), ("app", str), ("name", str), ("in_call", bool)):
            if not isinstance(entry.get(field), kind):
                fail(f"`list` entry {entry!r} has no {kind.__name__} {field}")
    note(f"ok   list: a JSON array of {len(entries)} meeting app(s) {[e['bundle_id'] for e in entries]}")


def check_detect(helper):
    h = Helper(helper, "detect")
    seconds = DETECT_POLLS * POLL_SECONDS + 1
    early = h.wait(seconds)
    if early is not None:
        fail(f"`detect` exited ({describe(early)}) while its stdin was still open; stderr: {h.stderr()}")
    h.close_stdin()
    started = time.monotonic()
    code = h.wait(EXIT_TIMEOUT)
    if code is None:
        h.kill()
        fail(f"`detect` did not exit within {EXIT_TIMEOUT} s of its stdin closing")
    if code != 0:
        fail(f"`detect` exited {describe(code)} when its stdin closed, not 0; stderr: {h.stderr()}")
    text = bytes(h.buf).decode(errors="replace")
    lines = [line for line in text.split("\n") if line]
    if text and not text.endswith("\n"):
        fail(f"`detect` left a partial line on stdout: {lines[-1]!r}")
    for line in lines:
        try:
            event = json.loads(line)
        except ValueError:
            fail(f"`detect` wrote a line that is not JSON: {line!r}")
        if not isinstance(event, dict) or event.get("event") not in DETECT_EVENTS:
            fail(f"`detect` wrote an unknown event: {line!r}")
        if not isinstance(event.get("bundle_id"), str) or not event["bundle_id"]:
            fail(f"`detect` event without a bundle_id: {line!r}")
        if event["event"] != "unrecognized_app" and not isinstance(event.get("app"), str):
            fail(f"`detect` call event without an app: {line!r}")
    note(
        f"ok   detect: ran {seconds} s ({len(lines)} event line(s): {lines}), "
        f"exited 0 {time.monotonic() - started:.1f} s after its stdin closed"
    )


def check_capture_not_running(helper):
    h = Helper(helper, "capture", NOT_RUNNING)
    code = h.wait(CAPTURE_TIMEOUT)
    if code is None:
        h.close_stdin()
        code = h.wait(EXIT_TIMEOUT)
        if code is None:
            h.kill()
        fail(
            f"`capture {NOT_RUNNING}` neither failed nor exited within {CAPTURE_TIMEOUT} s for an "
            f"app that is not running; stderr: {h.stderr()}"
        )
    err = h.stderr()
    if code != 2:
        fail(f"`capture {NOT_RUNNING}` should exit 2, got {describe(code)}; stderr: {err}")
    if f"cannot capture {NOT_RUNNING}" not in err:
        fail(f"`capture {NOT_RUNNING}` exited 2 without saying why on stderr: {err!r}")
    try:
        frames, leftover = parse_frames(bytes(h.buf))
    except ValueError as error:
        fail(f"`capture` stdout is not a frame stream ({error}): {bytes(h.buf)[:64]!r}")
    reason = "not running" if "is not running" in err else "no Screen & System Audio Recording grant"
    note(
        f"ok   capture of an app that is not running: exit 2 ({reason}), "
        f"stdout {len(frames)} whole frame(s){', partial tail at exit' if leftover else ''}"
    )
    note(f"     stderr: {err}")


def main():
    if len(sys.argv) != 2:
        fail("usage: macos_capture_smoke.py HELPER")
    helper = sys.argv[1]
    if not os.access(helper, os.X_OK):
        fail(f"{helper} is not an executable")
    note("Hosted runner: no privacy grants, no meeting app, so no audio flows through the helper here.")
    note("The real detect/capture path is covered by docs/verify-macos.md.")
    check_usage(helper)
    check_list(helper)
    check_detect(helper)
    check_capture_not_running(helper)
    note("macOS capture smoke test passed")


if __name__ == "__main__":
    main()
