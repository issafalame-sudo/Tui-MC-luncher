#!/usr/bin/env python3
"""Time dev.6 content workloads with ms resolution and per-run peak RSS.

Each case is `label=<prism arguments>` run against `--root ROOT`. Network
cases depend on Modrinth latency and are reported as such. Example:
  scripts/bench_content.py target/release/tui-mc --root R --runs 5 \
    "search=mod search sodium --limit 10" "plan=mod install iris --instance m6 --dry-run"
"""
import argparse
import json
import shlex
import statistics
import subprocess
import tempfile
import time
from pathlib import Path


def run_once(argv):
    # Peak RSS comes from GNU time: wait4() rusage of a child forked from
    # Python includes the pre-exec copy of the interpreter (~18 MiB).
    with tempfile.NamedTemporaryFile("r") as rss:
        start = time.perf_counter()
        done = subprocess.run(["/usr/bin/time", "-f", "%M", "-o", rss.name, *argv], stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        elapsed = time.perf_counter() - start
        if done.returncode not in (0, 3):
            raise RuntimeError(f"{argv}: exit {done.returncode}: {done.stderr[-400:]!r}")
        return elapsed * 1000, int(rss.read().strip().splitlines()[-1])


def main() -> None:
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("binary", type=Path)
    p.add_argument("--root", required=True, type=Path)
    p.add_argument("--runs", type=int, default=5)
    p.add_argument("cases", nargs="+")
    args = p.parse_args()
    binary = str(args.binary.resolve(strict=True))
    results = {}
    for case in args.cases:
        label, _, command = case.partition("=")
        argv = [binary, "--root", str(args.root), *shlex.split(command)]
        run_once(argv)  # warm the page cache
        samples = [run_once(argv) for _ in range(args.runs)]
        ms = [s[0] for s in samples]
        results[label] = {
            "command": command,
            "runs": args.runs,
            "median_ms": round(statistics.median(ms), 1),
            "min_ms": round(min(ms), 1),
            "max_ms": round(max(ms), 1),
            "peak_rss_kib": max(s[1] for s in samples),
        }
    print(json.dumps({"binary": binary, "results": results}, indent=2))


if __name__ == "__main__":
    main()
