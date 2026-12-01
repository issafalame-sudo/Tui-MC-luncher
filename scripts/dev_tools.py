#!/usr/bin/env python3
"""Reproducible, non-privileged development tooling for TUI MC Launcher.

Installs pinned validation tools under one user-owned directory (default
$XDG_DATA_HOME/tui-mc-launcher-dev, i.e. ~/.local/share/tui-mc-launcher-dev;
an existing prism-cli-dev directory from before the rename is reused) without root,
without changing the default Rust toolchain and without editing shell profiles:

  rustfmt + clippy   private rustup toolchain (only if the active toolchain lacks them)
  cargo-audit        cargo install --locked (pinned)
  cargo-deny         cargo install --locked (pinned)
  gitleaks           official release archive, SHA-256 verified against the
                     release checksum file before extraction

Usage:
  python3 scripts/dev_tools.py check            # report what is available
  python3 scripts/dev_tools.py install          # install missing tools (network)
  source <tools dir>/env.sh                     # then run scripts/validate.py
  python3 scripts/validate.py --tools <tools dir> --require-audits

Privileged alternative (owner decision, not run by this script):
  sudo dnf install rustfmt clippy cargo-deny gitleaks   # Fedora; cargo-audit is not packaged
"""
import argparse
import hashlib
import os
import shutil
import subprocess
import sys
import tarfile
import tempfile
import urllib.request
from pathlib import Path

CARGO_AUDIT = "0.23.0"
CARGO_DENY = "0.22.2"
GITLEAKS = "8.30.1"
GITLEAKS_BASE = f"https://github.com/gitleaks/gitleaks/releases/download/v{GITLEAKS}"
RUSTUP_INIT = "https://static.rust-lang.org/rustup/dist/x86_64-unknown-linux-gnu/rustup-init"
RUSTUP_INIT_SHA = RUSTUP_INIT + ".sha256"


def default_dir() -> Path:
    data = os.environ.get("XDG_DATA_HOME") or str(Path.home() / ".local/share")
    # Before the rename the directory was "prism-cli-dev"; an existing one
    # keeps being used so installed tools are not downloaded again.
    legacy = Path(data) / "prism-cli-dev"
    return legacy if legacy.is_dir() else Path(data) / "tui-mc-launcher-dev"


def tool_path(root: Path) -> str:
    toolchain = root / "rustup/toolchains"
    extra = [str(root / "bin")]
    if toolchain.is_dir():
        extra += [str(p / "bin") for p in sorted(toolchain.iterdir()) if p.name.startswith("stable-")]
    return os.pathsep.join(extra + [os.environ.get("PATH", "")])


def version(command, env):
    try:
        out = subprocess.run(command, env=env, capture_output=True, text=True, timeout=60, check=False)
    except (OSError, subprocess.TimeoutExpired):
        return None
    return (out.stdout or out.stderr).strip().splitlines()[0] if out.returncode == 0 else None


def report(root: Path) -> dict:
    env = {**os.environ, "PATH": tool_path(root)}
    tools = {
        "rustc": ["rustc", "--version"],
        "cargo": ["cargo", "--version"],
        "rustfmt": ["cargo", "fmt", "--version"],
        "clippy": ["cargo", "clippy", "--version"],
        "cargo-audit": ["cargo", "audit", "--version"],
        "cargo-deny": ["cargo", "deny", "--version"],
        "gitleaks": ["gitleaks", "version"],
    }
    return {name: version(cmd, env) for name, cmd in tools.items()}


def fetch(url: str, dest: Path):
    if not url.startswith("https://"):
        raise SystemExit("refusing non-HTTPS download")
    with urllib.request.urlopen(url, timeout=120) as response, open(dest, "wb") as out:
        shutil.copyfileobj(response, out)


def sha256(path: Path) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def install_gitleaks(root: Path):
    name = f"gitleaks_{GITLEAKS}_linux_x64.tar.gz"
    with tempfile.TemporaryDirectory() as tmp:
        tmp = Path(tmp)
        fetch(f"{GITLEAKS_BASE}/{name}", tmp / name)
        fetch(f"{GITLEAKS_BASE}/gitleaks_{GITLEAKS}_checksums.txt", tmp / "sums")
        expected = next((l.split()[0] for l in (tmp / "sums").read_text().splitlines() if l.endswith(name)), None)
        if not expected or sha256(tmp / name) != expected:
            raise SystemExit("gitleaks archive checksum mismatch; nothing installed")
        with tarfile.open(tmp / name) as archive:
            member = archive.getmember("gitleaks")
            if not member.isfile() or member.size > 200 * 1024 * 1024:
                raise SystemExit("unexpected gitleaks archive layout")
            data = archive.extractfile(member).read()
        target = root / "bin/gitleaks"
        target.parent.mkdir(parents=True, exist_ok=True)
        part = target.with_suffix(".part")
        part.write_bytes(data)
        part.chmod(0o755)
        part.replace(target)


def install_rustup(root: Path):
    with tempfile.TemporaryDirectory() as tmp:
        tmp = Path(tmp)
        fetch(RUSTUP_INIT, tmp / "rustup-init")
        fetch(RUSTUP_INIT_SHA, tmp / "sum")
        if sha256(tmp / "rustup-init") != (tmp / "sum").read_text().split()[0]:
            raise SystemExit("rustup-init checksum mismatch; nothing installed")
        (tmp / "rustup-init").chmod(0o755)
        env = {**os.environ, "RUSTUP_HOME": str(root / "rustup"), "CARGO_HOME": str(root / "cargo")}
        subprocess.run([str(tmp / "rustup-init"), "-y", "--no-modify-path", "--profile", "minimal",
                        "--default-toolchain", "stable", "-c", "rustfmt", "-c", "clippy"], env=env, check=True)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("action", choices=["check", "install"])
    parser.add_argument("--dir", type=Path, default=default_dir())
    args = parser.parse_args()
    root = args.dir.expanduser().resolve()
    if args.action == "install":
        root.mkdir(parents=True, exist_ok=True)
        found = report(root)
        if not found["rustfmt"] or not found["clippy"]:
            print("installing private rustup toolchain with rustfmt+clippy", flush=True)
            install_rustup(root)
        for crate, pinned, key in [("cargo-audit", CARGO_AUDIT, "cargo-audit"), ("cargo-deny", CARGO_DENY, "cargo-deny")]:
            if not found[key]:
                print(f"cargo install {crate} {pinned}", flush=True)
                subprocess.run(["cargo", "install", "--locked", "--root", str(root), crate, "--version", pinned], check=True)
        if not found["gitleaks"]:
            print(f"installing verified gitleaks {GITLEAKS}", flush=True)
            install_gitleaks(root)
        env_file = root / "env.sh"
        env_file.write_text(f'# TUI MC Launcher development tools\nexport PATH="{tool_path(root).split(os.pathsep + os.environ.get("PATH", ""))[0]}:$PATH"\n')
        print(f"wrote {env_file}")
    found = report(root)
    width = max(map(len, found))
    for name, value in found.items():
        print(f"{name:<{width}}  {value or 'MISSING'}")
    return 0 if all(found.values()) else 1


if __name__ == "__main__":
    sys.exit(main())
