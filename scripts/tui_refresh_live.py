#!/usr/bin/env python3
"""Opt-in live check (network, Modrinth): content installed from Browse
Modrinth appears on the Mods screen without restarting `tui-mc tui`.

Each scenario uses a new isolated root with a Fabric 1.20.1 instance record
(no game files are needed to install mods), selects the first three
compatible results for "sodium" in Browse (3), installs them as one batch and checks the
Mods screen (2):
  A. Mods opened before the install, then Browse, install, back to Mods
     (the reported bug: the earlier Mods list was shown again);
  B. Mods visible while the batch completes (no key pressed afterwards);
  C. Home and another instance during the install, then the original
     instance again;
  D. Mods opened first, Home during the install, the same instance again
     (Overview's counter, then Mods);
  E. a single install from Browse (`i`): the Installed mark appears in
     Browse with no key pressed, and Mods lists it.
Usage: tui_refresh_live.py <prism binary>"""
import json, os, re, sys, tempfile, time
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from tui_pty import Tui, make_instance, screen_text

COLS, ROWS = 140, 40


def fabric_root():
    root = tempfile.mkdtemp(prefix="prism-refresh-live-")
    make_instance(root, "fab", "Fabric Test", "1.20.1")
    make_instance(root, "other", "Other Vanilla", "1.20.1")
    with open(os.path.join(root, "data", "instances", "fab", ".prism-installation.json"), "w") as f:
        json.dump({"schema": 1, "loader": {"kind": "fabric", "version": "0.16.10", "stable": True,
                   "minecraft": "1.20.1", "minimum_java": 17, "overlay": {"id": "x", "type": "release"}}}, f)
    return root


def screen(t):
    return screen_text(t, COLS, ROWS)


def settle(t, s=0.6):
    t.read_until(b"\x00never", s)


def jar_rows(txt):
    return len(re.findall(r"\.jar\b", txt))


def wait_screen(t, pred, timeout):
    deadline = time.time() + timeout
    while time.time() < deadline:
        settle(t, 0.3)
        if pred(screen(t)):
            return True
    return False


def install_three(t):
    """In Browse: select the first three results and install them."""
    t.send(b"3")
    settle(t, 0.5)
    t.send(b"/sodium\r")
    if not wait_screen(t, lambda s: "Results" in s and "No results." not in s and "Searching" not in s, 30):
        return False
    settle(t, 1)
    for n in range(3):
        t.send(b" ")
        settle(t, 0.2)
        if n < 2:
            t.send(b"\x1b[B")
            settle(t, 0.2)
    t.send(b"i")
    # The review (planning needs a few requests), then install.
    if not wait_screen(t, lambda s: "y installs" in s, 60):
        return False
    settle(t, 0.5)
    t.send(b"y")
    settle(t, 1)
    if "not approved" in screen(t):
        t.send(b"A")
    return True


def done(t):
    return b"Batch installed" in t.out


def scenario(binary, name, before, after):
    root = fabric_root()
    t = Tui(binary, root, COLS, ROWS)
    ok = t.read_until(b"Create instance", 10) is not None
    t.send(b"\r")  # Fabric Test (first by name)
    settle(t, 1)
    before(t)
    started = install_three(t)
    detail = after(t) if started else "review not reached"
    txt = screen(t)
    t.send(b"\x1b\x1bq")
    t.wait(5)
    n = jar_rows(txt)
    passed = ok and started and done(t) and n >= 3
    print(("PASS" if passed else "FAIL"), name, f"(.jar rows on Mods: {n}; batch done: {done(t)}; {detail})")
    if not passed:
        print(txt)
    return passed


def a_before(t):
    t.send(b"2")  # Mods first: the list is read (empty)
    wait_screen(t, lambda s: "Nothing here yet" in s, 10)


def a_after(t):
    deadline = time.time() + 180
    while not done(t) and time.time() < deadline:
        settle(t, 0.5)
    t.send(b"2")
    wait_screen(t, lambda s: jar_rows(s) >= 3, 5)
    return "Mods opened after completion"


def b_after(t):
    t.send(b"2")  # Mods visible while the batch runs
    settle(t, 0.5)
    deadline = time.time() + 180
    while not done(t) and time.time() < deadline:
        settle(t, 0.5)
    wait_screen(t, lambda s: jar_rows(s) >= 3, 5)
    return "no key pressed after completion"


def c_after(t):
    t.send(b"\x1b")  # Home, the batch continues
    settle(t, 0.5)
    t.send(b"\x1b[B\r")  # open Other Vanilla
    settle(t, 1)
    deadline = time.time() + 180
    while not done(t) and time.time() < deadline:
        settle(t, 0.5)
    t.send(b"\x1b")
    settle(t, 0.5)
    t.send(b"\x1b[A\r")  # back to Fabric Test
    settle(t, 1)
    t.send(b"2")
    wait_screen(t, lambda s: jar_rows(s) >= 3, 5)
    return "Home and Other Vanilla during the install"


def d_after(t):
    t.send(b"\x1b")  # Home during the install (the same instance reopens)
    deadline = time.time() + 180
    while not done(t) and time.time() < deadline:
        settle(t, 0.5)
    t.send(b"\r")  # Fabric Test again: Overview
    counted = wait_screen(t, lambda s: "4 mods" in s, 5)
    t.send(b"2")
    wait_screen(t, lambda s: jar_rows(s) >= 3, 5)
    return f"Overview counts 4 mods: {counted}"


def single_install(binary):
    """E. A single project (Browse `i`, no selection): the Installed mark
    appears in Browse without a key, and Mods lists it."""
    root = fabric_root()
    t = Tui(binary, root, COLS, ROWS)
    t.read_until(b"Create instance", 10)
    t.send(b"\r")
    settle(t, 1)
    t.send(b"3")
    settle(t, 0.5)
    t.send(b"/sodium\r")
    found = wait_screen(t, lambda s: "Results" in s and "No results." not in s, 30)
    settle(t, 1)
    t.send(b"i")  # install the highlighted result (and its dependencies)
    asked = wait_screen(t, lambda s: "Apply this plan?" in s or "Approve pre-releases" in s, 60)
    t.send(b"y")
    marked = wait_screen(t, lambda s: " installed" in s, 120)
    t.send(b"2")
    listed = wait_screen(t, lambda s: jar_rows(s) >= 1, 5)
    txt = screen(t)
    t.send(b"\x1b\x1bq")
    t.wait(5)
    passed = found and asked and marked and listed
    print(("PASS" if passed else "FAIL"), "E: single install, Browse Installed mark without a key, then Mods",
          f"(results: {found}; confirmation: {asked}; marked installed: {marked}; listed on Mods: {listed})")
    if not passed:
        print(txt)
    return passed


def main():
    binary = os.path.abspath(sys.argv[1])
    results = [
        scenario(binary, "A: Mods, Browse, install, Mods", a_before, a_after),
        scenario(binary, "B: Mods visible when the batch completes", lambda t: None, b_after),
        scenario(binary, "C: Home and another instance during the install", lambda t: None, c_after),
        scenario(binary, "D: Mods, Browse, install, Home, same instance again", a_before, d_after),
        single_install(binary),
    ]
    print("PASSED" if all(results) else f"FAILED: {results.count(False)} scenario(s)")
    sys.exit(0 if all(results) else 1)


if __name__ == "__main__":
    main()
