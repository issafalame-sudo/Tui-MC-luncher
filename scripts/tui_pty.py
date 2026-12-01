#!/usr/bin/env python3
"""Real-PTY checks for `tui-mc tui` (Linux): Home as the first screen,
navigation (workspace, Escape, creation, settings, About), startup to the
first usable frame, input latency, idle CPU/RSS, resize, quit paths,
preferences and language across real restarts, and terminal restoration."""
import argparse, fcntl, json, os, pty, select, signal, struct, subprocess, sys, tempfile, termios, time

ALT_ON, ALT_OFF, SHOW = b"\x1b[?1049h", b"\x1b[?1049l", b"\x1b[?25h"


class Tui:
    def __init__(self, binary, root, cols=120, rows=32, env=None, args=("tui",)):
        self.pid, self.fd = pty.fork()
        if self.pid == 0:
            # English unless a test asks otherwise (the system language is
            # the default for users who never chose one).
            os.execve(binary, [binary, "--root", root, *args], {**os.environ, "TERM": "xterm-256color", "LC_ALL": "C.UTF-8", **(env or {})})
        self.resize(cols, rows)
        self.out = b""
        self.start = time.perf_counter()

    def resize(self, cols, rows):
        fcntl.ioctl(self.fd, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))
        try:
            os.kill(self.pid, signal.SIGWINCH)
        except ProcessLookupError:
            pass

    def read_until(self, needle, timeout=10.0):
        deadline = time.perf_counter() + timeout
        mark = len(self.out)
        while time.perf_counter() < deadline:
            r, _, _ = select.select([self.fd], [], [], 0.02)
            if r:
                try:
                    data = os.read(self.fd, 65536)
                except OSError:
                    break
                if not data:
                    break
                self.out += data
                if needle in self.out[mark:]:
                    return time.perf_counter()
        return None

    def read_any(self, timeout=5.0):
        """Time of the first output bytes (the redraw after an input)."""
        r, _, _ = select.select([self.fd], [], [], timeout)
        if not r:
            return None
        t = time.perf_counter()
        self.out += os.read(self.fd, 65536)
        self.read_until(b"\x00never", 0.03)  # drain the rest of the frame
        return t

    def send(self, data):
        os.write(self.fd, data)

    def wait(self, timeout=10.0):
        deadline = time.perf_counter() + timeout
        while time.perf_counter() < deadline:
            self.read_until(b"\x00never", 0.05)
            pid, status = os.waitpid(self.pid, os.WNOHANG)
            if pid:
                return os.waitstatus_to_exitcode(status)
        os.kill(self.pid, signal.SIGKILL)
        return None

    def cpu_rss(self):
        with open(f"/proc/{self.pid}/stat") as f:
            fields = f.read().rsplit(")", 1)[1].split()
        ticks = int(fields[11]) + int(fields[12])
        rss = next(int(l.split()[1]) for l in open(f"/proc/{self.pid}/status") if l.startswith("VmRSS"))
        return ticks, rss


class Screen:
    """Minimal terminal model (cursor positioning, erase, text) so checks read
    the screen as displayed: Ratatui rewrites only the cells that changed."""
    CSI = __import__("re").compile(rb"\x1b\[([0-9;?<>=]*)[ -/]*([@-~])|\x1b[()][0-9A-Za-z]|\x1b[=>78]")

    def __init__(self, cols, rows):
        self.cols, self.rows, self.x, self.y = cols, rows, 0, 0
        self.g = [[" "] * cols for _ in range(rows)]

    def feed(self, data):
        pos = 0
        for m in self.CSI.finditer(data):
            self._text(data[pos:m.start()])
            pos = m.end()
            if m.group(2) in (b"H", b"f"):
                a = (m.group(1).decode().split(";") + ["", ""])[:2]
                self.y, self.x = max(0, int(a[0] or 1) - 1), max(0, int(a[1] or 1) - 1)
            elif m.group(2) == b"J" and m.group(1) in (b"2", b"3"):
                self.g = [[" "] * self.cols for _ in range(self.rows)]
        self._text(data[pos:])

    def _text(self, b):
        import unicodedata
        for ch in b.decode("utf-8", "replace"):
            if ch == "\r":
                self.x = 0
            elif ch == "\n":
                self.y += 1
            elif ch >= " ":
                if 0 <= self.y < self.rows and 0 <= self.x < self.cols:
                    self.g[self.y][self.x] = ch
                self.x += 2 if unicodedata.east_asian_width(ch) in "WF" else 1

    def text(self):
        return "\n".join("".join(r) for r in self.g)


