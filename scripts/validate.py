#!/usr/bin/env python3
"""Run the delivery gates. Missing security tools are explicit, never reported passed."""
import argparse
import os
import shutil
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--require-audits", action="store_true", help="fail if cargo-audit or cargo-deny is absent")
    parser.add_argument("--tools", type=Path, help="development tools directory (scripts/dev_tools.py install)")
    args = parser.parse_args()
    if args.tools:
        tools = args.tools.expanduser().resolve()
        toolchains = sorted((tools / "rustup/toolchains").glob("stable-*/bin"))
        os.environ["PATH"] = os.pathsep.join([str(tools / "bin"), *map(str, toolchains), os.environ.get("PATH", "")])
    commands = []
    # Private-repository checks (they need the specification file): skipped,
    # and said so, where it is absent (the public snapshot).
    if (ROOT / "scripts/sync_features.py").exists() and (ROOT / "AGENTS.md").exists():
        commands.append(["python3", "scripts/sync_features.py", "--check"])
    else:
        print("NOT RUN: feature-registry check (private specification not present)", flush=True)
    if any((ROOT / "tests").glob("*.py")):
        commands.append(["python3", "-m", "unittest", "discover", "-s", "tests", "-v"])
    commands += [
        ["python3", "scripts/check_workflows.py"],
        ["python3", "scripts/check_docs.py", *(["--private"] if (ROOT / "AGENTS.md").exists() else [])],
        ["cargo", "fmt", "--all"],
        ["cargo", "fmt", "--all", "--", "--check"],
        ["cargo", "check", "--workspace", "--all-targets", "--all-features", "--locked"],
        ["cargo", "clippy", "--workspace", "--all-targets", "--all-features", "--locked", "--", "-D", "warnings"],
        ["cargo", "test", "--workspace", "--all-features", "--locked"],
        ["cargo", "test", "--workspace", "--no-default-features", "--locked"],
        ["cargo", "clippy", "--workspace", "--all-targets", "--no-default-features", "--locked", "--", "-D", "warnings"],
    ]
    for tool, command in [("cargo-audit", ["cargo", "audit"]), ("cargo-deny", ["cargo", "deny", "check"])]:
        if shutil.which(tool):
            commands.append(command)
        elif args.require_audits:
            print(f"BLOCKED: {tool} is not installed", flush=True)
            return 1
        else:
            print(f"NOT RUN: {tool} is not installed", flush=True)
    if shutil.which("gitleaks"):
        commands.append(["python3", "scripts/scan_secrets.py"])
    else:
        print("NOT RUN: gitleaks is not installed", flush=True)
    commands.extend([
        ["cargo", "build", "--workspace", "--release", "--locked"],
        ["cargo", "build", "--workspace", "--profile", "release-size", "--locked"],
        # CLI-only build without Ratatui/Crossterm, in its own target dir.
        ["env", "CARGO_TARGET_DIR=target/cli-only", "cargo", "build", "--workspace", "--release", "--no-default-features", "--locked"],
        ["python3", "scripts/smoke.py"],
        ["env", "PRISM_SMOKE_BIN=target/cli-only/release/tui-mc", "python3", "scripts/smoke.py"],
        ["python3", "scripts/tui_pty.py", "target/release/tui-mc"],
        # install.sh / uninstall.sh scenarios (isolated prefixes, simulated
        # platforms; no network, no source build: see TESTING.md for those).
        ["python3", "scripts/test_install.py", "--binary", "target/release/tui-mc"],
    ])
    if os.environ.get("PRISM_PTY_ROOT") and os.environ.get("PRISM_PTY_INSTANCE"):
        commands.append(["python3", "scripts/progress_pty.py", "target/release/tui-mc", "--root", os.environ["PRISM_PTY_ROOT"], "--instance", os.environ["PRISM_PTY_INSTANCE"]])
    else:
        print("NOT RUN: PTY progress checks (set PRISM_PTY_ROOT and PRISM_PTY_INSTANCE to a prepared isolated root)", flush=True)
    for command in commands:
        print("+ " + " ".join(command), flush=True)
        result = subprocess.run(command, cwd=ROOT, check=False)
        if result.returncode:
            return result.returncode
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
