#!/usr/bin/env python3
"""Build, stage, archive and verify a Linux x86_64 release archive.

Only explicitly allow-listed files are packaged; nothing from instances,
caches, worlds, credentials, test roots, Git metadata or the target
directory is ever copied wholesale. Steps:

  1. build the release binary (unless --binary is given) and check its
     version against Cargo.toml (or --expect-version);
  2. check the ELF header (64-bit, x86-64), list needed shared libraries and
     the highest required glibc symbol version, and refuse a binary that
     embeds the builder's home directory (dependency source paths kept for
     panic messages would publish the local user name); builds made by this
     script remap those paths;
  3. generate third-party notices (cargo-about) and a CycloneDX SBOM
     (cargo-cyclonedx) from the exact dependency graph;
  4. stage the allow-listed files into a clean directory;
  5. write a deterministic .tar.gz (sorted names, fixed owner, mode and
     mtime, gzip mtime 0) and SHA256SUMS;
  6. re-open the archive and verify its entries independently, verify the
     checksum, extract it into a temporary directory and smoke-test the
     extracted binary in an isolated root.

Usage:
  source <dev tools dir>/env.sh   # scripts/dev_tools.py
  python3 scripts/package_release.py [--out target/dist] [--binary PATH]
      [--expect-version 0.1.0-dev.13] [--release-notes FILE]

Prints a JSON summary. Exit status is non-zero on any failed check. Nothing
is uploaded or published.
"""
import argparse
import gzip
import hashlib
import io
import json
import os
import re
import shutil
import stat
import subprocess
import sys
import tarfile
import tempfile
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
TARGET = "x86_64-unknown-linux-gnu"
# Archive members: (name in the archive, source path relative to ROOT or a
# generated file key, mode). Nothing else is ever added.
DOCS = [
    ("LICENSE", "LICENSE"),
    ("README.md", "README.md"),
    ("INSTALL.md", "docs/INSTALL.md"),
    ("KNOWN_ISSUES.md", "docs/KNOWN_ISSUES.md"),
    ("SECURITY.md", "docs/SECURITY.md"),
]
GENERATED = ["THIRD-PARTY-NOTICES.txt", "SBOM.cdx.json", "RELEASE-NOTES.md"]
EXE = "tui-mc"
NAME = "tui-mc-launcher"
ALLOWED_LIBS = {"libc.so.6", "libm.so.6", "libgcc_s.so.1", "ld-linux-x86-64.so.2", "libpthread.so.0", "libdl.so.2"}


def run(cmd, **kw):
    return subprocess.run(cmd, check=True, text=True, capture_output=True, **kw)


def cargo_version():
    return tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["package"]["version"]


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def elf_info(binary):
    with open(binary, "rb") as f:
        head = f.read(20)
    if head[:4] != b"\x7fELF":
        raise SystemExit("not an ELF file")
    if head[4] != 2 or head[5] != 1:
        raise SystemExit("not a 64-bit little-endian ELF")
    machine = int.from_bytes(head[18:20], "little")
    if machine != 62:
        raise SystemExit(f"unexpected ELF machine {machine} (x86-64 is 62)")
    needed = re.findall(r"Shared library: \[([^\]]+)\]", run(["readelf", "-d", str(binary)]).stdout)
    # Version requirements the loader enforces (weak-flagged ones excluded).
    vneeds = run(["readelf", "-V", "-W", str(binary)]).stdout
    # readelf prints "Flags: none", "Flags: WEAK" or an empty flag field.
    req = [m for m, flags in re.findall(r"Name: (GLIBC_[0-9.]+)\s+Flags:([^\n]*)", vneeds) if "WEAK" not in flags]
    glibc = max(req, key=lambda v: tuple(int(x) for x in v.split("_")[1].split(".")), default=None)
    return {"elf": "ELF64 x86-64", "needed": needed, "glibc_required": glibc}


def generate(staging, notes_src, version):
    out = {}
    notices = staging / "THIRD-PARTY-NOTICES.txt"
    run(["cargo-about", "generate", "-c", "packaging/about.toml", "--workspace",
         "packaging/about.hbs", "-o", str(notices)], cwd=ROOT)
    out["notices_bytes"] = notices.stat().st_size
    # cargo-cyclonedx writes next to each manifest: generate, move, clean up.
    run(["cargo", "cyclonedx", "-f", "json", "--target", TARGET, "--spec-version", "1.5",
         "--override-filename", "release-sbom"], cwd=ROOT)
    produced = ROOT / "crates/cli/release-sbom.json"
    # Workspace crates are recorded as path+file://<checkout>: replace the
    # local checkout path with a neutral one (no user name in the archive).
    sbom = produced.read_text().replace(f"path+file://{ROOT}", "path+file:///source")
    (staging / "SBOM.cdx.json").write_text(sbom)
    produced.unlink()
    for stray in ROOT.glob("crates/*/release-sbom.json"):
        stray.unlink()
    notes = staging / "RELEASE-NOTES.md"
    if notes_src:
        shutil.copyfile(ROOT / notes_src, notes)
    else:
        notes.write_text(
            f"# TUI MC Launcher {version} (development build)\n\n"
            "This archive is a development build made to test the release packaging.\n"
            "It is not a published release. Minecraft authentication and gameplay are\n"
            "not available. See KNOWN_ISSUES.md and INSTALL.md.\n"
        )
    return out


