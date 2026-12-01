#!/usr/bin/env python3
"""Opt-in real Mojang/client/Java checks. Downloads one client into owned temporary storage."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import time
import urllib.request

ROOT = Path(__file__).resolve().parents[1]


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--network", required=True, action="store_true", help="explicitly allow official-service access and one client download")
    parser.add_argument("--binary", type=Path, default=ROOT / "target/release" / ("tui-mc.exe" if os.name == "nt" else "tui-mc"))
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    java = shutil.which("java")
    if not java:
        parser.error("real Java checks require an installed java on PATH")
    with tempfile.TemporaryDirectory(prefix="prism live 世界 ") as temporary:
        root = Path(temporary)
        timings = []

        def run(*command):
            start = time.perf_counter()
            result = subprocess.run([str(binary), "--root", str(root), "--json", *command], capture_output=True, timeout=180)
            if result.returncode:
                raise RuntimeError(f"{command}: exit {result.returncode}: {result.stderr.decode(errors='replace')}")
            timings.append({"command": list(command), "elapsed_seconds": round(time.perf_counter() - start, 3)})
            return json.loads(result.stdout)

        versions = run("version", "list", "--kind", "release", "--limit", "3")
        metadata = run("version", "info", "latest-release")
        offline = run("version", "info", "latest-release", "--offline")
        if metadata["id"] != offline["id"]:
            raise RuntimeError("offline metadata identity mismatch")
        index = json.loads((root / "cache/metadata/version-index.json").read_text(encoding="utf-8"))
        entry = next(v for v in index["versions"] if v["id"] == metadata["id"])
        metadata_path = root / "cache/objects/sha1" / entry["sha1"][:2] / entry["sha1"]
        if hashlib.sha1(metadata_path.read_bytes()).hexdigest() != entry["sha1"]:
            raise RuntimeError("cached official metadata SHA-1 mismatch")
        runtime = run("java", "test", java)
        inventory = run("java", "list")
        selected = run("java", "resolve", "--minecraft", "latest-release", "--offline")
        if not any(j["executable"] == runtime["executable"] for j in inventory["runtimes"]):
            raise RuntimeError("Java probe absent from inventory")
        if selected["major_version"] != metadata["javaVersion"]["majorVersion"]:
            raise RuntimeError("selected Java does not match declared Minecraft requirement")
        artifact = metadata["downloads"]["client"]
        request = urllib.request.Request(artifact["url"], headers={"Range": "bytes=0-4095", "Accept-Encoding": "identity"})
        with urllib.request.urlopen(request, timeout=30) as response:
            prefix = response.read(4096)
            prefix_status = response.status
        path = root / "cache/objects/sha1" / artifact["sha1"][:2] / artifact["sha1"]
        path.parent.mkdir(parents=True, exist_ok=True)
        path.with_suffix(".part").write_bytes(prefix)
        fetched = run("version", "fetch", "latest-release")
        if fetched["installed"] or path.stat().st_size != artifact["size"]:
            raise RuntimeError("unexpected installation claim or incorrect client size")
        digest = hashlib.sha1()
        with path.open("rb") as reader:
            while chunk := reader.read(65536):
                digest.update(chunk)
        if digest.hexdigest() != artifact["sha1"] or path.with_suffix(".part").exists():
            raise RuntimeError("client integrity/publication check failed")
        reused = run("version", "fetch", "latest-release")
        if reused["last_transfer"] is not None:
            raise RuntimeError("already-verified content was transferred again")
        print(json.dumps({"checks_passed": 8, "versions": [v["id"] for v in versions], "java": runtime, "client_bytes": artifact["size"], "prefix_http_status": prefix_status, "transfer": fetched["last_transfer"], "timings_seconds": timings, "game_launch_tested": False}, indent=2))


if __name__ == "__main__":
    main()
