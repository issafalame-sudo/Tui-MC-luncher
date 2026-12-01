#!/usr/bin/env python3
"""Opt-in verified Java installation + real Vanilla preparation/repair; never authenticates or launches Minecraft."""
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
    parser.add_argument("--legacy", action="store_true", help="also prepare the fixed legacy test fixture version 1.7.10")
    parser.add_argument("--java-fixture", action="store_true", help="compile/run a local controlled Java fixture, not Minecraft, through Rust's test-only synthetic provider")
    parser.add_argument("--binary", type=Path, default=ROOT / "target/release" / ("tui-mc.exe" if os.name == "nt" else "tui-mc"))
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    measurements = []
    with tempfile.TemporaryDirectory(prefix="prism dev3 live 世界 ", dir=os.environ.get("PRISM_BENCH_TMP")) as temporary:
        root = Path(temporary)

        def run(*command, offline=False, success=True):
            start = time.perf_counter()
            env = {**os.environ, "NO_COLOR": "1"}
            if offline:
                env.update(HTTPS_PROXY="http://127.0.0.1:1", HTTP_PROXY="http://127.0.0.1:1", ALL_PROXY="http://127.0.0.1:1", NO_PROXY="")
            stats = root / "resources.txt"
            cmd = [str(binary), "--root", str(root), "--json", *command]
            if Path("/usr/bin/time").is_file():
                cmd = ["/usr/bin/time", "-f", "%M %U %S", "-o", str(stats), *cmd]
            result = subprocess.run(cmd, capture_output=True, env=env, timeout=300)
            if (result.returncode == 0) != success:
                raise RuntimeError(f"{command}: {result.returncode}: {result.stderr.decode(errors='replace')}")
            item = {"command": list(command), "seconds": round(time.perf_counter() - start, 3), "exit": result.returncode}
            if success and stats.exists():
                rss, user, system = stats.read_text().split()
                item.update(peak_rss_kib=int(rss), user_seconds=float(user), system_seconds=float(system))
            measurements.append(item)
            if not success:
                return None
            return json.loads(result.stdout)

        version = run("version", "info", "latest-release")
        runtime = run("java", "install", "--minecraft", version["id"])
        managed = run("java", "managed")
        record = next(r for r in managed if r["requirement"]["majorVersion"] == version["javaVersion"]["majorVersion"])
        run("java", "info", record["id"])
        run("java", "install", "--minecraft", version["id"], "--offline", offline=True)
        run("java", "remove", record["id"], success=False)
        run("instance", "create", "vanilla", "--version", version["id"])
        prepared = run("instance", "prepare", "vanilla")
        if not prepared["prepared"] or prepared["launched"]:
            raise RuntimeError("invalid preparation claim")
        state_path = root / "data/instances/vanilla/.prism-installation.json"
        if state_path.exists():
            state = json.loads(state_path.read_text(encoding="utf-8"))["prepared"]
        else:
            state = json.loads((state_path.parent / ".prism-prepared.json").read_text(encoding="utf-8"))
        verified_bytes = 0
        for descriptor in state["files"] + state["native_files"]:
            path = Path(descriptor["path"])
            expected = descriptor["artifact"]
            digest = hashlib.sha1()
            with path.open("rb") as reader:
                while chunk := reader.read(65536):
                    digest.update(chunk)
            if path.stat().st_size != expected["size"] or digest.hexdigest() != expected["sha1"]:
                raise RuntimeError(f"independent prepared-file verification failed: {path}")
            verified_bytes += expected["size"]
        client = Path(state["classpath"][-1])
        client.write_bytes(b"controlled corruption in test-owned installation")
        run("instance", "prepare", "vanilla", "--offline", offline=True)
        run("launch", "vanilla", "--offline", success=False, offline=True)
        if args.legacy:
            run("instance", "create", "legacy", "--version", "1.7.10")
            legacy = run("instance", "prepare", "legacy")
            legacy_root = root / "data/instances/legacy"
            legacy_state = json.loads((legacy_root / ".prism-installation.json").read_text(encoding="utf-8"))["prepared"] if (legacy_root / ".prism-installation.json").exists() else json.loads((legacy_root / ".prism-prepared.json").read_text(encoding="utf-8"))
            if not legacy_state["native_files"] or legacy["launched"]:
                raise RuntimeError("legacy native extraction was not exercised")
        if args.java_fixture:
            javac = Path(runtime["executable"]).with_name("javac.exe" if os.name == "nt" else "javac")
            if not javac.is_file():
                raise RuntimeError("installed runtime has no javac for the opt-in fixture")
            env = {**os.environ, "PRISM_TEST_JAVA": runtime["executable"], "PRISM_TEST_JAVAC": str(javac)}
            subprocess.run(["cargo", "test", "-p", "tui-mc-core", "real_java_fixture_through_launch_builder_and_supervisor", "--locked", "--", "--ignored", "--nocapture"], cwd=ROOT, env=env, check=True, timeout=120)
        run("java", "remove", record["id"], "--yes")
        if run("java", "managed"):
            raise RuntimeError("managed runtime removal did not complete")
        print(json.dumps({"version": version["id"], "runtime": runtime, "verified_prepared_bytes": verified_bytes, "measurements": measurements, "real_authenticated_minecraft_launch": False}, indent=2))


if __name__ == "__main__":
    main()
