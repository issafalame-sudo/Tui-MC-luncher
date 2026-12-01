#!/usr/bin/env python3
"""Validate interactive progress rendering in a real pseudo-terminal.

Requires a launcher root containing an already prepared instance (for example
one created by a live validation run before 0.1.0-dev.13); it only runs local
commands there (verification; preparation is checked to be refused).
Checks: in-place single-line rewriting, width limits before/after a resize,
final state and newline, Ctrl-C handling and that no raw mode or alternate
screen sequences are emitted. Never touches owner instances: pass an isolated
--root explicitly.
"""
import argparse
import fcntl
import os
import pty
import re
import select
import signal
import struct
import sys
import termios
import time
from pathlib import Path

ESCAPE = re.compile(rb"\x1b\[[0-9;?]*[A-Za-z]")
FORBIDDEN = [b"\x1b[?1049h", b"\x1b[?25l", b"\x1b[?1000h"]  # alt screen, hidden cursor, mouse


def set_size(fd, cols, rows=24):
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))


def run(argv, cols, resize_to=None, interrupt_after=None, timeout=300):
    pid, fd = pty.fork()
    if pid == 0:
        os.environ["TERM"] = "xterm-256color"
        os.environ.pop("NO_COLOR", None)
        os.execv(argv[0], argv)
    set_size(fd, cols)
    data = b""
    resized_at = None
    start = time.monotonic()
    interrupted = False
    while True:
        if time.monotonic() - start > timeout:
            os.kill(pid, signal.SIGKILL)
            raise RuntimeError("timeout")
        ready, _, _ = select.select([fd], [], [], 0.05)
        if ready:
            try:
                chunk = os.read(fd, 65536)
            except OSError:
                break
            if not chunk:
                break
            data += chunk
        if resize_to and resized_at is None and data.count(b"\r") >= 3:
            set_size(fd, resize_to)
            os.kill(pid, signal.SIGWINCH)
            resized_at = len(data)
        if interrupt_after and not interrupted and data.count(b"\r") >= interrupt_after:
            os.kill(pid, signal.SIGINT)
            interrupted = True
    _, status = os.waitpid(pid, 0)
    return data, os.waitstatus_to_exitcode(status), resized_at


def segments(data):
    """Rendered progress rows: text between carriage returns / newlines."""
    rows = []
    for part in re.split(rb"[\r\n]", data):
        text = ESCAPE.sub(b"", part).decode(errors="replace")
        if text.strip():
            rows.append(text)
    return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--root", required=True, type=Path)
    parser.add_argument("--instance", required=True)
    args = parser.parse_args()
    binary = str(args.binary.resolve(strict=True))
    base = [binary, "--root", str(args.root.resolve(strict=True))]
    failures = []

    def check(name, ok, detail=""):
        print(("PASS " if ok else "FAIL ") + name + (f": {detail}" if detail and not ok else ""))
        if not ok:
            failures.append(name)

    # 1. Wide terminal, resized narrower mid-run.
    # (0.1.0-dev.13, D9: preparation no longer runs in this build, so the
    # local verification, which renders the same progress rows, is measured.)
    data, code, resized_at = run(base + ["instance", "verify", args.instance], 120, resize_to=50)
    check("verify exits 0", code == 0, str(code))
    check("in-place rewrites use CR + erase line", data.count(b"\r\x1b[2K") >= 3)
    check("no alternate screen / hidden cursor / mouse modes", not any(f in data for f in FORBIDDEN))
    before = segments(data[:resized_at]) if resized_at else []
    after = segments(data[resized_at:]) if resized_at else []
    check("resize was exercised", resized_at is not None)
    check("rows fit 120 columns before resize", all(len(r) < 120 for r in before), max(map(len, before), default=0))
    progress_after = [r for r in after if ": [" in r or "%" in r]
    check("progress rows fit 50 columns after resize", all(len(r) < 50 for r in progress_after),
          max(map(len, progress_after), default=0))
    final = [r for r in segments(data) if "%" in r]
    check("final progress row is complete", bool(final) and "100.0% done" in final[-1], final[-1:] or "none")
    check("no premature 100% before completion", all("100.0%" not in r or "done" in r for r in final))
    # The final row must be terminated by a newline (pty ONLCR makes it
    # "\r\n"), not overwritten by a later "\r\x1b[2K".
    done = data.rfind(b"done")
    end = min((i for i in (data.find(b"\r", done), data.find(b"\n", done)) if i >= 0), default=-1)
    check("final progress row is kept on its own line", done >= 0 and data[end:end + 2] in (b"\r\n", b"\n\r") or data[end:end + 1] == b"\n",
          repr(data[end:end + 6]))

    # 1b. D9: preparation is refused with an explanation, before any progress.
    data, code, _ = run(base + ["instance", "prepare", args.instance, "--offline"], 100)
    check("prepare is refused (game files restricted)", code != 0 and b"ownership verification" in data, str(code))
    check("the refusal shows no progress rows", b"\r\x1b[2K" not in data)

    # 2. Ctrl-C during verification: clean cancellation, no success claim.
    data, code, _ = run(base + ["instance", "verify", args.instance], 100, interrupt_after=2)
    rows = segments(data)
    check("interrupt exits 130", code == 130, str(code))
    check("interrupted progress never shows done", not any("done" in r for r in rows if "%" in r))
    check("interrupted output ends with newline", data.endswith(b"\n") or data.endswith(b"\r\n"))

    # 3. Non-interactive: --json and --quiet emit no progress on a terminal.
    data, code, _ = run(base + ["--json", "instance", "verify", args.instance], 100)
    check("--json emits no progress rows", b"\x1b[2K" not in data and code == 0, str(code))
    data, code, _ = run(base + ["--quiet", "instance", "verify", args.instance], 100)
    check("--quiet emits no progress rows", b"\x1b[2K" not in data and code == 0, str(code))

    print(f"{'FAILED' if failures else 'PASSED'}: {len(failures)} failing checks")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