def repository():
    return tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["package"]["repository"]


def rewrite_links(staging, docs):
    """Markdown links in archived documents must work inside the archive.
    Each link is resolved against the repository path of the document it
    appears in. A link to a file the archive contains points to the archived
    file (at the archive root); any other repository-relative link points to
    the public repository. Prose mentions of archived `docs/...` files are
    renamed too. Returns the number of links changed."""
    in_archive = {src: name for name, src in docs}
    base = repository().rstrip("/") + "/blob/main/"
    changed = 0
    for name, src in docs:
        p = staging / name
        if p.suffix != ".md":
            continue
        srcdir = os.path.dirname(src)

        def fix(m):
            nonlocal changed
            label, target, anchor = m.group(1), m.group(2), m.group(3) or ""
            if re.match(r"[A-Za-z][A-Za-z0-9+.-]*:", target):
                return m.group(0)
            repo_path = os.path.normpath(os.path.join(srcdir, target))
            new = in_archive.get(repo_path) or base + repo_path
            if new == target:
                return m.group(0)
            changed += 1
            if label == f"[{target}]":
                label = f"[{new if repo_path in in_archive else repo_path}]"
            return f"{label}({new}{anchor})"

        text = re.sub(r"(\[[^\]]*\])\(([^)#\s]+)(#[^)\s]*)?\)", fix, p.read_text())
        for archived_name, archived_src in docs:
            if archived_src != archived_name:
                text = text.replace(archived_src, archived_name)
        p.write_text(text)
    return changed


def add(tar, name, data, mode, mtime):
    info = tarfile.TarInfo(name)
    info.size = len(data)
    info.mode = mode
    info.mtime = mtime
    info.uid = info.gid = 0
    info.uname = info.gname = ""
    info.type = tarfile.REGTYPE
    tar.addfile(info, io.BytesIO(data))


def write_archive(staging, top, archive, mtime):
    names = sorted(p.name for p in staging.iterdir())
    raw = io.BytesIO()
    with tarfile.open(fileobj=raw, mode="w", format=tarfile.PAX_FORMAT) as tar:
        dinfo = tarfile.TarInfo(top)
        dinfo.type, dinfo.mode, dinfo.mtime = tarfile.DIRTYPE, 0o755, mtime
        dinfo.uid = dinfo.gid = 0
        dinfo.uname = dinfo.gname = ""
        tar.addfile(dinfo)
        for n in names:
            p = staging / n
            if p.is_symlink() or not p.is_file():
                raise SystemExit(f"unexpected staged entry {n}")
            mode = 0o755 if n == EXE else 0o644
            add(tar, f"{top}/{n}", p.read_bytes(), mode, mtime)
    with open(archive, "wb") as f:
        with gzip.GzipFile(filename="", mode="wb", fileobj=f, mtime=0, compresslevel=9) as gz:
            gz.write(raw.getvalue())


def verify_archive(archive, top, expected):
    problems = []
    with tarfile.open(archive, "r:gz") as tar:
        members = tar.getmembers()
    seen = []
    for m in members:
        if m.name == top and m.isdir():
            continue
        if not m.name.startswith(top + "/") or ".." in Path(m.name).parts or m.name.startswith("/"):
            problems.append(f"unsafe path {m.name}")
        if not m.isfile():
            problems.append(f"not a regular file: {m.name}")
        if m.mode & (stat.S_ISUID | stat.S_ISGID | 0o022):
            problems.append(f"unexpected mode {oct(m.mode)} on {m.name}")
        seen.append(m.name[len(top) + 1:])
    if sorted(seen) != sorted(expected):
        problems.append(f"entries differ from the allow-list: {sorted(set(seen) ^ set(expected))}")
    return seen, problems


