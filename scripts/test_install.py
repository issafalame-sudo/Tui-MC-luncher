#!/usr/bin/env python3
"""Scenario tests for install.sh and uninstall.sh (Linux).

Every scenario runs in its own temporary directory with a fake HOME, its own
prefix and TMPDIR, so nothing outside it is touched. Platform conditions are
simulated with small PATH shims (uname, getconf, ldd, cargo, rustc) instead
of hooks in the scripts. Release archives are built here from a real
`tui-mc` binary, in the same layout as scripts/package_release.py, plus
deliberately broken variants.

Usage:
  python3 scripts/test_install.py [--binary target/release/tui-mc]
      [--archive DIR]   # also test a real archive + SHA256SUMS from package_release.py
      [--source]        # include a real `cargo build --release --locked` install
      [--network]       # include read-only GitHub release lookups

Exit status 1 if any check fails.
"""
import argparse
import hashlib
import io
import os
import shutil
import signal
import subprocess
import sys
import tarfile
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
INSTALL = ROOT / "install.sh"
UNINSTALL = ROOT / "uninstall.sh"
VERSION = "0.1.0-dev.13"
TOP = f"tui-mc-launcher-{VERSION}-x86_64-linux"
ARCHIVE = f"{TOP}.tar.gz"
DOCS = ["LICENSE", "README.md", "INSTALL.md", "KNOWN_ISSUES.md", "SECURITY.md",
        "RELEASE-NOTES.md", "THIRD-PARTY-NOTICES.txt", "SBOM.cdx.json"]
# Commands the scripts need, for a PATH without Rust or network tools.
BASE_TOOLS = ["bash", "env", "uname", "getconf", "ldd", "awk", "sed", "grep", "head", "od", "tr",
              "stat", "sha256sum", "tar", "gzip", "mktemp", "mkdir", "cp", "mv", "rm", "rmdir",
              "chmod", "cat", "date", "basename", "dirname", "sort", "sleep", "ls", "readlink"]

failures = []


def check(name, ok, detail=""):
    print(("PASS " if ok else "FAIL ") + name + (f"  [{detail}]" if detail and not ok else ""))
    if not ok:
        failures.append(name)


def sha(p):
    return hashlib.sha256(Path(p).read_bytes()).hexdigest()


def tree(home):
    """Every file of the launcher's data directories (new and former names)
    with its hash, to prove the scripts leave them untouched."""
    out = {}
    for base in (".config", ".local/share", ".cache", ".local/state"):
        for app in ("tui-mc-launcher", "prism-cli"):
            d = Path(home) / base / app
            for f in sorted(d.rglob("*")) if d.exists() else []:
                out[str(f.relative_to(home))] = sha(f) if f.is_file() else "dir"
    return out


def make_archive(dest, binary, *, extra=None, drop=None, evil=None, top=TOP, name=ARCHIVE):
    """A release archive like package_release.py makes, optionally broken."""
    dest.mkdir(parents=True, exist_ok=True)
    path = dest / name
    with tarfile.open(path, "w:gz") as tar:
        d = tarfile.TarInfo(top)
        d.type, d.mode = tarfile.DIRTYPE, 0o755
        tar.addfile(d)
        members = {"tui-mc": Path(binary).read_bytes()}
        members.update({n: f"{n} placeholder\n".encode() for n in DOCS})
        for n in drop or []:
            members.pop(n, None)
        members.update(extra or {})
        for n, data in members.items():
            info = tarfile.TarInfo(f"{top}/{n}")
            info.size, info.mode = len(data), 0o755 if n == "tui-mc" else 0o644
            tar.addfile(info, io.BytesIO(data))
        if evil == "traversal":
            info = tarfile.TarInfo(f"{top}/../evil")
            info.size = 4
            tar.addfile(info, io.BytesIO(b"evil"))
        elif evil == "symlink":
            info = tarfile.TarInfo(f"{top}/README.md.link")
            info.type, info.linkname = tarfile.SYMTYPE, "/etc/passwd"
            tar.addfile(info)
    (dest / "SHA256SUMS").write_text(f"{sha(path)}  {name}\n")
    return path, dest / "SHA256SUMS"


