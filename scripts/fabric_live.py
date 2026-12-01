#!/usr/bin/env python3
"""Opt-in official Fabric preparation/repair/rollback. Never authenticates or launches a game."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--network", required=True, action="store_true")
    parser.add_argument("--binary", type=Path, default=ROOT / "target/release/tui-mc")
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    measurements = []
    with tempfile.TemporaryDirectory(prefix="prism Fabric live 世界 ", dir=os.environ.get("PRISM_BENCH_TMP")) as tmp:
        root = Path(tmp)

        def run(*command, success=True, offline=False):
            env = {**os.environ, "NO_COLOR": "1"}
            if offline:
                env.update(HTTPS_PROXY="http://127.0.0.1:1", HTTP_PROXY="http://127.0.0.1:1", ALL_PROXY="http://127.0.0.1:1", NO_PROXY="")
            stats = root / "resources.txt"
            cmd = [str(binary), "--root", str(root), "--json", *command]
            if Path("/usr/bin/time").exists():
                cmd = ["/usr/bin/time", "-f", "%M %U %S", "-o", str(stats), *cmd]
            start = time.perf_counter()
            p = subprocess.run(cmd, env=env, capture_output=True, timeout=300)
            if (p.returncode == 0) != success:
                raise RuntimeError((command, p.returncode, p.stdout.decode(errors="replace"), p.stderr.decode(errors="replace")))
            item = {"command": command, "seconds": round(time.perf_counter() - start, 3), "exit": p.returncode}
            if p.returncode == 0 and stats.exists():
                rss, user, system = stats.read_text().split()
                item.update(peak_rss_kib=int(rss), user_seconds=float(user), system_seconds=float(system))
            measurements.append(item)
            return json.loads(p.stdout) if p.stdout else None

        latest = run("version", "info", "latest-release")["id"]
        for id_, minecraft in [("current", latest), ("older", "1.20.1")]:
            versions = run("fabric", "versions", "--minecraft", minecraft, "--limit", "5")
            stable = next(v["version"] for v in versions if v["stable"])
            run("instance", "create", id_, "--version", minecraft)
            run("instance", "prepare", id_)
            run("fabric", "install", id_)
            state_path = root / "data/instances" / id_ / ".prism-installation.json"
            state = json.loads(state_path.read_text())
            assert state["loader"]["version"] == stable
            assert state["prepared"]["metadata"]["mainClass"].startswith("net.fabricmc.loader.")
            assert not (root / "data/instances" / id_ / "minecraft/mods").exists(), "Fabric API was silently installed"
            info = run("instance", "verify", id_, offline=True)
            assert info["installation_status"] == "verified_content" and info["loader"].startswith("fabric ")
            # Independent streamed file verification (unique physical paths).
            seen = set()
            for f in state["prepared"]["files"] + state["prepared"]["native_files"]:
                if f["path"] in seen:
                    continue
                seen.add(f["path"])
                with open(f["path"], "rb") as source:
                    digest = hashlib.file_digest(source, "sha1").hexdigest()
                assert digest == f["artifact"]["sha1"]
            loader = next(f for f in state["prepared"]["files"] if "fabric-loader" in f["path"])
            Path(loader["path"]).write_bytes(b"test-owned controlled corruption")
            damaged = run("instance", "verify", id_, success=False, offline=True)
            assert damaged["installation_status"] == "repair_required"
            run("instance", "prepare", id_, "--offline", offline=True)
            run("instance", "verify", id_, offline=True)
            world = root / "data/instances" / id_ / "minecraft/user-preserved.txt"
            world.write_text("test-owned user data")
            run("fabric", "remove", id_, "--yes", "--offline", offline=True)
            assert run("instance", "info", id_)["loader"] is None
            run("fabric", "rollback", id_, "--yes", offline=True)
            assert run("instance", "verify", id_)["loader"].startswith("fabric ")
            assert world.read_text() == "test-owned user data"
            # Explicit experimental selection followed by stable upgrade.
            alternate = next((v["version"] for v in versions if v["version"] != stable), None)
            if alternate:
                run("fabric", "install", id_, "--loader-version", alternate)
                run("fabric", "install", id_)
                assert run("instance", "verify", id_)["loader"] == f"fabric {stable}"
            run("launch", id_, success=False)
        disk_bytes = sum(p.stat().st_size for p in root.rglob("*") if p.is_file())
        print(json.dumps({"latest_minecraft": latest, "older_fixture": "1.20.1", "disk_logical_bytes": disk_bytes, "measurements": measurements, "minecraft_or_fabric_gameplay_tested": False}, indent=2))


if __name__ == "__main__":
    main()
