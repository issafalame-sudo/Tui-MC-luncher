#!/usr/bin/env python3
"""Check the repository's documentation structure.

Errors (exit status 1):
- the repository root holds Markdown files other than README.md
  (`--private` also allows AGENTS.md, which exists only in the private
  development repository);
- LICENSE is missing from the root;
- SECURITY.md or CONTRIBUTING.md is not where GitHub looks for it (the
  root, `.github/` or `docs/`), or is present in several places;
- a relative Markdown link points at a file or directory that does not exist;
- source, scripts or workflows mention a `docs/...` path that does not exist
  (a message that points users at a missing file).

Warnings (listed, not fatal): plain-text mentions of `docs/...md` files that
do not exist inside documents (generated registers and changelogs name
validation reports that live only in the private repository).

Usage: python3 scripts/check_docs.py [--private] [--root DIR]
"""
import argparse
import os
import re
import sys
from pathlib import Path

SKIP_DIRS = {".git", "target", "node_modules", "__pycache__", "sandbox"}
LINK = re.compile(r'\[[^\]]*\]\(([^)\s]+)(?:\s+"[^"]*")?\)')
DOC_MENTION = re.compile(r"(?<![\w/.-])docs/[A-Za-z0-9_./-]+\.md\b")
# Generated registers and histories: plain-text mentions are warnings only.
HISTORICAL = re.compile(r"^docs/(FEATURES|CHANGELOG|BENCHMARKS|ROADMAP)\.md$")


def walk(root, suffixes):
    for dirpath, dirs, files in os.walk(root):
        dirs[:] = [d for d in dirs if d not in SKIP_DIRS and not d.endswith("-check") and not d.startswith(".git") or d in (".github",)]
        for f in files:
            if f.endswith(suffixes) or f in ("LICENSE",):
                yield Path(dirpath) / f


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--private", action="store_true", help="allow AGENTS.md at the root (private repository)")
    ap.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
    a = ap.parse_args()
    root = a.root.resolve()
    errors, warnings = [], []

    allowed = {"README.md"} | ({"AGENTS.md"} if a.private else set())
    extra = sorted(p.name for p in root.glob("*.md") if p.name not in allowed)
    if extra:
        errors.append(f"root Markdown files other than README.md: {extra} (move them into docs/)")
    if not (root / "README.md").is_file():
        errors.append("README.md is missing from the root")
    if not (root / "LICENSE").is_file():
        errors.append("LICENSE is missing from the root")
    for name in ("SECURITY.md", "CONTRIBUTING.md"):
        found = [d for d in ("", ".github", "docs") if (root / d / name).is_file()]
        if not found:
            errors.append(f"{name} is not in the root, .github/ or docs/ (GitHub would not find it)")
        elif len(found) > 1:
            errors.append(f"{name} exists in several places: {found}")

    for md in walk(root, (".md",)):
        rel = md.relative_to(root).as_posix()
        text = md.read_text(encoding="utf-8", errors="replace")
        for m in LINK.finditer(text):
            target = m.group(1)
            if re.match(r"[A-Za-z][A-Za-z0-9+.-]*:", target) or target.startswith("#"):
                continue
            path = target.split("#", 1)[0]
            if not path:
                continue
            resolved = (md.parent / path).resolve()
            if not resolved.exists():
                errors.append(f"{rel}: broken link ({target})")
        if rel != "AGENTS.md":
            for m in DOC_MENTION.finditer(text):
                if not (root / m.group(0)).exists():
                    (warnings if HISTORICAL.match(rel) or "/VALIDATION-" in m.group(0) or "/REVIEW-" in m.group(0) else errors).append(
                        f"{rel}: mentions missing {m.group(0)}")

    for f in walk(root, (".rs", ".toml", ".py", ".yml", ".yaml", ".hbs")):
        rel = f.relative_to(root).as_posix()
        if rel.startswith("scripts/check_docs.py") or rel.startswith("scripts/export_public.py"):
            continue
        text = f.read_text(encoding="utf-8", errors="replace")
        for m in DOC_MENTION.finditer(text):
            if not (root / m.group(0)).exists():
                errors.append(f"{rel}: mentions missing {m.group(0)}")

    for w in sorted(set(warnings)):
        print(f"WARN  {w}")
    for e in sorted(set(errors)):
        print(f"ERROR {e}")
    n = len(set(errors))
    print(f"docs check: {n} error(s), {len(set(warnings))} warning(s)")
    return 1 if n else 0


if __name__ == "__main__":
    sys.exit(main())