class Env:
    def __init__(self, base, name):
        self.dir = base / name
        self.home = self.dir / "home"
        self.prefix = self.dir / "pre fix"
        self.tmp = self.dir / "tmp"
        self.shims = self.dir / "shims"
        for d in (self.home, self.tmp, self.shims):
            d.mkdir(parents=True)
        self.path = f"{self.shims}:{os.environ['PATH']}"

    def shim(self, name, script):
        f = self.shims / name
        f.write_text("#!/bin/sh\n" + script + "\n")
        f.chmod(0o755)

    def minimal_path(self):
        """PATH with only BASE_TOOLS (no cargo, rustc, cc, curl, wget)."""
        tools = self.dir / "tools"
        tools.mkdir(exist_ok=True)
        for t in BASE_TOOLS:
            real = shutil.which(t)
            if real and not (tools / t).exists():
                (tools / t).symlink_to(real)
        self.path = f"{self.shims}:{tools}"

    def env(self):
        env = {"HOME": str(self.home), "PATH": self.path, "TMPDIR": str(self.tmp), "LC_ALL": "C.UTF-8",
               "TERM": "dumb"}
        # Cargo's own caches stay where the developer has them (a source
        # build must not download every crate again into the fake HOME).
        real_home = Path(os.environ.get("HOME", "/"))
        env["CARGO_HOME"] = os.environ.get("CARGO_HOME", str(real_home / ".cargo"))
        if "RUSTUP_HOME" in os.environ:
            env["RUSTUP_HOME"] = os.environ["RUSTUP_HOME"]
        return env

    def run(self, script, *args, stdin=subprocess.DEVNULL, timeout=600):
        return subprocess.run(["bash", str(script), *args], capture_output=True, text=True,
                              env=self.env(), stdin=stdin, timeout=timeout, cwd=self.dir)

    def install(self, *args):
        return self.run(INSTALL, "--prefix", str(self.prefix), *args)

    def uninstall(self, *args):
        return self.run(UNINSTALL, "--prefix", str(self.prefix), *args)

    @property
    def dest(self):
        return self.prefix / "bin" / "tui-mc"

    def tmp_clean(self):
        return not any(self.tmp.iterdir())


def seed_user_data(home):
    """Launcher data under both the new and the former directory names."""
    for base in (".config", ".local/share", ".cache", ".local/state"):
        for app in ("tui-mc-launcher", "prism-cli"):
            d = home / base / app
            (d / "instances/world 世界/minecraft/saves/W").mkdir(parents=True)
            (d / "instances/world 世界/minecraft/saves/W/level.dat").write_bytes(b"world data")
            (d / "config.toml").write_text("schema_version = 1\n")
            (d / "instances/world 世界/minecraft/mods").mkdir(parents=True)
            (d / "instances/world 世界/minecraft/mods/mod.jar").write_bytes(b"jar")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--binary", default=str(ROOT / "target/release/tui-mc"))
    ap.add_argument("--archive", help="directory with a real release archive and SHA256SUMS")
    ap.add_argument("--source", action="store_true")
    ap.add_argument("--network", action="store_true")
    a = ap.parse_args()
    binary = Path(a.binary).resolve()
    if not binary.is_file():
        sys.exit(f"build the binary first: {binary}")
    scratch = ROOT / "target"
    base = Path(tempfile.mkdtemp(prefix="tui-mc-install-tests-", dir=scratch if scratch.is_dir() else None))
    try:
        run_all(base, binary, a)
    finally:
        shutil.rmtree(base, ignore_errors=True)
    print(f"{'PASSED' if not failures else 'FAILED'}: {len(failures)} failing checks")
    return 1 if failures else 0


