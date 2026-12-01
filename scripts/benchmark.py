#!/usr/bin/env python3
"""Measure warm CLI process latency/size; optional Linux GNU time peak RSS sample."""
import argparse
import json
from pathlib import Path
import platform
import statistics
import subprocess
import tempfile
import time


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binaries", nargs="+", type=Path)
    parser.add_argument("--runs", type=int, default=100)
    args = parser.parse_args()
    if args.runs < 2:
        parser.error("--runs must be at least 2")
    result = {"platform": platform.platform(), "python": platform.python_version(), "warmups": 10, "runs": args.runs, "profiles": []}
    with tempfile.TemporaryDirectory(prefix="prism-benchmark-") as temporary:
        root = Path(temporary) / "portable"
        for index, binary in enumerate(args.binaries):
            binary = binary.resolve(strict=True)
            prefix = [str(binary), "--root", str(root)]
            if index == 0:
                subprocess.run([*prefix, "config", "init"], check=True, capture_output=True, timeout=10)
                subprocess.run([*prefix, "instance", "create", "survival", "--version", "1.21.1"], check=True, capture_output=True, timeout=10)
            record = {"binary": str(binary), "size_bytes": binary.stat().st_size, "commands": {}}
            for command in [("--help",), ("instance", "list", "--json"), ("doctor",)]:
                full = [*prefix, *command]
                timings = []
                for run in range(args.runs + 10):
                    start = time.perf_counter_ns()
                    subprocess.run(full, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, check=True, timeout=10)
                    elapsed = (time.perf_counter_ns() - start) / 1_000_000
                    if run >= 10:
                        timings.append(elapsed)
                measurements = {"median_ms": round(statistics.median(timings), 3), "p95_ms": round(sorted(timings)[int(0.95 * (len(timings) - 1))], 3), "min_ms": round(min(timings), 3)}
                if platform.system() == "Linux" and Path("/usr/bin/time").is_file():
                    stats = Path(temporary) / "time.txt"
                    subprocess.run(["/usr/bin/time", "-f", "%M %U %S", "-o", str(stats), *full], stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, check=True, timeout=10)
                    rss, user, system = stats.read_text(encoding="utf-8").split()
                    measurements.update(peak_rss_kib=int(rss), user_seconds=float(user), system_seconds=float(system))
                record["commands"][" ".join(command)] = measurements
            result["profiles"].append(record)
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
