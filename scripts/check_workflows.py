#!/usr/bin/env python3
"""Check the GitHub Actions workflows against the project's policy.

- every `uses:` is pinned to a full 40-character commit SHA;
- top-level `permissions` exists and is read-only; write scopes appear only
  on the jobs that need them;
- every job has `timeout-minutes`;
- no `pull_request_target` or `workflow_run` trigger;
- no `${{ ... }}` expression inside a `run:` script (values go through
  `env:` so they cannot inject shell code);
- checkout never persists credentials;
- the renamed binary and packages are used (`tui-mc`, `tui-mc-launcher`,
  `tui-mc-core`), never the former `prism` binary or `prism-*` packages.

Requires PyYAML. Exit status 1 on any violation.
"""
import re
import sys
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[1]
SHA = re.compile(r"^[^@\s]+@[0-9a-f]{40}$")
WRITE_OK = {"security-events", "id-token", "attestations", "contents"}


def check(path):
    errors = []
    text = path.read_text()
    for old in ("release/prism", "-p prism-", "prism-cli", "prism_core"):
        if old in text:
            errors.append(f"former project name in use: {old}")
    doc = yaml.safe_load(text)
    # PyYAML reads the key "on" as True.
    triggers = doc.get("on", doc.get(True)) or {}
    for bad in ("pull_request_target", "workflow_run"):
        if bad in triggers:
            errors.append(f"forbidden trigger {bad}")
    top = doc.get("permissions")
    if not isinstance(top, dict) or any(v != "read" for v in top.values()):
        errors.append("top-level permissions must exist and be read-only")
    for name, job in (doc.get("jobs") or {}).items():
        if "timeout-minutes" not in job:
            errors.append(f"{name}: no timeout-minutes")
        for scope, level in (job.get("permissions") or {}).items():
            if level == "write" and scope not in WRITE_OK:
                errors.append(f"{name}: unexpected write permission {scope}")
        for i, step in enumerate(job.get("steps") or []):
            uses = step.get("uses")
            if uses and not SHA.match(uses):
                errors.append(f"{name} step {i}: not pinned to a commit SHA: {uses}")
            if uses and uses.startswith("actions/checkout@"):
                if (step.get("with") or {}).get("persist-credentials") is not False:
                    errors.append(f"{name} step {i}: checkout must set persist-credentials: false")
            if "${{" in str(step.get("run", "")):
                errors.append(f"{name} step {i}: expression interpolated into run:")
    return errors


def main():
    files = sorted((ROOT / ".github/workflows").glob("*.yml"))
    failed = False
    for f in files:
        errors = check(f)
        print(f"{'OK  ' if not errors else 'FAIL'} {f.relative_to(ROOT)}")
        for e in errors:
            print(f"     {e}")
        failed |= bool(errors)
    return 1 if failed or not files else 0


if __name__ == "__main__":
    sys.exit(main())
