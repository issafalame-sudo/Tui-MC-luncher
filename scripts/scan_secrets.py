#!/usr/bin/env python3
"""Scan Git-visible source, including untracked work, without build/cache directories."""
from pathlib import Path
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]


def main() -> int:
    if not shutil.which("gitleaks"):
        print("NOT RUN: gitleaks is not installed")
        return 1
    output = subprocess.run(["git", "ls-files", "--cached", "--others", "--exclude-standard", "-z"], cwd=ROOT, capture_output=True, check=True)
    with tempfile.TemporaryDirectory(prefix="prism-secret-scan-") as temporary:
        stage = Path(temporary)
        for relative in set(output.stdout.decode().split("\0")) - {""}:
            source = ROOT / relative
            if source.is_symlink():
                raise ValueError(f"Refusing to follow repository symlink: {relative}")
            if not source.is_file():
                continue  # tracked in Git but moved or deleted in the working tree
            target = stage / relative
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(source, target)
        return subprocess.run(["gitleaks", "dir", "--redact", "--no-banner", str(stage)], check=False).returncode


if __name__ == "__main__":
    raise SystemExit(main())
