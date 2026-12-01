#!/usr/bin/env python3
"""Explicit-network paired full prefetch: same dynamic version, separate empty owned caches."""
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
    records = []
    version = None
    with tempfile.TemporaryDirectory(prefix="prism paired prefetch ", dir=os.environ.get("PRISM_BENCH_TMP")) as temporary:
        for i, binary in enumerate(args.binaries):
            binary = binary.resolve(strict=True)
            root = Path(temporary) / str(i)
            if version is None:
                metadata = subprocess.run([str(binary), "--root", str(root), "--json", "version", "info", "latest-release"], capture_output=True, check=True, timeout=120)
                version = json.loads(metadata.stdout)["id"]
            # Both commands start after the same version-info operation, with no
            # artifact files prefetched. HTTP/CDN/OS caches are not controlled.
            else:
                subprocess.run([str(binary), "--root", str(root), "version", "info", version], capture_output=True, check=True, timeout=120)
            stats = Path(temporary) / f"{i}-resources.txt"
            command = [str(binary), "--root", str(root), "--json", "version", "fetch", version, "--libraries", "--assets"]
            if Path("/usr/bin/time").is_file():
                command = ["/usr/bin/time", "-f", "%M %U %S", "-o", str(stats), *command]
            start = time.perf_counter()
            result = subprocess.run(command, capture_output=True, check=True, timeout=300, env={**os.environ, "NO_COLOR": "1"})
            seconds = time.perf_counter() - start
            report = json.loads(result.stdout)
            assert report["version"] == version and not report["installed"]
            record = {"binary": str(binary), "version": version, "seconds": round(seconds, 3), "cache_objects": report["cache_objects"], "declared_bytes": report["declared_bytes"]}
            if stats.exists():
                rss, user, system = stats.read_text().split()
                record.update(peak_rss_kib=int(rss), user_seconds=float(user), system_seconds=float(system))
            records.append(record)
    print(json.dumps({"method": "sequential same-version empty artifact caches; no cold-CDN guarantee; not installation or gameplay", "measurements": records}, indent=2))


if __name__ == "__main__":
    main()
