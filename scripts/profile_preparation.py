#!/usr/bin/env python3
"""Linux phase/RSS sampling of an explicitly owned portable fixture, never owner instances."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import threading
import time


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("binary", type=Path)
    p.add_argument("--root", required=True, type=Path)
    p.add_argument("--setup-network", action="store_true")
    p.add_argument("--runs", type=int, default=1, help="repeat the offline profile and report median/min/max")
    args = p.parse_args()
    binary = args.binary.resolve(strict=True)
    root = args.root.resolve()
    marker = root / ".prism-profile-owned"
    if args.setup_network:
        root.mkdir(exist_ok=False, parents=True)
        marker.write_text("dev5-isolated-profiler\n")
    if not marker.is_file() or marker.read_text() != "dev5-isolated-profiler\n":
        p.error("requires a new --setup-network root or an existing profiler-owned root")
    prefix = [str(binary), "--root", str(root)]
    if args.setup_network:
        metadata = json.loads(subprocess.check_output([*prefix, "--json", "version", "info", "latest-release"], timeout=120))
        subprocess.run([*prefix, "instance", "create", "fixture", "--version", metadata["id"]], check=True, capture_output=True, timeout=30)
        for _ in range(2):
            subprocess.run([*prefix, "--quiet", "instance", "prepare", "fixture"], check=True, capture_output=True, timeout=300)
    runs = [profile(prefix) for _ in range(max(1, args.runs))]
    peaks = sorted(r["peak_hwm_kib"] for r in runs if r["peak_hwm_kib"] is not None)
    seconds = sorted(r["seconds"] for r in runs)
    summary = {
        "binary": str(binary),
        "method": "2ms /proc RSS/HWM samples attributed to most recent stderr phase; not allocator stack attribution",
        "runs": len(runs),
        "peak_hwm_kib": {"median": peaks[len(peaks) // 2], "min": peaks[0], "max": peaks[-1]} if peaks else None,
        "seconds": {"median": seconds[len(seconds) // 2], "min": seconds[0], "max": seconds[-1]},
        "detail": runs if args.runs == 1 else [{k: v for k, v in r.items() if k != "samples"} for r in runs],
    }
    print(json.dumps(summary, indent=2))


def profile(prefix):
    samples = []
    phase = ["startup"]
    phases = []
    start = time.perf_counter()
    child = subprocess.Popen([*prefix, "--progress", "instance", "prepare", "fixture", "--offline"], stdout=subprocess.PIPE, stderr=subprocess.PIPE, env={**os.environ, "NO_COLOR": "1", "HTTPS_PROXY": "http://127.0.0.1:1", "NO_PROXY": ""})

    def read_progress():
        for line in child.stderr:
            text = line.decode(errors="replace").strip()
            name = text.split(":", 1)[0]
            if name != phase[0]:
                phase[0] = name
                phases.append({"seconds": round(time.perf_counter() - start, 4), "phase": name})

    thread = threading.Thread(target=read_progress)
    thread.start()
    while child.poll() is None:
        try:
            fields = dict(line.split(":", 1) for line in Path(f"/proc/{child.pid}/status").read_text().splitlines() if ":" in line)
            samples.append({"seconds": round(time.perf_counter() - start, 4), "phase": phase[0], "rss_kib": int(fields.get("VmRSS", "0 kB").split()[0]), "hwm_kib": int(fields.get("VmHWM", "0 kB").split()[0])})
        except (FileNotFoundError, ProcessLookupError, ValueError):
            pass
        time.sleep(0.002)
    stdout = child.stdout.read()
    thread.join()
    if child.wait():
        raise RuntimeError(f"profiled preparation failed: {child.returncode}, {stdout!r}")
    maxima = {}
    for s in samples:
        maxima[s["phase"]] = max(maxima.get(s["phase"], 0), s["rss_kib"])
    # A process can exit before the first 2 ms sample; report that explicitly
    # instead of crashing on max() of an empty sequence.
    return {
        "seconds": round(time.perf_counter() - start, 3),
        "peak_hwm_kib": max((s["hwm_kib"] for s in samples), default=None),
        "sample_count": len(samples),
        "phase_rss_max_kib": maxima,
        "phase_events": phases,
        "samples": samples,
    }


if __name__ == "__main__":
    main()