def make_instance(root, iid, name=None, mc="1.21.1"):
    inst = os.path.join(root, "data", "instances", iid)
    os.makedirs(inst, exist_ok=True)
    with open(os.path.join(inst, "instance.toml"), "w") as f:
        f.write(f'schema_version = 1\nid = "{iid}"\nname = "{name or iid}"\nminecraft_version = "{mc}"\ncreated_at_unix = 1795990315\n')


def screen_text(t, cols=120, rows=32):
    sc = Screen(cols, rows)
    sc.feed(t.out)
    return sc.text()


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("binary")
    ap.add_argument("--root", help="isolated root (default: new temporary root)")
    ap.add_argument("--runs", type=int, default=5)
    a = ap.parse_args()
    binary = os.path.abspath(a.binary)
    root = a.root or tempfile.mkdtemp(prefix="prism-tui-pty-")
    failures, results = [], {}

    def check(name, ok, detail=""):
        print(("PASS " if ok else "FAIL ") + name + (f" ({detail})" if detail else ""))
        if not ok:
            failures.append(name)

    # Non-interactive use is refused (stdout redirected).
    p = subprocess.run([binary, "--root", root, "tui"], capture_output=True, stdin=subprocess.DEVNULL, timeout=10)
    check("refuses non-interactive stdin/stdout", p.returncode != 0 and b"interactive terminal" in p.stderr)
    # Bare `tui-mc`: help when not interactive, the TUI in a terminal.
    p = subprocess.run([binary, "--root", root], capture_output=True, stdin=subprocess.DEVNULL, timeout=10)
    check("bare tui-mc without a terminal prints help (exit 0, no TUI)",
          p.returncode == 0 and b"Usage: tui-mc" in p.stdout and b"\x1b[?1049h" not in p.stdout, str(p.returncode))
    t = Tui(binary, root, args=())
    opened = t.read_until(b"Create instance", 15)
    t.send(b"q")
    code = t.wait()
    check("bare tui-mc in a terminal opens the TUI on Home and quits cleanly",
          bool(opened) and code == 0 and t.out.rfind(b"\x1b[?1049l") > t.out.rfind(b"\x1b[?1049h"), str(code))

    starts = []
    for _ in range(a.runs):
        t = Tui(binary, root)
        ready = t.read_until(b"Create instance")
        if ready:
            starts.append((ready - t.start) * 1000)
        t.send(b"q")
        t.wait()
    starts.sort()
    results["startup_first_frame_ms"] = {"median": round(starts[len(starts) // 2], 1), "min": round(starts[0], 1), "max": round(starts[-1], 1)} if starts else None
    check("first usable frame is Home (instances + Create)", bool(starts), json.dumps(results["startup_first_frame_ms"]))
    make_instance(root, "pty1", "PTY One")
    make_instance(root, "pty2", "PTY Two", "26.3")
    t = Tui(binary, root)
    t.read_until(b"Create instance")
    t.read_until(b"\x00never", 0.3)
    txt = screen_text(t)
    order_ok = txt.find("PTY One") < txt.find("+ Create instance") and txt.find("PTY Two") < txt.find("+ Create instance")
    check("Home: title, real instances, Create last, no sidebar", "Your instances" in txt and order_ok and "Menu" not in txt and "Mods & content" not in txt, txt.split("\n")[3][:80])
    t.send(b"n")
    created = t.read_until(b"Custom instance", 3) is not None
    t.send(b"\x1b")
    t.read_until(b"Your instances", 3)
    t.send(b"s")
    sett = t.read_until(b"Appearance", 3) is not None
    t.send(b"\x1b")
    t.read_until(b"Your instances", 3)
    t.send(b"a")
    about = t.read_until(b"Not affiliated with Mojang or Microsoft", 3) is not None
    t.send(b"\x1b")
    t.read_until(b"Your instances", 3)
    t.send(b"t")
    tasks = t.read_until(b"every instance", 3) is not None
    t.send(b"\x1b")
    t.read_until(b"Your instances", 3)
    check("Home keys: n creation, s settings, a About, t tasks; Esc returns Home", created and sett and about and tasks, f"{created} {sett} {about} {tasks}")
    t.send(b"\r")
    ws = t.read_until(b"1 Overview", 3) is not None
    t.read_until(b"\x00never", 0.3)
    txt = screen_text(t)
    no_global = "Accounts" not in txt and "Import Prism" not in txt and "Diagnostics" not in txt
    t.send(b"\x1b")
    back = t.read_until(b"Your instances", 3) is not None
    alive = os.waitpid(t.pid, os.WNOHANG)[0] == 0
    check("Enter opens the workspace (no launch); its sidebar has no global screens; Esc returns Home", ws and no_global and back and alive)
    t.send(b"q")
    t.wait()

    t = Tui(binary, root)
    t.read_until(b"Your instances")
    time.sleep(0.5)
    _, rss_home = t.cpu_rss()
    results["idle_rss_home_kib"] = rss_home
    hl = []
    for key in [b"\x1b[B", b"\x1b[A"] * 6:
        sent = time.perf_counter()
        t.send(key)
        got = t.read_any(5)
        if got:
            hl.append((got - sent) * 1000)
        time.sleep(0.05)
    hl.sort()
    results["home_input_to_render_ms"] = {"median": round(hl[len(hl) // 2], 2), "max": round(hl[-1], 2)} if hl else None
    t.send(b"\r")
    t.read_until(b"1 Overview")
    time.sleep(0.5)
    c0, rss0 = t.cpu_rss()
    time.sleep(3.0)
    c1, rss1 = t.cpu_rss()
    hz = os.sysconf("SC_CLK_TCK")
    results["idle_cpu_percent_3s"] = round((c1 - c0) / hz / 3.0 * 100, 2)
    results["idle_rss_kib"] = rss1
    check("idle CPU near zero (no busy polling)", results["idle_cpu_percent_3s"] < 1.0, f"{results['idle_cpu_percent_3s']} %")
    check("idle RSS below 50 MiB", rss1 < 50 * 1024, f"{rss1} KiB")
    lat = []
    # Ratatui emits only changed cells, so latency is measured to the first
    # redraw bytes after each screen-switching key.
    for key in [b"5", b"1", b"9", b"1"] * 3:
        sent = time.perf_counter()
        t.send(key)
        got = t.read_any(5)
        if got:
            lat.append((got - sent) * 1000)
        time.sleep(0.05)
    lat.sort()
    results["input_to_render_ms"] = {"median": round(lat[len(lat) // 2], 2), "max": round(lat[-1], 2)} if lat else None
    check("input-to-render latency measured", len(lat) == 12, json.dumps(results["input_to_render_ms"]))
    t.send(b"?")
    t.read_until(b"shortcuts", 3)
    t.read_until(b"\x00never", 0.3)
    check("help overlay", "Keyboard shortcuts" in screen_text(t))
    t.send(b"x")
    time.sleep(0.1)
    t.send(b"3/")
    time.sleep(0.1)
    before = len(t.out)
    t.send("q世界?".encode())
    # Wide glyphs arrive as separate cell writes (cursor moves between them).
    t.read_until("q世".encode())
    t.read_until(b"\x00never", 0.3)
    typed = "q世".encode() in t.out[before:] and "界".encode() in t.out[before:]
    time.sleep(0.2)
    alive = os.waitpid(t.pid, os.WNOHANG)[0] == 0 and b"Keyboard shortcuts" not in t.out[before:]
    check("typing captures q and ? (no quit, no help)", typed and alive)
    t.send(b"\x1b")
    time.sleep(0.1)  # a bare ESC followed at once by a key reads as Alt-key
    t.read_until(b"\x00never", 0.2)
    still_ws = b"Your instances" not in t.out[before:]
    t.send(b"\x1b")
    home_again = t.read_until(b"Your instances", 3) is not None
    check("Escape: first stops typing, then returns Home", still_ws and home_again)
    time.sleep(0.1)
    for cols, rows in [(60, 18), (40, 10), (30, 8), (200, 60), (120, 32)]:
        t.resize(cols, rows)
        time.sleep(0.15)
    alive = os.waitpid(t.pid, os.WNOHANG)[0] == 0
    check("survives resizing to 30x8 and 200x60", alive)
    t.read_until(b"\x00never", 0.3)  # drain earlier frames first
    mark = len(t.out)
    t.resize(30, 8)
    t.read_until(b"small")
    t.read_until(b"\x00never", 0.3)
    check("too-small message", b"small" in t.out[mark:] and b"Terminal" in t.out[mark:])
    t.resize(120, 32)
    _, rss2 = t.cpu_rss()
    results["rss_after_navigation_kib"] = rss2
    t.send(b"q")
    code = t.wait()
    check("q quits with exit 0", code == 0, str(code))
    check("terminal restored after q", t.out.rfind(ALT_OFF) > t.out.rfind(ALT_ON) and t.out.rfind(SHOW) > t.out.rfind(ALT_ON))

    t = Tui(binary, root)
    t.read_until(b"Your instances")
    t.send(b"\x03")
    code = t.wait()
    check("Ctrl-C quits cleanly", code == 0 and ALT_OFF in t.out, str(code))

    t = Tui(binary, root)
    t.read_until(b"Your instances")
    os.kill(t.pid, signal.SIGTERM)
    code = t.wait()
    check("SIGTERM quits and restores", code == 0 and ALT_OFF in t.out, str(code))

    # dev.8: keyboard disambiguation (kitty protocol) only when requested or
    # detected; Ctrl-Enter (CSI 13;5u) reaches "install selected" (with no
    # instance selected it says so, nothing starts); the protocol is popped
    # on exit.
    t = Tui(binary, root, env={"TUI_MC_KEYBOARD": "enhanced"})
    t.read_until(b"Your instances")
    pushed = b"\x1b[>1u" in t.out
    t.send(b"\r")
    t.read_until(b"1 Overview")
    t.send(b"3")
    t.read_until(b"Results")
    time.sleep(0.1)
    t.send(b"\x1b[13;5u")
    t.read_until(b"selected", 3)
    t.read_until(b"\x00never", 0.3)
    hit = "Nothing selected" in screen_text(t)
    t.send(b"0")
    t.read_until(b"Selection for", 3)
    t.read_until(b"\x00never", 0.3)
    sel = "Selection for pty1" in screen_text(t)
    t.send(b"q")
    code = t.wait()
    check("Ctrl-Enter via keyboard protocol reaches install-selected", pushed and hit and code == 0, f"pushed={pushed} hit={hit}")
    check("selection screen on 0", sel)
    check("keyboard protocol popped on exit", t.out.rfind(b"\x1b[<1u") > t.out.rfind(b"\x1b[>1u") or t.out.rfind(b"\x1b[<u") > t.out.rfind(b"\x1b[>1u"), repr(t.out[-200:]))
    t = Tui(binary, root, env={"PRISM_TUI_KEYBOARD": "legacy"})  # the former variable name is still read
    t.read_until(b"Your instances")
    t.send(b"q")
    t.wait()
    check("legacy mode never requests the protocol", b"\x1b[>1u" not in t.out)

    # Preferences survive real restarts (theme x borders x density), and
    # changing one never resets another; environment overrides are not saved.
    proot = os.path.join(root, "prefs-root")
    themes = ["dark", "light", "high-contrast", "mono"]
    borders = ["unicode", "ascii"]
    densities = ["compact", "comfortable", "spacious"]
    state = {"theme": "dark", "borders": "unicode", "density": "comfortable"}
    order = {"theme": (themes, b"t"), "borders": (borders, b"a"), "density": (densities, b"d")}
    import re as _re

    def settings_shows_text(txt, st):
        # Settings > Appearance rows: "Theme   dark", "Borders   ascii (…)",
        # "Display density   compact · up to …".
        for k, label in (("theme", "Theme"), ("borders", "Borders"), ("density", "Display density")):
            m = _re.search(label + r"\s{2,}(\S+)", txt)
            if not m or m.group(1) != st[k]:
                return False
        return True

    def settings_shows(t, st):
        return settings_shows_text(screen_text(t), st)

    def open_appearance(t):
        t.send(b"s")
        t.read_until(b"Appearance", 3)
        t.send(b"\x1b[B")  # General -> Appearance
        t.read_until(b"Display density", 3)
        t.read_until(b"\x00never", 0.2)

    ok_all, bad = True, []
    for th in themes:
        for bo in borders:
            for de in densities:
                want = {"theme": th, "borders": bo, "density": de}
                t = Tui(binary, proot)
                t.read_until(b"Your instances")
                open_appearance(t)
                for k, (values, keyb) in order.items():
                    while state[k] != want[k]:
                        t.send(keyb)
                        t.read_until(b"(saved)", 2)
                        state[k] = values[(values.index(state[k]) + 1) % len(values)]
                t.send(b"q")
                t.wait()
                t = Tui(binary, proot)
                t.read_until(b"Your instances")
                open_appearance(t)
                shown = settings_shows(t, want)
                t.send(b"q")
                t.wait()
                saved = open(os.path.join(proot, "config", "tui.toml")).read()
                on_disk = all(f'{k} = "{v}"' in saved for k, v in want.items())
                if not (shown and on_disk):
                    ok_all = False
                    bad.append((th, bo, de, shown, on_disk))
    check("all 24 theme/border/density combinations survive a restart", ok_all, str(bad[:3]))
    t = Tui(binary, proot, env={"NO_COLOR": "1", "TUI_MC_ASCII": "1"})
    t.read_until(b"Your instances")
    open_appearance(t)
    t.send(b"d")
    noted = t.read_until(b"override", 2) is not None
    t.send(b"q")
    t.wait()
    saved = open(os.path.join(proot, "config", "tui.toml")).read()
    check(
        "NO_COLOR / TUI_MC_ASCII apply per session and are never saved",
        noted and 'theme = "mono"' in saved and 'borders = "ascii"' in saved and 'density = "compact"' in saved,
        saved.replace("\n", " | ")[-120:],
    )
    t = Tui(binary, proot)
    t.read_until(b"Your instances")
    open_appearance(t)
    check("preferences after an overridden session are unchanged", settings_shows(t, {"theme": "mono", "borders": "ascii", "density": "compact"}))
    t.send(b"q")
    t.wait()

    # dev.10: selection persistence and history retention survive restarts
    # without resetting theme, borders or density.
    t = Tui(binary, proot)
    t.read_until(b"Your instances")
    t.send(b"s")
    t.read_until(b"Keep selections")
    t.send(b"s")
    t.read_until(b"(saved)", 2)
    t.send(b"h")
    t.read_until(b"(saved)", 2)
    t.send(b"q")
    t.wait()
    saved = open(os.path.join(proot, "config", "tui.toml")).read()
    t = Tui(binary, proot)
    t.read_until(b"Your instances")
    t.send(b"s")
    t.read_until(b"Keep selections")
    t.read_until(b"\x00never", 0.2)
    general = screen_text(t)
    t.send(b"\x1b[B")
    t.read_until(b"Display density", 3)
    t.read_until(b"\x00never", 0.2)
    txt = screen_text(t)
    t.send(b"q")
    t.wait()
    check(
        "selections and history preferences survive a restart; theme/borders/density unchanged",
        "selections = false" in saved and "history = 1000" in saved
        and _re.search(r"Keep selections across restarts\s+off", general) is not None
        and "last 1000 tasks" in general and settings_shows_text(txt, {"theme": "mono", "borders": "ascii", "density": "compact"}),
        saved.replace("\n", " | ")[-160:],
    )
    # dev.11: the language applies at once and survives a restart; other
    # preferences are untouched.
    t = Tui(binary, proot)
    t.read_until(b"Your instances")
    t.send(b"s")
    t.read_until(b"Appearance", 3)
    t.send(b"\x1b[B\x1b[B")  # Language
    t.read_until(b"English", 3)
    t.send(b"\r")  # into the rows
    time.sleep(0.1)
    t.send(b"\x1b[B\r")  # Francais
    now_fr = t.read_until("Paramètres".encode(), 3) is not None
    t.send(b"q")
    t.wait()
    saved = open(os.path.join(proot, "config", "tui.toml")).read()
    t = Tui(binary, proot)
    fr_home = t.read_until(b"Vos instances", 5) is not None
    t.send(b"q")
    t.wait()
    check(
        "language switches immediately and survives a restart (other preferences kept)",
        now_fr and fr_home and 'language = "fr"' in saved and 'theme = "mono"' in saved and 'density = "compact"' in saved,
        saved.replace("\n", " | ")[-160:],
    )
    # Saved selections are restored after a restart: a deleted instance's
    # queue is dropped with a note; nothing installs by itself.
    sroot = os.path.join(root, "selection-root")
    inst = os.path.join(sroot, "data", "instances", "p1")
    os.makedirs(inst, exist_ok=True)
    with open(os.path.join(inst, "instance.toml"), "w") as f:
        f.write('schema_version = 1\nid = "p1"\nname = "p1"\nminecraft_version = "1.21.1"\ncreated_at_unix = 1795990315\n')
    os.makedirs(os.path.join(sroot, "data", "tui"), exist_ok=True)
    with open(os.path.join(sroot, "data", "tui", "selections.json"), "w") as f:
        json.dump({"schema": 1, "generation": 1, "queues": {
            "p1": [{"project_id": "ZZZZZZZ1", "slug": "restored-one", "title": "Restored One", "kind": "mod", "version": None, "added": 1795990315},
                   {"project_id": "ZZZZZZZ2", "slug": "restored-two", "title": "Restored Two", "kind": "mod", "version": None, "added": 1795990315}],
            "ghost": [{"project_id": "ZZZZZZZ3", "slug": "gone", "title": "Gone", "kind": "mod", "version": None, "added": 1}]}}, f)
    t = Tui(binary, sroot)
    t.read_until(b"Your instances")
    t.read_until(b"\x00never", 1.0)
    t.send(b"\r")
    t.read_until(b"1 Overview", 3)
    t.send(b"0")
    t.read_until(b"Selection for p1", 3)
    t.read_until(b"\x00never", 0.5)
    sc = Screen(120, 32)
    sc.feed(t.out)
    txt = sc.text()
    started = b"Install batch" in t.out
    t.send(b"q")
    t.wait()
    after = json.load(open(os.path.join(sroot, "data", "tui", "selections.json")))
    check(
        "saved selections restored after a restart (deleted instance dropped, nothing installed)",
        "Restored One" in txt and "Restored Two" in txt and "ghost" not in after["queues"] and not started,
        txt.split("\n")[1][:100] if txt else "",
    )

    # Installed content appears without a restart: a mod installed (local
    # import, offline) while Browse is shown is listed when Mods opens again
    # (the Mods list read earlier is invalidated), then while Mods is shown.
    import zipfile
    croot = os.path.join(root, "content-root")
    make_instance(croot, "fab", "Fabric Test", "1.20.1")
    with open(os.path.join(croot, "data", "instances", "fab", ".prism-installation.json"), "w") as f:
        json.dump({"schema": 1, "loader": {"kind": "fabric", "version": "0.16.10", "stable": True,
                   "minecraft": "1.20.1", "minimum_java": 17, "overlay": {"id": "x", "type": "release"}}}, f)
    jars = []
    for n in ("alpha", "beta"):
        jar = os.path.join(croot, f"{n}-1.0.jar")
        with zipfile.ZipFile(jar, "w") as z:
            z.writestr("fabric.mod.json", json.dumps({"id": n, "version": "1.0"}))
        jars.append(jar)
    t = Tui(binary, croot)
    t.read_until(b"Create instance")
    t.send(b"\r")
    t.read_until(b"1 Overview", 3)
    t.send(b"2")
    t.read_until(b"Nothing here yet", 3)
    # Import, then Browse in the same burst: the install ends while hidden.
    t.send(b"i" + jars[0].encode() + b"\r3")
    t.read_until(b"Imported alpha", 5)
    t.read_until(b"\x00never", 0.5)
    t.send(b"2")
    t.read_until(b"\x00never", 0.8)
    listed = lambda name: any(name in l and "Imported" not in l for l in screen_text(t).split("\n"))
    hidden = listed("alpha-1.0.jar")
    # Visible: listed with no key pressed after the install.
    t.send(b"i" + jars[1].encode() + b"\r")
    t.read_until(b"Imported beta", 5)
    t.read_until(b"\x00never", 0.8)
    visible = listed("beta-1.0.jar")
    t.send(b"\x1b\x1bq")
    t.wait()
    check(
        "installed content appears without a restart (hidden Mods re-read; visible Mods updated)",
        hidden and visible,
        f"listed after reopening Mods: {hidden}; listed while visible: {visible}",
    )

    # dev.12: launch settings, Home organization, cache preview, two sessions.
    groot = os.path.join(root, "settings-root")
    make_instance(groot, "inst", "Instance One", "1.21.1")
    make_instance(groot, "zeta", "Zeta", "1.9")
    down = lambda n: b"\x1b[B" * n
    # Global default: Settings, Minecraft defaults (6th category), rows,
    # Maximum memory (3rd row), 6G, apply.
    t = Tui(binary, groot)
    t.read_until(b"Create instance")
    t.send(b"s")
    t.read_until(b"General", 3)
    t.send(down(5) + b"\r")
    t.read_until(b"Maximum memory", 3)
    t.send(down(2) + b"\r")
    t.read_until(b"MiB", 2)
    t.send(b"\x7f" * 12 + b"6G\r")
    t.read_until(b"6144", 2)
    t.send(b"a")
    t.read_until(b"saved", 3)
    t.read_until(b"\x00never", 0.3)
    t.send(b"\x1b\x1bq")
    t.wait()
    cfg = open(os.path.join(groot, "config", "config.toml")).read() if os.path.exists(os.path.join(groot, "config", "config.toml")) else ""
    t = Tui(binary, groot)
    t.read_until(b"Create instance")
    t.send(b"\r")
    t.read_until(b"1 Overview", 3)
    t.send(b",")
    shown = t.read_until(b"6144 MiB", 3) is not None
    # Instance override: JVM arguments (4th row), apply, then R restores.
    t.send(down(3) + b"\r")
    t.read_until(b"JVM", 2)
    t.send(b"-XX:+UseG1GC -Dnote='a b'\r")
    t.read_until(b"unsaved", 2)
    t.send(b"a")
    t.read_until(b"launch settings saved", 3)
    t.read_until(b"\x00never", 0.3)
    launch = os.path.join(groot, "data", "instances", "inst", "launch.toml")
    override = os.path.exists(launch) and "UseG1GC" in open(launch).read()
    t.send(b"R")
    t.read_until(b"y", 2)
    t.send(b"y")
    t.read_until(b"inherit", 3)
    t.read_until(b"\x00never", 0.5)
    restored = not os.path.exists(launch) and any(n.startswith("launch.toml.reset-") for n in os.listdir(os.path.dirname(launch)))
    t.send(b"\x1b\x1bq")
    t.wait()
    check(
        "launch settings: global default saved and inherited after a restart; instance override saved, then inherited values restored",
        "max_ram_mib = 6144" in cfg and shown and override and restored,
        f"config {'max_ram_mib = 6144' in cfg}; inherited {shown}; override {override}; restored {restored}",
    )
    # Home organization: o (manual, then version), m group; two sessions at
    # once: each change is merged into the file; a restart keeps both.
    a = Tui(binary, groot)
    b = Tui(binary, groot)
    a.read_until(b"Create instance")
    b.read_until(b"Create instance")
    a.send(b"oo")
    a.read_until(b"by Minecraft version", 3)
    b.send(b"\x1b[Bm")
    b.read_until(b"Group", 3)
    b.send(b"Modded\r")
    b.read_until(b"[Modded]", 3)
    a.read_until(b"\x00never", 0.3)
    b.read_until(b"\x00never", 0.3)
    for x in (a, b):
        x.send(b"q")
        x.wait()
    orgf = os.path.join(groot, "data", "tui", "organization.json")
    org = json.load(open(orgf)) if os.path.exists(orgf) else {}
    t = Tui(binary, groot)
    t.read_until(b"Create instance")
    t.read_until(b"\x00never", 0.5)
    txt = screen_text(t)
    t.send(b"q")
    t.wait()
    check(
        "Home organization: sort mode and group from two concurrent sessions merged and kept after a restart",
        org.get("sort") == "version" and "Modded" in org.get("groups", {}).values() and "by Minecraft version" in txt and "[Modded]" in txt,
        f"sort {org.get('sort')}; groups {org.get('groups')}",
    )
    # Cache cleanup preview: Settings › Storage (10th category), measure.
    obj = os.path.join(groot, "cache", "objects", "sha1", "ab")
    os.makedirs(obj, exist_ok=True)
    junk = os.path.join(obj, "ab" + "9" * 38)
    open(junk, "wb").write(b"x" * 1000)
    old = time.time() - 3 * 3600
    os.utime(junk, (old, old))
    t = Tui(binary, groot)
    t.read_until(b"Create instance")
    t.send(b"s")
    t.read_until(b"General", 3)
    t.send(down(9) + b"\r")
    t.read_until(b"Measure storage", 3)
    t.send(down(3) + b"\r")
    t.read_until(b"\x00never", 2.0)
    previewed = "Files no instance uses" in screen_text(t) and "1 files" in screen_text(t)
    t.send(b"\x1b\x1bq")
    t.wait()
    check(
        "cache cleanup preview lists categories and removes nothing",
        previewed and os.path.exists(junk),
        f"preview {previewed}; file kept {os.path.exists(junk)}",
    )

    t = Tui(binary, root, env={"PRISM_TUI_TEST_PANIC": "1"})
    code = t.wait()
    restored = ALT_OFF in t.out and t.out.rfind(ALT_OFF) > t.out.rfind(ALT_ON)
    check("panic restores the terminal before reporting", code not in (0, None) and restored and b"PRISM_TUI_TEST_PANIC" in t.out, str(code))

    print(json.dumps(results, indent=2))
    print("PASSED: 0 failing checks" if not failures else f"FAILED: {failures}")
    sys.exit(1 if failures else 0)


if __name__ == "__main__":
    main()
