#!/usr/bin/env python3
"""Prepare an audited public source snapshot of an exact commit.

The private development repository (its .git directory, commit history,
tags, authors and e-mail addresses) is never copied: files are extracted
with `git archive <commit>`, which writes file contents only. Then:

  1. files matching EXCLUDE (private development records, internal release
     paperwork) are removed; nothing outside the commit can enter;
  2. the snapshot is scanned: gitleaks (secrets) and a personal-data scan
     (home paths, the local user and host names, e-mail addresses other
     than example/noreply ones, test-machine hardware, scratch paths);
  3. the snapshot is built and tested on its own, with a target directory
     outside it so it stays clean: format check, clippy, tests, release
     build, smoke tests, feature-registry and workflow checks;
  4. MANIFEST.sha256 (one line per file) and EXPORT-REPORT.json are written
     next to the snapshot, never inside it.

The owner then copies the snapshot into a separate clone of the public
repository and makes a fresh commit there (docs/GITHUB-SETUP.md). This
script never commits, pushes, or contacts a remote.

Usage:
  python3 scripts/export_public.py --commit <sha> --out <empty dir outside the repo>
  python3 scripts/export_public.py --worktree --out <dir>   # local dry run of
      the uncommitted tree (Git-visible files only); never for publication
Add --skip-build to scan only.
"""
import argparse
import fnmatch
import hashlib
import io
import json
import os
import re
import shutil
import socket
import subprocess
import sys
import tarfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
# Private development records kept only in the private repository.
EXCLUDE = [
    # The specification and the tooling that generates the feature register
    # from it (the generated docs/FEATURES.md is public).
    "AGENTS.md",
    "scripts/sync_features.py",
    "tests/test_feature_registry.py",
    "docs/feature-status.json",
    # Development planning, design notes, reviews, validation reports and
    # research notes (the public roadmap is README.md "Status and plans").
    "docs/ROADMAP.md",
    "docs/DESIGN.md",
    "docs/REVIEW-*.md",
    "docs/VALIDATION-*.md",
    "docs/TUI-CAPTURES-*.md",
    "docs/DEVELOPMENT-NOTES.md",
    "docs/PHASE0-REVIEW.md",
    "docs/PHASE1-RESEARCH.md",
    "docs/RESEARCH.md",
    # Release management.
    "docs/PUBLICATION-AUDIT.md",
    "docs/RELEASE-DECISIONS.md",
    "docs/RELEASE-CHECKLIST.md",
    "docs/PRE-ALPHA-READINESS.md",
    "docs/GITHUB-SETUP.md",
    ".claude/*",
    ".env*",
]
# Mentions that must not survive in the public snapshot.
AGENTS_REF = re.compile(rb"AGENTS\.md")
PRIVATE_DOC_REFS = re.compile(rb"docs/(?:VALIDATION|REVIEW|RELEASE-|PUBLICATION-AUDIT|PRE-ALPHA-READINESS|GITHUB-SETUP|DEVELOPMENT-NOTES|ROADMAP|DESIGN|PHASE|RESEARCH|TUI-CAPTURES|feature-status)")
# Generated registers and histories cite withheld development reports as
# evidence. In the snapshot each such mention is replaced (the private
# originals are untouched) so nothing points at a file that is not there.
REGISTERS = {"docs/FEATURES.md", "docs/CHANGELOG.md", "docs/BENCHMARKS.md"}
WITHHELD_MENTION = re.compile(r"`?docs/(?:REVIEW|VALIDATION|PHASE|DEVELOPMENT-NOTES|PUBLICATION-AUDIT|RELEASE-|PRE-ALPHA-READINESS|GITHUB-SETUP|TUI-CAPTURES|RESEARCH|ROADMAP|DESIGN)[A-Za-z0-9._-]*\.md`?")
WITHHELD_TEXT = "a maintainers' development report"