def smoke(archive, top, version):
    with tempfile.TemporaryDirectory(prefix="tui-mc-release-smoke-") as d:
        d = Path(d)
        with tarfile.open(archive, "r:gz") as tar:
            tar.extractall(d, filter="data")
        exe = d / top / EXE
        root = d / "root"
        checks = {}
        out = run([str(exe), "--version"]).stdout.strip()
        checks["version"] = out == f"{EXE} {version}"
        checks["help"] = "Usage" in run([str(exe), "--help"]).stdout
        checks["doctor"] = subprocess.run([str(exe), "--root", str(root), "doctor"], capture_output=True).returncode == 0
        rep = run([str(exe), "--root", str(root), "doctor", "report"]).stdout
        checks["doctor_report"] = "Report format" in rep and str(d) not in rep
        checks["instance_list"] = subprocess.run([str(exe), "--root", str(root), "instance", "list", "--json"], capture_output=True).returncode == 0
        checks["executable_bit"] = os.access(exe, os.X_OK)
        return checks


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--out", default="target/dist")
    ap.add_argument("--binary", help="package this binary instead of building one")
    ap.add_argument("--expect-version", help="required version (default: Cargo.toml)")
    ap.add_argument("--release-notes", help="release notes file (relative to the repository)")
    ap.add_argument("--allow-home-paths", action="store_true",
                    help="package a binary that embeds the home directory (local tests only)")
    a = ap.parse_args()
    version = a.expect_version or cargo_version()
    if a.binary:
        binary = Path(a.binary).resolve()
    else:
        # Remap the home directory (Cargo registry and sources) so the
        # binary carries no local path; a separate target directory keeps
        # the normal build cache intact.
        env = {**os.environ, "CARGO_TARGET_DIR": str(ROOT / "target/release-remapped"),
               "RUSTFLAGS": (os.environ.get("RUSTFLAGS", "") + f" --remap-path-prefix={Path.home()}=/build").strip()}
        run(["cargo", "build", "--release", "--locked", "-p", "tui-mc-launcher"], cwd=ROOT, env=env)
        binary = ROOT / "target/release-remapped/release/tui-mc"
    reported = run([str(binary), "--version"]).stdout.strip()
    if reported != f"{EXE} {version}":
        raise SystemExit(f"binary reports {reported!r}, expected '{EXE} {version}'")
    info = elf_info(binary)
    home = str(Path.home()).encode()
    info["home_path_strings"] = binary.read_bytes().count(home) if len(home) > 1 else 0
    if info["home_path_strings"] and not a.allow_home_paths:
        raise SystemExit(f"the binary embeds the home directory {info['home_path_strings']} times; "
                         "build with --remap-path-prefix (this script does when it builds) or pass --allow-home-paths for a local test")
    unexpected = [l for l in info["needed"] if l not in ALLOWED_LIBS]
    if unexpected:
        raise SystemExit(f"unexpected shared libraries: {unexpected}")
    out = (ROOT / a.out).resolve()
    top = f"{NAME}-{version}-x86_64-linux"
    staging = out / "staging" / top
    if staging.exists():
        shutil.rmtree(staging)
    staging.mkdir(parents=True)
    shutil.copyfile(binary, staging / EXE)
    for name, src in DOCS:
        shutil.copyfile(ROOT / src, staging / name)
    links = rewrite_links(staging, DOCS)
    gen = generate(staging, a.release_notes, version)
    # No member may carry the builder's home directory or user name.
    user = os.environ.get("USER", "")
    private = []
    for f in sorted(staging.iterdir()):
        data = f.read_bytes()
        if home in data or (len(user) >= 3 and re.search(rb"(?<![A-Za-z])" + re.escape(user.encode()) + rb"(?!alame-sudo)", data)):
            private.append(f.name)
    if private:
        raise SystemExit(f"archive members contain the home directory or user name: {private}")
    expected = [EXE] + [n for n, _ in DOCS] + GENERATED
    # The archive timestamp: the last commit time (deterministic per commit).
    mtime = int(run(["git", "log", "-1", "--format=%ct"], cwd=ROOT).stdout.strip() or 0)
    archive = out / f"{top}.tar.gz"
    write_archive(staging, top, archive, mtime)
    digest = sha256(archive)
    sums = out / "SHA256SUMS"
    sums.write_text(f"{digest}  {archive.name}\n")
    verified = run(["sha256sum", "-c", "SHA256SUMS"], cwd=out).stdout.strip()
    seen, problems = verify_archive(archive, top, expected)
    checks = smoke(archive, top, version)
    # Determinism: the same inputs give the same archive bytes.
    again = out / f".{top}.again.tar.gz"
    write_archive(staging, top, again, mtime)
    deterministic = sha256(again) == digest
    again.unlink()
    summary = {
        "version": version,
        "archive": str(archive.relative_to(ROOT)),
        "archive_bytes": archive.stat().st_size,
        "sha256": digest,
        "checksum_verification": verified,
        "binary_bytes": binary.stat().st_size,
        **info,
        **gen,
        "entries": sorted(seen),
        "problems": problems,
        "doc_links_rewritten": links,
        "smoke": checks,
        "archive_deterministic_from_same_inputs": deterministic,
    }
    print(json.dumps(summary, indent=2))
    if problems or not all(checks.values()) or not deterministic:
        sys.exit(1)


if __name__ == "__main__":
    main()