def run_all(base, binary, a):
    for script in (INSTALL, UNINSTALL):
        r = subprocess.run(["bash", "-n", str(script)], capture_output=True)
        check(f"{script.name}: bash syntax", r.returncode == 0, r.stderr.decode())
        r = subprocess.run(["bash", str(script), "--help"], capture_output=True, text=True)
        check(f"{script.name} --help", r.returncode == 0 and "Usage:" in r.stdout)
    if shutil.which("shellcheck"):
        r = subprocess.run(["shellcheck", str(INSTALL), str(UNINSTALL)], capture_output=True, text=True)
        check("shellcheck", r.returncode == 0, r.stdout[-800:])
    else:
        print("NOT RUN shellcheck (not installed)")

    good_dir = base / "archives/good"
    archive, sums = make_archive(good_dir, binary)

    # 1. Archive install with user data present; PATH advice; data untouched.
    e = Env(base, "archive")
    seed_user_data(e.home)
    before = tree(e.home)
    r = e.install("--dry-run", "--archive", str(archive), "--checksums", str(sums))
    check("dry run: verifies, changes nothing", r.returncode == 0 and "would install" in r.stdout and not e.prefix.exists(), r.stdout + r.stderr)
    r = e.install("--archive", str(archive), "--checksums", str(sums))
    check("archive install: checksum and contents verified, installed", r.returncode == 0 and "Checksum verified" in r.stdout and e.dest.is_file(), r.stdout + r.stderr)
    check("installed executable runs and reports its version",
          subprocess.run([str(e.dest), "--version"], capture_output=True, text=True).stdout.strip() == f"tui-mc {VERSION}")
    check("missing PATH entry: explained, no shell file edited",
          "is not in your PATH" in r.stdout and not (e.home / ".bashrc").exists() and not (e.home / ".zshrc").exists())
    check("temporary files cleaned up", e.tmp_clean() and not list((e.prefix / "bin").glob(".tui-mc.install.*")))
    manifest = e.prefix / "share/tui-mc-launcher-install/manifest"
    check("installation record written", manifest.is_file() and f"sha256={sha(e.dest)}" in manifest.read_text())
    # Reinstall (also with the prefix in PATH: no PATH advice).
    e.path = f"{e.prefix / 'bin'}:{e.path}"
    r = e.install("--archive", str(archive), "--checksums", str(sums))
    check("reinstall replaces its own earlier installation", r.returncode == 0 and "will be replaced" in r.stdout and "is not in your PATH" not in r.stdout, r.stdout + r.stderr)
    check("reinstall keeps the previous hash in the record", "previous_sha256=" + sha(e.dest) in manifest.read_text())
    # Non-interactive launch of the installed command: help, no TUI.
    p = subprocess.run([str(e.dest), "--root", str(e.dir / "r")], capture_output=True, text=True, stdin=subprocess.DEVNULL)
    check("installed tui-mc without a terminal prints help", p.returncode == 0 and "Usage: tui-mc" in p.stdout and not (e.dir / "r").exists())
    # Interactive launch: the TUI opens on Home.
    sys.path.insert(0, str(ROOT / "scripts"))
    from tui_pty import Tui
    t = Tui(str(e.dest), str(e.dir / "r"), args=())
    opened = t.read_until(b"Create instance", 15)
    t.send(b"q")
    check("installed tui-mc in a terminal opens the TUI", bool(opened) and t.wait() == 0)
    # Uninstall: dry run, then real; data preserved.
    r = e.uninstall("--dry-run")
    check("uninstall dry run lists, removes nothing", r.returncode == 0 and "Will remove" in r.stdout and e.dest.exists() and "NOT removed" in r.stdout, r.stdout)
    r = e.uninstall()
    check("uninstall removes only the executable and its record", r.returncode == 0 and not e.dest.exists() and not manifest.exists(), r.stdout + r.stderr)
    check("uninstall lists launcher data it keeps", "prism-cli" in r.stdout and "tui-mc-launcher" in r.stdout)
    check("user data (instances, worlds, mods, configuration, caches) untouched", tree(e.home) == before)
    check("directories created by install.sh removed again", not e.prefix.exists())
    r = e.uninstall()
    check("uninstall with nothing installed: exit 3, nothing removed", r.returncode == 3 and tree(e.home) == before, str(r.returncode))

    # 2. Verification failures: nothing installed.
    for name, kw, needle in [
        ("checksum mismatch", {"bad_sum": True}, "checksum mismatch"),
        ("path traversal entry", {"evil": "traversal"}, "unsafe path"),
        ("symbolic link entry", {"evil": "symlink"}, "link or special file"),
        ("unexpected extra file", {"extra": {"postinstall.sh": b"#!/bin/sh\nrm -rf ~\n"}}, "unexpected file"),
        ("missing LICENSE", {"drop": ["LICENSE"]}, "lacks"),
        ("wrong top directory", {"top": "other-dir"}, "unexpected path"),
    ]:
        bad_sum = kw.pop("bad_sum", False)
        arc, s = make_archive(base / "archives" / name.replace(" ", "-"), binary, **kw)
        if bad_sum:
            s.write_text("0" * 64 + f"  {ARCHIVE}\n")
        e = Env(base, "bad-" + name.replace(" ", "-"))
        r = e.install("--archive", str(arc), "--checksums", str(s))
        check(f"refused: {name} (exit 5, nothing installed)",
              r.returncode == 5 and needle in r.stderr and not e.dest.exists() and e.tmp_clean() and not (base / "archives/evil").exists(),
              f"{r.returncode}: {r.stderr.strip()[-300:]}")

    # 3. Unsupported platforms (release binaries), simulated with shims.
    e = Env(base, "arch")
    e.shim("uname", 'case "$1" in -m) echo aarch64 ;; -s) echo Linux ;; *) echo Linux ;; esac')
    r = e.install("--archive", str(archive), "--checksums", str(sums))
    check("unsupported architecture: explained, exit 7", r.returncode == 7 and "x86_64 only" in r.stdout and not e.dest.exists(), f"{r.returncode} {r.stdout[-200:]}")
    e = Env(base, "glibc")
    e.shim("getconf", 'echo "glibc 2.31"')
    r = e.install("--archive", str(archive), "--checksums", str(sums))
    check("glibc too old: explained, exit 7", r.returncode == 7 and "glibc 2.31" in r.stdout and "2.34" in r.stdout and not e.dest.exists(), f"{r.returncode} {r.stdout[-200:]}")
    e = Env(base, "musl")
    e.shim("getconf", "exit 1")
    e.shim("ldd", 'echo "musl libc (x86_64)"; exit 1')
    r = e.install("--archive", str(archive), "--checksums", str(sums))
    check("no glibc (musl): explained, exit 7", r.returncode == 7 and "glibc" in r.stdout and not e.dest.exists(), f"{r.returncode} {r.stdout[-200:]}")
    e = Env(base, "os")
    e.shim("uname", 'case "$1" in -m) echo x86_64 ;; *) echo Darwin ;; esac')
    r = e.install("--archive", str(archive), "--checksums", str(sums))
    check("non-Linux system: refused, exit 7", r.returncode == 7 and "Linux only" in r.stderr, f"{r.returncode}")

    # 4. Missing Rust and C compiler for a source build: explained, exit 4.
    e = Env(base, "norust")
    e.minimal_path()
    r = e.install("--from-source")
    check("missing Rust: explained with distribution instructions, exit 4",
          r.returncode == 4 and "cargo" in r.stderr and "rustc" in r.stderr and "C compiler" in r.stderr
          and ("dnf install" in r.stderr or "apt install" in r.stderr or "pacman" in r.stderr or "zypper" in r.stderr)
          and "sudo" in r.stderr and not e.dest.exists(), f"{r.returncode} {r.stderr[-400:]}")
    e = Env(base, "oldrust")
    e.shim("rustc", 'echo "rustc 1.75.0 (old)"')
    e.shim("cargo", 'echo "cargo must not run" >&2; exit 99')
    r = e.install("--from-source")
    check("Rust older than 1.100: explained, nothing built, exit 4", r.returncode == 4 and "1.100" in r.stderr and "cargo must not run" not in r.stderr, f"{r.returncode} {r.stderr[-300:]}")

    # 5. An unrelated executable is never overwritten (unless --force).
    e = Env(base, "unrelated")
    (e.prefix / "bin").mkdir(parents=True)
    e.dest.write_text("#!/bin/sh\necho someone else's tui-mc\n")
    e.dest.chmod(0o755)
    original = sha(e.dest)
    r = e.install("--archive", str(archive), "--checksums", str(sums))
    check("unrelated existing executable: refused, exit 6, unchanged", r.returncode == 6 and sha(e.dest) == original, f"{r.returncode} {r.stderr[-200:]}")
    r = e.install("--archive", str(archive), "--checksums", str(sums), "--force")
    check("--force replaces it explicitly", r.returncode == 0 and sha(e.dest) != original)
    # A tampered installed file is not removed by uninstall.
    e.dest.write_text("#!/bin/sh\necho changed\n")
    r = e.uninstall()
    check("uninstall refuses a changed executable (exit 6, kept)", r.returncode == 6 and e.dest.exists(), f"{r.returncode}")

    # 6. Interruption during a (simulated, slow) source build: clean exit,
    # temporary files removed, the previous installation intact.
    e = Env(base, "interrupt")
    r = e.install("--archive", str(archive), "--checksums", str(sums))
    previous = sha(e.dest)
    e.shim("rustc", 'echo "rustc 1.100.1 (shim)"')
    e.shim("cargo", "sleep 30")
    p = subprocess.Popen(["bash", str(INSTALL), "--prefix", str(e.prefix), "--from-source"],
                         env=e.env(), cwd=e.dir, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
                         stdin=subprocess.DEVNULL, start_new_session=True)
    time.sleep(1.5)
    os.killpg(p.pid, signal.SIGINT)
    out, err = p.communicate(timeout=30)
    check("interrupted installation: exit 130, message, nothing changed",
          p.returncode == 130 and "interrupted" in err and sha(e.dest) == previous, f"{p.returncode} {err[-200:]}")
    check("interrupted installation: temporary files removed",
          e.tmp_clean() and not list((e.prefix / "bin").glob(".tui-mc.install.*")))

    # 7. Usage errors and refused prefixes.
    e = Env(base, "usage")
    r = e.install("--archive", str(archive))
    check("--archive without --checksums: usage error (exit 2)", r.returncode == 2)
    r = e.run(INSTALL, "--prefix", str(e.dir / "a:b"), "--archive", str(archive), "--checksums", str(sums))
    check("prefix with a colon refused (exit 2)", r.returncode == 2)
    r = e.install("--bogus")
    check("unknown option: exit 2", r.returncode == 2)

    # 8. Optional: a real release archive from package_release.py.
    if a.archive:
        d = Path(a.archive).resolve()
        arcs = sorted(d.glob("tui-mc-launcher-*-x86_64-linux.tar.gz"))
        e = Env(base, "real-archive")
        if arcs:
            r = e.install("--archive", str(arcs[0]), "--checksums", str(d / "SHA256SUMS"))
            check(f"real release archive installs ({arcs[0].name})", r.returncode == 0 and e.dest.is_file(), r.stdout + r.stderr)
            r = e.uninstall()
            check("real release archive uninstalls", r.returncode == 0 and not e.dest.exists())
        else:
            check("real release archive present", False, str(d))

    # 9. Optional: a real source build (cargo build --release --locked).
    if a.source:
        e = Env(base, "source")
        seed_user_data(e.home)
        before = tree(e.home)
        e.path = os.environ["PATH"]
        env_target = os.environ.get("CARGO_TARGET_DIR")
        r = e.install("--from-source")
        check("source build installs (cargo build --release --locked)",
              r.returncode == 0 and "cargo build --release --locked" in r.stdout and e.dest.is_file(), (r.stdout + r.stderr)[-600:])
        check("source-built executable runs", subprocess.run([str(e.dest), "--version"], capture_output=True, text=True).stdout.startswith("tui-mc "))
        r = e.uninstall()
        check("source install uninstalls; data untouched", r.returncode == 0 and not e.dest.exists() and tree(e.home) == before)
        del env_target

    # 10. Optional: GitHub release lookups (read-only, no credentials).
    if a.network:
        e = Env(base, "network")
        r = e.install("--pre-alpha")
        check("--pre-alpha before the release exists: not found, exit 3, nothing installed",
              r.returncode == 3 and "was not found" in r.stderr and not e.dest.exists(), f"{r.returncode} {r.stderr[-300:]}")
        r = e.install()
        check("automatic mode without a published release: says so; non-interactive offers --from-source (exit 3)",
              r.returncode == 3 and ("No published release" in r.stdout or "Could not reach GitHub" in r.stdout) and "--from-source" in r.stderr,
              f"{r.returncode} {r.stdout[-300:]} {r.stderr[-200:]}")


if __name__ == "__main__":
    sys.exit(main())