def neutralize_registers(snap):
    """Replace mentions of withheld documents in the registers; return the count."""
    total = 0
    for rel in sorted(REGISTERS):
        p = snap / rel
        if p.is_file():
            text = p.read_text(encoding="utf-8")
            new, n = WITHHELD_MENTION.subn(WITHHELD_TEXT, text)
            # "a report, a report and a report" reads as one plural mention.
            new = re.sub(re.escape(WITHHELD_TEXT) + r"(?:(?:,| and| or)(?: and)? " + re.escape(WITHHELD_TEXT) + r")+", "maintainers' development reports", new)
            if n:
                p.write_text(new, encoding="utf-8")
                total += n
    return total
# Not preceded by ":" or "/" (URL credentials in test inputs are not addresses).
EMAIL = re.compile(rb"(?<![:/\w.%+-])[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}")
EMAIL_OK = re.compile(rb"@(?:[A-Za-z0-9-]+\.)*(?:example\.(?:com|org|net)|example|invalid|test|localhost|users\.noreply\.github\.com|anthropic\.com)$|\.(?:gz|zip|jar|json|toml)$|^(?:git|noreply)@", re.I)
HARDWARE = re.compile(rb"GeForce|RTX ?\d{4}|Radeon RX|AD10\d|Ryzen \d|Core\(TM\)|i[3579]-\d{4,5}")
SCRATCH = re.compile(rb"/tmp/claude|scratchpad/|prism-cli-dev/rustup|\.claude/projects")


def run(cmd, **kw):
    return subprocess.run(cmd, check=True, text=True, capture_output=True, **kw)


def extract(args, out):
    if args.worktree:
        files = run(["git", "ls-files", "--cached", "--others", "--exclude-standard", "-z"], cwd=ROOT).stdout.split("\0")
        for f in filter(None, files):
            src = ROOT / f
            if src.is_file() and not src.is_symlink():
                (out / f).parent.mkdir(parents=True, exist_ok=True)
                shutil.copy(src, out / f)  # keeps the executable bit, like git archive
        return "worktree (NOT for publication)"
    commit = run(["git", "rev-parse", "--verify", args.commit + "^{commit}"], cwd=ROOT).stdout.strip()
    data = subprocess.run(["git", "archive", "--format=tar", commit], cwd=ROOT, check=True, capture_output=True).stdout
    with tarfile.open(fileobj=io.BytesIO(data)) as tar:
        for m in tar.getmembers():
            if m.issym() or m.islnk() or m.name.startswith("/") or ".." in Path(m.name).parts:
                raise SystemExit(f"refusing archive member {m.name}")
        tar.extractall(out, filter="data")
    return commit


def scan(out):
    home = str(Path.home()).encode()
    user = os.environ.get("USER", "").encode()
    host = socket.gethostname().split(".")[0].encode()
    repo = re.compile(rb"github\.com/" + re.escape(b"issafalame-sudo"))
    findings = []
    for p in sorted(out.rglob("*")):
        if not p.is_file():
            continue
        rel = str(p.relative_to(out))
        if rel == "scripts/export_public.py":
            continue  # holds the patterns themselves
        data = p.read_bytes()
        checks = []
        if len(home) > 1 and home in data:
            checks.append("home directory path")
        if len(user) >= 3:
            for m in re.finditer(re.escape(user), data):
                around = data[max(0, m.start() - 20): m.end() + 20]
                if not repo.search(around) and not re.search(rb"issafalame-sudo", around):
                    checks.append("local user name")
                    break
        if len(host) >= 4 and host.lower() not in (b"fedora", b"localhost") and re.search(rb"\b" + re.escape(host) + rb"\b", data):
            checks.append("host name")
        for m in EMAIL.finditer(data):
            if not EMAIL_OK.search(m.group(0)):
                checks.append(f"e-mail address ({m.group(0).split(b'@')[1].decode(errors='replace')})")
                break
        if HARDWARE.search(data):
            checks.append("hardware model")
        if SCRATCH.search(data):
            checks.append("private scratch or tool path")
        if AGENTS_REF.search(data) and rel not in ("scripts/validate.py", "scripts/check_docs.py"):
            checks.append("reference to the private specification")
        if PRIVATE_DOC_REFS.search(data):
            checks.append("reference to a private document")
        findings += [{"file": rel, "finding": c} for c in checks]
    leaks = None
    if shutil.which("gitleaks"):
        r = subprocess.run(["gitleaks", "dir", "--redact", "--no-banner", "--exit-code", "3", str(out)], capture_output=True, text=True)
        leaks = {0: "no leaks found", 3: "LEAKS FOUND"}.get(r.returncode, f"gitleaks error {r.returncode}")
        if r.returncode == 3:
            findings.append({"file": "*", "finding": "gitleaks reported secrets"})
    return findings, leaks


