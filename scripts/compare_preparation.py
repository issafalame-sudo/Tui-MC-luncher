#!/usr/bin/env python3
"""Opt-in paired Vanilla preparation/repair/disk measurement in separate temporary roots."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--network", required=True, action="store_true")
    parser.add_argument("binaries", nargs="+", type=Path)
    args = parser.parse_args()
    reports = []
    version = None
    with tempfile.TemporaryDirectory(prefix="prism paired prepare ", dir=os.environ.get("PRISM_BENCH_TMP")) as temporary:
        for i, binary in enumerate(args.binaries):
            binary = binary.resolve(strict=True)
            root = Path(temporary) / str(i)
            measurements = []

            def run(*command, offline=False):
                env = {**os.environ, "NO_COLOR": "1"}
                if offline:
                    env.update(HTTPS_PROXY="http://127.0.0.1:1", HTTP_PROXY="http://127.0.0.1:1", ALL_PROXY="http://127.0.0.1:1", NO_PROXY="")
                stats = Path(temporary) / "stats"
                cmd = ["/usr/bin/time", "-f", "%M %U %S", "-o", str(stats), str(binary), "--root", str(root), "--json", *command]
                start = time.perf_counter()
                result = subprocess.run(cmd, env=env, capture_output=True, check=True, timeout=300)
                rss, user, system = stats.read_text().split()
                measurements.append({"command": command, "seconds": round(time.perf_counter() - start, 3), "peak_rss_kib": int(rss), "user_seconds": float(user), "system_seconds": float(system)})
                return json.loads(result.stdout)

            metadata = run("version", "info", version or "latest-release")
            version = metadata["id"]
            run("instance", "create", "fixture", "--version", version)
            run("instance", "prepare", "fixture")
            files = [p for p in root.rglob("*") if p.is_file()]
            disk = {"logical_bytes": sum(p.stat().st_size for p in files), "allocated_bytes": sum(p.stat().st_blocks * 512 for p in files), "files": len(files)}
            state_root = root / "data/instances/fixture"
            pointer = state_root / ".prism-installation.json"
            prepared = json.loads(pointer.read_text())["prepared"] if pointer.exists() else json.loads((state_root / ".prism-prepared.json").read_text())
            Path(prepared["classpath"][-1]).write_bytes(b"controlled test-owned corruption")
            run("instance", "prepare", "fixture", "--offline", offline=True)
            run("instance", "prepare", "fixture", "--offline", offline=True)
            reports.append({"binary": str(binary), "version": version, "prepared_disk": disk, "measurements": measurements})
    print(json.dumps({"method": "sequential separate roots, identical version; warm OS/CDN uncontrolled; offline repair then verified reuse; no gameplay", "reports": reports}, indent=2))


if __name__ == "__main__":
    main()