def build(out, target):
    env = {**os.environ, "CARGO_TARGET_DIR": str(target)}
    steps = [
        ["python3", "scripts/check_docs.py"],
        ["python3", "scripts/check_workflows.py"],
        ["cargo", "fmt", "--all", "--", "--check"],
        ["cargo", "clippy", "--workspace", "--all-targets", "--all-features", "--locked", "--", "-D", "warnings"],
        ["cargo", "test", "--workspace", "--all-features", "--locked"],
        ["cargo", "build", "--release", "--locked", "-p", "tui-mc-launcher"],
        ["env", f"PRISM_SMOKE_BIN={target}/release/tui-mc", "python3", "scripts/smoke.py"],
        ["python3", "scripts/test_install.py", "--binary", f"{target}/release/tui-mc"],
    ]
    results = []
    for cmd in steps:
        r = subprocess.run(cmd, cwd=out, env=env, capture_output=True, text=True)
        tail = (r.stdout + r.stderr).strip().splitlines()[-1:] or [""]
        results.append({"command": " ".join(cmd), "exit": r.returncode, "last_line": tail[0][:200]})
        if r.returncode:
            break
    return results


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    src = ap.add_mutually_exclusive_group(required=True)
    src.add_argument("--commit", help="exact approved commit to export")
    src.add_argument("--worktree", action="store_true", help="dry run of the uncommitted Git-visible tree")
    ap.add_argument("--out", required=True, type=Path, help="new or empty directory outside the repository")
    ap.add_argument("--skip-build", action="store_true")
    a = ap.parse_args()
    out = a.out.resolve()
    if ROOT == out or ROOT in out.parents and not str(out).startswith(str(ROOT / "target")):
        raise SystemExit("choose an output directory outside the repository (or under target/)")
    if out.exists() and any(out.iterdir()):
        raise SystemExit(f"{out} is not empty")
    snap = out / "tui-mc-launcher"
    snap.mkdir(parents=True)
    source = extract(a, snap)
    removed = []
    for p in sorted(snap.rglob("*"), reverse=True):
        rel = str(p.relative_to(snap))
        if p.is_file() and any(fnmatch.fnmatch(rel, pat) for pat in EXCLUDE):
            p.unlink()
            removed.append(rel)
    for p in sorted(snap.rglob("*"), reverse=True):  # directories the exclusions emptied
        if p.is_dir() and not any(p.iterdir()):
            p.rmdir()
    if (snap / ".git").exists():
        raise SystemExit("a .git entry reached the snapshot")
    neutralized = neutralize_registers(snap)
    findings, leaks = scan(snap)
    files = sorted(str(p.relative_to(snap)) for p in snap.rglob("*") if p.is_file())
    with open(out / "MANIFEST.sha256", "w") as m:
        for f in files:
            m.write(f"{hashlib.sha256((snap / f).read_bytes()).hexdigest()}  {f}\n")
    results = [] if a.skip_build else build(snap, out / "build-target")
    report = {
        "source": source,
        "snapshot": str(snap),
        "files": len(files),
        "bytes": sum((snap / f).stat().st_size for f in files),
        "excluded": removed,
        "register_mentions_neutralized": neutralized,
        "git_metadata_present": (snap / ".git").exists(),
        "gitleaks": leaks,
        "personal_data_findings": findings,
        "build_and_test": results,
    }
    (out / "EXPORT-REPORT.json").write_text(json.dumps(report, indent=2))
    print(json.dumps({k: v for k, v in report.items() if k != "excluded"} | {"excluded_count": len(removed)}, indent=2))
    failed = findings or leaks != "no leaks found" or any(r["exit"] for r in results)
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
