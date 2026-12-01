# Benchmarks — preserved Phase 0 baseline and current measurements

Measured 2026-11-29 on Fedora 44, x86_64, Linux `7.3.5-200.fc44.x86_64`, glibc 2.43, official Rust 1.100.1, Python 3.14.10. Historical sections preserve earlier baselines; the final dev.4 section measures current progress/Fabric/account infrastructure. None establishes authenticated gameplay/FPS performance.

## 0.1.0-dev.13 (measured 2026-12-01)

**Setup:**
- **Baseline:** dev.12, rebuilt from `git archive v0.1.0-dev.12` with the same toolchain (Fedora Rust 1.100.0). Its sizes match the dev.12 record exactly.
- **Machine:** the same Fedora 44 machine, idle.

**Pairing:**
- CLI timings come from `scripts/benchmark.py`: 100 runs plus 10 warm-ups, run twice in alternating order.
- TUI figures come from each tree's own `scripts/tui_pty.py`, run twice per version, alternating.

| Measure | dev.12 | dev.13 |
|---|---|---|
| Full binary (system toolchain) | 15,093,768 | 15,306,648 (+212,880, **+1.4 %**) |
| Size-optimized (`release-size`) | 10,966,992 | 11,101,760 (+1.2 %) |
| CLI-only | 11,731,296 | 11,870,560 (+1.2 %) |
| CLI medians, `--help` / `instance list --json` / `doctor` | 1.88, 1.73 / 1.67, 2.38 / 1.92, 1.58 ms | 1.85, 2.29 / 1.83, 1.75 / 1.88, 2.17 ms (overlapping; the run-to-run spread is about ±0.4 ms) |
| TUI first usable frame, medians | 5.4 / 5.7 ms | 5.6 / 5.0 ms |
| TUI input to render, medians | 0.85 / 0.78 ms | 0.86 / 0.83 ms |
| TUI idle RSS | 12,820 / 12,604 KiB | 12,768 / 12,300 KiB |
| TUI RSS after navigation | 16,068 / 15,868 KiB | 16,184 / 15,776 KiB |
| Idle CPU (3 s) | 0.0 % | 0.0 % |
| `tui-mc doctor report` on the scratch root (21 instances, 20 runs) | — | 0.10 s average, peak RSS 10.6 MiB |

**Release archive** (`scripts/package_release.py`):
- **Toolchain:** official Rust 1.100.1, with the home directory remapped.
- **Binary:** 15,314,904 bytes.
- **Archive:** `.tar.gz`, 6,631,892 bytes.
- **Requirement:** glibc 2.34.

**Findings:**
- **No measurable regression in time or memory.** The size growth comes from the report service, the bug-report screen, the localized task titles and the fuzz entry points, which are compiled into `tui-mc-core` but tiny.
- **CLI startup medians** move by more than the version difference between two runs of the *same* binary, so only "no measurable change" can be claimed.

## Method

```sh
cargo build --workspace --release --locked
cargo build --workspace --profile release-size --locked
python3 scripts/benchmark.py target/release/tui-mc target/release-size/tui-mc --runs 100
```

Each command starts and exits a real process, with stdout discarded, in a temporary portable root containing one configuration and one instance record. Ten warmups then 100 sequential samples; elapsed time includes Python process launch/wait, command work and teardown. The cache is warm; no network/game downloads, cold disk cache, concurrent workloads or large stores are evaluated. Profile order is fixed, not randomized; small latency differences should not be treated as statistically meaningful. P95 uses the sorted 95th-percentile sample index.

Linux peak RSS is one separate GNU `/usr/bin/time` sample per command; it is **not** idle RAM. CPU time has only GNU time's displayed precision; values rounded to 0.00 seconds do **not** establish zero CPU usage. Short commands have no idle state; production supervisor idle metrics and TUI startup are not measured. The initial milestone had no previous release; paired preserved-binary comparisons are documented below.

## Initial comparison (before the final JSON broken-pipe fix)

Both profiles: thin LTO, one codegen unit, stripped symbols, unwind panic behavior retained.

| Profile | Binary bytes | Command | Median ms | P95 ms | Peak RSS KiB |
|---|---:|---|---:|---:|---:|
| release (`opt-level=3`) | 1,223,712 | `--help` | 0.431 | 0.611 | 2,728 |
| release | 1,223,712 | `instance list --json` | 0.510 | 0.612 | 2,956 |
| release | 1,223,712 | `doctor` | 0.476 | 0.582 | 3,052 |
| release-size (`opt-level=s`) | 1,080,696 | `--help` | 0.449 | 0.545 | 2,648 |
| release-size | 1,080,696 | `instance list --json` | 0.521 | 0.579 | 2,856 |
| release-size | 1,080,696 | `doctor` | 0.491 | 0.665 | 2,828 |

GNU time reported user/system time `0.00/0.00` seconds for each single sample (below measurement precision). `s` saved 143,016 bytes (~11.7%); both candidates are far below the indicative 20 MB goal at this early scope. Keep `opt-level=3` as the provisional default: this tiny workload does not justify optimizing the future launch/download engine for size. Re-evaluate as features/dependencies grow; no universal or final profile choice is claimed.

The final-code measurement and binary size are recorded in a maintainers' development report; do not assume the preliminary table above describes later edits.

## Final-code measurement

After the broken-pipe fix, both profiles were rebuilt and the same 100-run measurement repeated:

| Profile | Binary bytes | Command | Median ms | P95 ms | Peak RSS KiB |
|---|---:|---|---:|---:|---:|
| release (`opt-level=3`) | 1,223,688 | `--help` | 0.460 | 0.538 | 2,824 |
| release | 1,223,688 | `instance list --json` | 0.976 | 1.355 | 2,948 |
| release | 1,223,688 | `doctor` | 0.897 | 1.828 | 2,952 |
| release-size (`opt-level=s`) | 1,080,288 | `--help` | 1.023 | 1.618 | 2,704 |
| release-size | 1,080,288 | `instance list --json` | 1.622 | 2.138 | 2,928 |
| release-size | 1,080,288 | `doctor` | 1.093 | 1.784 | 2,868 |

CPU times again rounded to `0.00/0.00` seconds in the single GNU time samples. Timing variability within this session is substantial relative to sub-millisecond commands; these runs do not isolate a code regression or establish stable differences between profiles. No regression claim is made without a controlled comparable baseline. Final release size is ~1.17 MiB; peak RSS samples are below 3 MiB, not an idle-memory measurement.

## 0.1.0-dev.2 pre-signal comparison — historical intermediate build

The original dev.1 executable was preserved outside the repository before changes. Same environment and harness, 100 samples after 10 warmups, one record created by the old executable so both versions read the identical compatible store. The harness now has a subprocess timeout; old/new binaries use the same updated harness. Fixed profile order and shared-host scheduling remain limitations, so relative sub-millisecond differences are not definitive causal attribution. This intermediate measurement predates the final signal-handling patch; final-code results follow below.

| Binary | Bytes | Command | Median ms | P95 ms | Peak RSS KiB |
|---|---:|---|---:|---:|---:|
| preserved dev.1 | 1,223,688 | `--help` | 0.459 | 0.647 | 2,564 |
| preserved dev.1 | 1,223,688 | `instance list --json` | 1.121 | 2.277 | 2,920 |
| preserved dev.1 | 1,223,688 | `doctor` | 1.237 | 2.133 | 2,912 |
| dev.2 release (`3`) | 4,686,264 | `--help` | 1.458 | 2.411 | 3,476 |
| dev.2 release | 4,686,264 | `instance list --json` | 1.436 | 2.270 | 4,148 |
| dev.2 release | 4,686,264 | `doctor` | 1.188 | 1.830 | 4,116 |
| dev.2 release-size (`s`) | 3,882,640 | `--help` | 1.725 | 2.525 | 3,408 |
| dev.2 release-size | 3,882,640 | `instance list --json` | 1.652 | 2.907 | 4,008 |
| dev.2 release-size | 3,882,640 | `doctor` | 1.147 | 1.880 | 4,132 |

**Observed regressions:** release size increased by 3,462,576 bytes (+283%) for HTTP/TLS/async/hash/Java functionality; sampled short-command RSS increased by about 0.9–1.2 MiB. Help median was about 1.0 ms slower and listing about 0.3 ms slower in this paired run, while doctor was slightly faster. Do not hide these changes or claim no regression. Absolute observed startup remains well below the indicative 100 ms goal at the current incomplete scope. The current release is ~4.47 MiB, still below the provisional 20 MB target. The `s` candidate saves ~17.1% binary size but does not consistently improve timings; retain `3` provisionally and re-evaluate as the engine grows. No stability/diagnostic capability was removed to reduce size.

GNU time short-command user/system samples again rounded to 0.00 seconds, below useful precision. No idle RAM/CPU or TUI startup measurement exists because no persistent UI exists. No FPS claims are made.

### Real network workload (not a synthetic FPS/idle benchmark)

An isolated current-release prefetch of client + host libraries + full asset set verified **5,216 unique cache objects / 612,742,368 declared bytes** in **13.418 s**. GNU time: **16,004 KiB peak RSS**, **3.00 s user**, **3.12 s system CPU**. End-to-end throughput including metadata/network/hash/file publication was about **45.7 MB/s** (decimal), not a universal line-rate promise. Data was streamed and removed with the test-owned temporary directory, never committed/distributed.

A separate real client-only test resumed a **41,483,720-byte** object from a **4,096-byte** partial prefix, independently checked size/SHA-1, and completed in **0.439 s**; subsequent verified cache reuse command took **0.101 s**, including refreshing the version index. A client + library prefetch verified **67 objects / 124,876,032 bytes** in **1.106 s**. These network timings depend heavily on the CDN/network cache and are single runs, not repeatable latency guarantees. They validate real behavior, not Minecraft launch compatibility.

## Final 0.1.0-dev.2 — after signal handling and full revalidation

Both profiles were rebuilt and the identical 100-sample/10-warmup baseline comparison was rerun after the final production patch. Previous intermediate measurements above remain history, not the final binary's size or performance. The old binary's help median also changed substantially between runs, illustrating shared-host scheduling noise.

| Binary | Bytes | Command | Median ms | P95 ms | Peak RSS KiB |
|---|---:|---|---:|---:|---:|
| preserved dev.1 | 1,223,688 | `--help` | 1.508 | 2.547 | 2,700 |
| preserved dev.1 | 1,223,688 | `instance list --json` | 1.373 | 2.105 | 2,940 |
| preserved dev.1 | 1,223,688 | `doctor` | 1.302 | 2.465 | 3,192 |
| final dev.2 release (`3`) | 4,690,088 | `--help` | 1.867 | 2.656 | 3,508 |
| final dev.2 release | 4,690,088 | `instance list --json` | 2.228 | 3.261 | 4,048 |
| final dev.2 release | 4,690,088 | `doctor` | 1.309 | 2.222 | 4,008 |
| final dev.2 release-size (`s`) | 3,886,016 | `--help` | 1.516 | 2.349 | 3,688 |
| final dev.2 release-size | 3,886,016 | `instance list --json` | 1.306 | 2.181 | 4,124 |
| final dev.2 release-size | 3,886,016 | `doctor` | 1.611 | 2.915 | 4,008 |

Final release size: **4,690,088 bytes (~4.47 MiB)**, **+3,466,400 bytes (+283%)** from the original baseline. The size candidate is **3,886,016 bytes (~3.71 MiB)**, about **17.1% smaller**. Help/list medians increased by **0.359/0.855 ms** in this final paired run; doctor was nearly unchanged. Release peak-RSS samples rose by approximately **0.8–1.1 MiB**. These are observed costs, not hidden regressions; timings do not isolate causation on a shared host. Retain opt-level=3 provisionally: size-oriented code is not consistently faster across commands/runs. Short-command CPU values still round to 0.00 seconds; idle CPU/RAM/TUI metrics remain unmeasured.

Final-code full live client/library/asset prefetch again verified **5,216 objects / 612,742,368 bytes**: **14.247 s**, **18,804 KiB peak RSS**, **3.15 s user + 3.26 s system CPU**, about **43.0 MB/s** end-to-end. No game was installed/launched. Final live resume/cache checks took **0.473/0.094 s** respectively, with actual **resumed_from=4096**. Single-run network/cache timings are not general speed guarantees. Actual release SIGINT/SIGTERM/SIGHUP smoke checks also passed; no Java probe child remained.

## Final 0.1.0-dev.3 — paired preserved binaries and profile comparison

Same host/toolchain and updated `scripts/benchmark.py`, 10 warmups + 100 samples per
command, identical portable store created by preserved dev.1, sequential fixed order.
Production source was frozen before rebuilding both profiles and measuring this table.
Earlier measurements remain historical; sub-millisecond variation is substantial.

| Binary | Bytes | Command | Median ms | P95 ms | Peak RSS KiB |
|---|---:|---|---:|---:|---:|
| preserved dev.1 | 1,223,688 | `--help` | 0.596 | 1.459 | 2,832 |
| preserved dev.1 | 1,223,688 | `instance list --json` | 0.588 | 1.276 | 2,924 |
| preserved dev.1 | 1,223,688 | `doctor` | 0.615 | 1.572 | 3,132 |
| preserved dev.2 | 4,690,088 | `--help` | 1.671 | 2.449 | 3,392 |
| preserved dev.2 | 4,690,088 | `instance list --json` | 1.384 | 3.206 | 3,972 |
| preserved dev.2 | 4,690,088 | `doctor` | 0.677 | 0.816 | 4,008 |
| dev.3 release (`3`) | 6,752,648 | `--help` | 0.719 | 0.975 | 3,972 |
| dev.3 release | 6,752,648 | `instance list --json` | 0.786 | 1.522 | 5,188 |
| dev.3 release | 6,752,648 | `doctor` | 0.803 | 1.604 | 5,052 |
| dev.3 release-size (`s`) | 5,577,696 | `--help` | 0.855 | 2.701 | 4,240 |
| dev.3 release-size | 5,577,696 | `instance list --json` | 0.970 | 1.840 | 5,148 |
| dev.3 release-size | 5,577,696 | `doctor` | 1.368 | 2.504 | 5,076 |

**Costs/regression investigation:** release grew **2,062,560 bytes (+44.0%)** vs dev.2
to **6.44 MiB**. Minimal-feature ZIP/deflate, regex rules/redaction and runtime/layout/
process/CLI implementations add real code and read-only pages; direct dependencies
and duplicate trees were reviewed rather than suppressed. Short-command RSS in this
paired run rose **580–1,216 KiB**; vs the supplied historical 3,508–4,048 KiB baseline,
the current range is **3,972–5,188 KiB**. This is an acknowledged memory/size increase,
not hidden by claiming that all startup metrics improved. Historical supplied medians
were 1.867/2.228/1.309 ms; this run's 0.719/0.786/0.803 ms remain well below the 100 ms
indicative target but do not prove a code-caused speedup on a shared host.

The size profile saves **1,174,952 bytes (17.4%)** but was slower across these three
final medians and did not improve RSS consistently. Retain opt-level=3 provisionally;
neither safety nor diagnostics were removed to save size. GNU time CPU samples for
these short commands all round to **0.00/0.00 s**: below useful precision, **not** proof
of zero CPU. No persistent production UI exists; idle RAM/CPU/TUI startup are unmeasured.

### Comparable prefetch, distinct from installation/JVM probes

```sh
python3 scripts/compare_prefetch.py --network /path/to/preserved-dev2 target/release/tui-mc
```

Both commands dynamically selected the same official **26.3** metadata and used separate
empty artifact caches, preceded by equivalent version-info resolution. Each verified
**5,216 objects / 612,742,368 declared bytes**, same scope as dev.2 (not preparation).

| Binary | Wall s | Peak RSS KiB | User s | System s |
|---|---:|---:|---:|---:|
| preserved dev.2 | 11.626 | 18,320 | 1.94 | 1.98 |
| dev.3 | 12.687 | 17,992 | 2.18 | 2.14 |

Observed wall time **+1.061 s (+9.1%)**; RSS **−328 KiB**, and **−812 KiB** versus
the supplied historical 18,804 KiB baseline. This single sequential CDN/network/filesystem
run is not a stable throughput comparison; report the slower sample rather than assert
no regression. New eager URL policy checks and heap-backed bounded verification buffers
were reviewed; host rule detection was hoisted out of the library loop to avoid repeated
kernel-file reads. No additional whole-artifact buffering or unbounded queue was introduced.
There is not enough controlled evidence to attribute the wall delta to a specific change.

### Final official preparation/runtime workload (new scope)

`scripts/phase1_live.py --network --legacy --java-fixture` selected release **26.3** /
Java **25**, installed official Microsoft **25.0.5.1**, and independently verified
**613,340,724 declared prepared bytes**. This sums descriptors, not physical disk usage.
Client/library/asset installation copies and native extraction are additional work beyond
prefetch; do not compare these commands as the same operation.

| Operation | Wall s | Peak RSS KiB | User s | System s |
|---|---:|---:|---:|---:|
| Official Java installation and validation | 1.452 | 43,876 | 0.52 | 0.42 |
| Offline runtime verification/reuse | 0.171 | 44,068 | 0.14 | 0.04 |
| Latest Vanilla preparation | 13.804 | 19,460 | 3.97 | 3.45 |
| Offline client corruption repair | 1.486 | 12,956 | 1.12 | 0.37 |
| Legacy 1.7.10 preparation/native extraction | 2.598 | 16,704 | 0.84 | 0.65 |

Runtime reports include the **Java probe child JVM**, so 44 MiB is not launcher-only
idle RAM. The real JDK fixture explicitly passed in **0.47 s** (Rust test-reported time,
not Minecraft startup). Real client resume from 4,096 bytes took **0.491 s**, verified
cache reuse **0.109 s**. Production `launch` correctly refused unavailable authentication.
No real authenticated Minecraft process was started; no FPS or GPU conclusion is drawn.

## 0.1.0-dev.12

**Environment:** Fedora 44, Linux 7.3.5, x86_64. The load average was about 4 throughout (desktop session and other work), so absolute times are higher than on an idle machine.

**Method:**
- **Baseline:** the committed dev.11 was rebuilt from `git archive v0.1.0-dev.11` under `target/bench-dev11/` with the same profiles. Its sizes match the dev.11 record to the byte.
- **Pairing:** each comparison runs the two binaries interleaved, in isolated roots.

### Binary size (bytes)

| Build | dev.11 | dev.12 | Change |
|---|---|---|---|
| Full release | 14,425,944 | 15,093,768 | **+667,824 (+4.6 %)** |
| CLI-only (`--no-default-features`) | 11,631,392 | 11,731,296 | +99,904 (+0.9 %) |
| Size-optimized (`release-size`) | 10,434,368 | 10,966,992 | **+532,624 (+5.1 %)** |

**Where it comes from** (cargo-bloat, `.text`):
- the `tui-mc` crate (CLI + TUI): 2.7 → 3.0 MiB, for the launch-settings editor, Settings › Java and Storage, modpack screens, Home organization and the localized code paths;
- `tokio`: +57 KiB;
- `tui_mc_core`: unchanged within rounding (cache cleanup and launch editing are small);
- the embedded catalogs: about 46 KB to 170 KB (1,251 keys in English and French).

This is a real regression in size. It stays well under the 20 MB goal.

### CLI startup and short commands (`scripts/benchmark.py`, 100 runs after 10 warm-ups, interleaved)

| Command | dev.11 median / p95 / peak RSS | dev.12 median / p95 / peak RSS |
|---|---|---|
| `--help` | 1.59 / 2.94 ms / 6,972 KiB | 1.46 / 1.84 ms / 6,836 KiB |
| `instance list --json` | 1.62 / 2.32 ms / 8,548 KiB | 1.67 / 2.64 ms / 8,480 KiB |
| `doctor` | 1.50 / 2.37 ms / 8,440 KiB | 1.69 / 2.91 ms / 8,324 KiB |

No measurable change.

### TUI (real PTY, 120×32, 3 instances; the dev.11 metrics script, 2 interleaved rounds)

| Measure | dev.11 | dev.12 |
|---|---|---|
| First usable frame (median of 5 starts) | 5.21 / 5.40 ms | 5.68 / 5.19 ms |
| Idle CPU (3 s) | 0 % / 0 % | 0 % / 0 % |
| Idle RSS on Home | 11,912 / 12,120 KiB | 12,212 / 12,176 KiB |
| RSS in a workspace | 12,188 / 12,316 KiB | 12,536 / 12,564 KiB |
| List move, first output after the key (median / p95) | 0.30 / 1.12, 0.23 / 0.39 ms | 0.24 / 0.67, 0.27 / 0.69 ms |
| Screen switch (median / p95) | 0.26 / 0.36, 0.23 / 0.35 ms | 0.24 / 0.34, 0.31 / 1.06 ms |

- **Timing:** first-frame and latency figures overlap.
- **Memory:** idle memory is about 0.1 to 0.35 MiB higher (catalogs, organization state).
- **Different method:** the latency script measures the first output bytes after a key. The gate's PTY check measures input to a complete frame (0.88 ms in dev.11).

### Large instance list (300 instances)

| Measure | dev.11 | dev.12 |
|---|---|---|
| First frame, real PTY, 10–15 interleaved starts | 5.63 ms median (round 1); 11.91 (round 2, loaded) | 8.13 ms (round 1, before the fix below); 12.34 (round 2, after the fix, loaded) |
| List move, real PTY, median / p95 | 0.29 / 1.04 ms | 0.32 / 1.25 ms |
| In-process `home_rows` (filter, favorites, groups, version sort) | — | 0.650 ms before → **0.127 ms** after precomputed sort keys |
| In-process Home draw at 120×32 | — | 1.431 ms before → **0.370 ms** after |

The first dev.12 measurement showed a regression: the new ordering allocated on every comparison and ran several times per frame. The sort now uses keys computed once per row. The second PTY round ran on a loaded machine and the two distributions overlap.

### Active downloads (fresh Minecraft 1.12.2 preparation, 352 MiB, each binary in a new root, `/usr/bin/time -v`)

| Run | dev.11 peak RSS / wall | dev.12 peak RSS / wall |
|---|---|---|
| 1 (dev.11 first) | 20,648 KiB / 16.98 s | 22,004 KiB / 17.34 s |
| 2 (dev.12 first) | 21,680 KiB / 17.06 s | 21,308 KiB / 17.43 s |

- **Result:** about 20–21.5 MiB peak during downloads, with overlapping ranges. This is the first measurement of active-download memory.
- **Discarded attempt:** a first attempt in the scratch directory under `/tmp` hit a per-user disk quota on dev.12's run ("Disk quota exceeded" while copying a library), so it was discarded and repeated on `/home`.

### Cache management and modpack planning (the gate's live root: 21 instances, 5.2 GB)

| Operation | Result |
|---|---|
| `tui-mc cache status` (measure 7 areas, plan 4 categories, read every instance's records) | 0.35 s, 13.8 MiB peak (3 runs). It found 299 MiB of unreferenced files and 1.7 GiB of cached copies of installed game files |
| `tui-mc modpack update fo-rb --dry-run` (Fabulously Optimized 5.2.6 → 5.2.8, archive cached) | 0.07 s, 14.3 MiB peak |
| Same, already up to date (`fo`) | 0.13–0.23 s |

### Large dependency plans (live Modrinth, `live_shared_cache_request_counts`)

| Plan | dev.11 requests (first / repeated) | dev.12 |
|---|---|---|
| 5 projects | 8 / 0 | 8 / 0 |
| 25 projects | 29 / 0 | 29 / 0 (54 without the shared cache) |
| 50 projects | 54 / 0 | 54 / 0 |
| 100 projects | 106 / 0 | 106 / 0 (first plan 4.8 s) |

Request counts are unchanged by the resolver and connection-limit changes.

## 0.1.0-dev.11

**Host:** Fedora, Linux 7.3.5, x86_64, Rust 1.100.1, desktop session.

**Baseline:**
- dev.10 was rebuilt from `git archive v0.1.0-dev.10` under `target/bench-dev10/`, with the same toolchain and the profiles of that tag (thin LTO).
- Its three binaries match the dev.10 report byte for byte: 14,591,800 / 12,187,768 / 11,339,664.
- Everything below was measured in this session, with dev.10 and dev.11 interleaved.

### Final fixes (Home card, content refresh, text-size guidance)

| Measure | Before | After |
|---|---|---|
| Full / size-optimized / CLI-only binary (bytes) | 14,412,776 / 10,430,352 / 11,631,392 | 14,425,944 / 10,434,368 / 11,631,392 |
| First frame, 20 starts interleaved with dev.10, two runs (ms) | 4.72 / 4.79 (dev.10 4.60 / 4.60) | 5.78 / 5.64 (dev.10 5.60 / 5.69; load average about 4, both slower) |
| Input to render, gate PTY (ms, median) | 0.91 | 0.88 |
| Idle RSS (KiB) / CPU | about 12,000 / 0 % | 12,136 / 0 % |
| Home key + draw, in-process (ms, median) | 0.091 | 0.092 |

The refresh is event-driven (task completion), with no timers or polling. A completion starts at most one local scan per visible view, and no network request.

### Binary size

| Build | dev.10 (bytes) | dev.11 (bytes) | Change |
|---|---|---|---|
| Full release (TUI) | 14,591,800 | 14,402,760 | −189,040 (−1.3 %) |
| CLI-only release | 12,187,768 | 11,631,392 | −556,376 (−4.6 %) |
| Size-optimized (`release-size`) | 11,339,664 | 10,414,000 | −925,664 (−8.2 %) |

**Analysis tool:** `cargo-bloat` 0.12.1, installed in `~/.local/share/prism-cli-dev/bin` (the authorized tools directory; no system package, toolchain unchanged). Per-crate `.text` was compared on unstripped release builds of both versions. cargo-bloat attributes symbols heuristically, and says so.

**Where dev.11's code growth is** (`.text`, thin LTO, 11.2 → 11.6 MiB):

| Source | Change |
|---|---|
| `tui-mc` (CLI + TUI crate: Home, creation, Settings, About, workspace, navigation, i18n) | +307 KiB |
| `tokio` (the async per-URL gates of the metadata cache) | +53 KiB |
| `toml` (preference parsing paths) | +12 KiB |
| Every other crate | unchanged within ±5 KiB |

The rest of the file growth is read-only data: the two embedded catalogs (about 50 KB) and the About and dependency text.

**Largest functions** (by cargo-bloat):
- clap's derived `augment_subcommands` builders: the CLI's help and arguments, several hundred KiB in total;
- `draw_workspace`: 85 KiB, the inlined screen renderers;
- `ContentManager::resolve_pass`: 81 KiB;
- `settings_rows`: 43 KiB.

**Dependencies:** no duplicate runtime crates except two small `getrandom` versions (the two `syn` versions are build-time only). `regex` is already built without its Unicode tables.

**Profile experiments** (same source; each experiment rebuilt in its own target directory):

| Experiment | Full binary | Result |
|---|---|---|
| thin LTO (dev.10 profile) | 15,122,752 | reference |
| **fat LTO** | 14,388,040 (−4.9 %) | adopted: no measurable startup or latency change, about −1 MiB idle RSS (below); release builds take about 40 % longer (about 2 min instead of 1.5 min here) |
| thin LTO + `opt-level = "s"` for `clap_builder`, `clap_complete`, `clap_lex` | 15,122,752+ (larger) | rejected |

The final dev.11 numbers above come from the final validation build: fat LTO plus Ratatui's `layout-cache` feature (+10.6 KB, see the TUI section). The performance runs below used binaries built just before three cosmetic fixes (title row alignment, ellipsis on the Create hint, wider sidebar labels): 14,399,336 / 11,631,392 / 10,413,552 bytes, within 3.4 KB of the final ones. Without the profile change, dev.11 would be about 3.7 % larger than dev.10. No executable packer is used, and nothing was stripped beyond what dev.10 already stripped.

### CLI startup and short-command peak RSS (`scripts/benchmark.py`, 3 interleaved rounds of 100 runs after 10 warm-ups)

| Binary | `--help` medians, ms | `instance list --json` medians, ms | `doctor` medians, ms | Peak RSS help / list / doctor (KiB) |
|---|---|---|---|---|
| dev.10 full | 2.64 / 3.75 / 2.02 | 2.10 / 2.75 / 3.88 | 4.35 / 2.30 / 1.92 | 7,272–7,488 / 8,468–8,872 / 8,356–8,896 |
| dev.11 full | 5.28 / 4.30 / 2.60 | 4.53 / 2.35 / 2.15 | 2.40 / 2.40 / 1.93 | 6,952–7,072 / 8,248–8,484 / 7,704–8,236 |
| dev.10 CLI-only | 3.19 / 4.16 / 2.75 | 2.14 / 4.58 / 2.96 | 2.63 / 4.47 / 2.32 | 6,680–6,780 / 8,684–8,876 / 8,292–8,360 |
| dev.11 CLI-only | 2.23 / 1.83 / 2.60 | 2.10 / 3.38 / 4.41 | 2.24 / 2.15 / 2.73 | 6,624–6,720 / 7,868–8,188 / 7,748–7,948 |

- **Startup:** medians move by ±3 ms between rounds for the same binary, and the versions overlap on every command. No change is measurable.
- **Peak RSS:** dev.11 is 0.2–0.6 MiB lower on most commands (fat LTO; a smaller mapped binary).

### Offline preparation (`scripts/profile_preparation.py`, the profiler-owned root, 2 interleaved series × 3 runs)

| Binary | Peak HWM median (series 1 / 2), KiB | Duration median, s |
|---|---|---|
| dev.10 full | 16,136 / 16,044 | 1.480 / 1.499 |
| dev.11 full | 15,156 / 15,156 | 1.487 / 1.478 |
| dev.10 CLI-only | 15,404 / 15,048 | 1.479 / 1.468 |
| dev.11 CLI-only | 14,204 / 14,448 | 1.486 / 1.473 |

- **Duration:** unchanged.
- **Peak RSS:** about −0.9 MiB.
- **Not measured:** memory during an active network download (no download workload was run in this session).

### TUI (real PTY, 120×32, three instances; `tui_metrics11.py` built on `scripts/tui_pty.py`'s `Tui`: 5 starts, 3 s idle, 60 list moves, 60 screen switches; 2 rounds)

The workloads are equivalent, not identical, because the screens changed:
- **First frame:** dev.10's Instances screen against dev.11's Home (the first usable frame).
- **List navigation:** Down/Up in the instance list (dev.10 Instances, dev.11 Home).
- **Screen switches:** dev.10 `5 1 9 1 2 1` against dev.11 workspace `9 1 6 1 2 1`.

| Density | First frame median, dev.10 / dev.11 (ms) | Idle RSS, dev.10 / dev.11 (KiB) | List move median (p95), dev.10 / dev.11 (ms) | Screen switch median (p95), dev.10 / dev.11 (ms) |
|---|---|---|---|---|
| Compact | 4.21, 4.17 / 4.25, 4.51 | 12,364, 12,920 / 11,628, 11,624 | 1.55 (1.65), 1.60 (1.68) / **0.90 (0.98), 0.89 (0.99)** | 1.48 (1.66), 1.49 (1.78) / 1.07 (1.17), 1.12 (1.29) |
| Comfortable | 4.76, 4.40 / 4.58, 4.52 | 13,268, 13,096 / 11,764, 11,628 | 1.58 (1.71), 1.65 (2.20) / **0.94 (1.01), 0.91 (1.02)** | 1.56 (2.15), 1.49 (1.76) / 1.15 (1.34), 1.13 (1.29) |
| Spacious | 4.70, 4.66 / 4.38, 4.47 | 13,204, 12,636 / 11,948, 11,816 | 1.65 (1.73), 1.63 (1.69) / **0.90 (1.02), 0.95 (1.01)** | 1.55 (1.70), 1.53 (1.65) / 1.07 (1.24), 1.14 (1.23) |

- **Idle CPU:** 0.0 % in every run, for both versions.
- **First frame:**
  - 20 interleaved starts per binary: dev.10 4.65 ms median, dev.11 4.51 ms (overlapping quartiles).
  - An earlier 20-start run, before fat LTO, measured 4.07 against 4.40 ms.
  - **Conclusion:** no difference larger than about ±0.4 ms can be claimed. Home's first usable frame stays under 5 ms.
- **Input latency:**
  - **Before the fix:** the dev.11 Home was first measured at 1.9–2.3 ms per list move.
  - **Profiling:** in process, with `PRISM_TUI_BENCH=1` and TestBackend, key handling took 0.000 ms and drawing 0.25 ms. A nine-row layout cost 0.165 ms per solve, because the project disabled Ratatui's default features and with them `layout-cache`, so every layout of every frame was re-solved. This applied to all screens since dev.7.
  - **The fix:** enabling `layout-cache` (adds `critical-section` 1.2, MIT/Apache-2.0; `lru` was already compiled in; +10.6 KB). Home key + draw went from 0.233 to 0.057 ms, the workspace from 0.142 to 0.086 ms, and an empty-frame diff costs 0.026 ms.
  - **Result:** **list moves are now under 1 ms** (0.89–0.95 ms median), and screen switches are 1.07–1.15 ms. The rest is the PTY round trip: the harness's write, the input thread, the channel, the terminal write and the harness's wake-up.
  - **A second cause, also fixed:** while developing dev.11, a screen switch that started a small background read rebuilt an HTTPS client (TLS configuration) per task, about 5 ms (first PTY run: 6.9 ms median). The TUI now keeps one download manager per session.
- **Idle RSS:** 0.7–1.6 MiB lower than dev.10, below 12 MiB in every run. The real-PTY harness itself measured 12.5–12.9 MiB on Home and in the workspace on thin-LTO builds.

### In-process render times (`PRISM_TUI_BENCH=1`, release, 160×48, 200 renders including the buffer copy; before the layout-cache fix)

| Density | Overview | 500 worlds | 64-item selection | Home, 500 instances | Settings | Creation | About | Console, 20,000 lines |
|---|---|---|---|---|---|---|---|---|
| Compact | 0.382 | 0.839 | 0.598 | 0.879 | 0.326 | 0.327 | 0.255 | 0.843 ms |
| Comfortable | 0.390 | 0.833 | 0.590 | 0.789 | 0.335 | 0.328 | 0.258 | 0.837 ms |
| Spacious | 0.379 | 0.811 | 0.553 | 0.771 | 0.322 | 0.328 | 0.257 | 0.800 ms |

Home now builds rows only for the visible window, so a 500-instance list costs the same per frame as a short one, apart from filtering. `draw::fit` is linear (it copied the string for every character).

### Shared Modrinth metadata cache (live, `cargo test -p tui-mc-core live_shared_cache -- --ignored --nocapture`)

**Workload:** the most downloaded Fabric mods for Minecraft 1.20.1 (one search, 100 hits), planned as selections of 5, 25, 50 and 100 projects. Each size starts with an empty cache, then the same plan runs again. "Requests" are cache misses, the GETs that reached Modrinth. "Hits" are GETs the planner issued that the cache answered.

| Selection | First plan: requests / hits / time | Repeated plan: requests / time | Cached data |
|---|---|---|---|
| search (100 hits) | 1 request, 309–318 ms | 0 requests, 1.8 ms | 177 KiB |
| 5 projects | 8 / 5 / 1.04–1.07 s | 0 / 4 ms | 8 entries, 210 KiB |
| 25 projects | 29 / 25 / 2.28–2.35 s | 0 / 28 ms | 29 entries, 1.5 MiB |
| 50 projects | 54 / 50 / 2.65–2.86 s | 0 / 57–58 ms | 54 entries, 3.0 MiB |
| 100 projects | 106 / 298 / 5.12–5.35 s | 0 / 182–190 ms | 106 entries, 5.0 MiB |

- **Without the cache:** a planner without the shared cache sends the sum of both columns: 13, 54, 104 and 404 requests. A control run of the same 25-project plan with storage disabled sent exactly **54**.
- **The duplicates** come from repeated lookups within one plan, such as the seeded exact-pin re-resolution passes. At 100 projects that is 404 requests, more than Modrinth's 300 per minute.
- **Coverage:** the TUI shares one cache per session; CLI content commands get one per process.
- **Persistent cache not adopted:**
  - a session's first plan already costs about one request per project;
  - a disk cache would add staleness, invalidation and corruption handling for a few hundred milliseconds saved per new session;
  - the in-memory cache stays bounded (16 MiB, 2,048 entries; 5 MiB used for 100 projects).
- **Not re-measured:** the CLI five-mod batch (dev.10: 9 requests) was not re-measured with a fresh Fabric instance in this session; the core measurement above covers the planner.

## 0.1.0-dev.10

**Host:** Fedora, Linux 7.3.5, x86_64, Rust 1.100.1, desktop session (load average 0.1–1 during the runs).

**Baseline:** dev.9 was rebuilt from `git archive v0.1.0-dev.9` under `target/bench-dev9/` with the same toolchain and profiles. Its three binaries match the corrected dev.9 report byte for byte. Everything below was measured in one session, interleaved.

### Binary size

| Build | dev.9 (bytes) | dev.10 (bytes) | Change |
|---|---|---|---|
| Full release (TUI) | 13,955,616 | 14,591,800 | +636,184 (+4.6 %) |
| CLI-only release | 11,916,896 | 12,187,768 | +270,872 (+2.3 %) |
| Size-optimized (`release-size`) | 10,871,632 | 11,339,664 | +468,032 (+4.3 %) |

- **Goal not met:** the binary did not get smaller than dev.9.
- **Where the growth comes from:**
  - the policy, approval and diagnostics code;
  - the seeded multi-pass resolver;
  - the installation review;
  - the datapack screen;
  - persistent selections and history.
- **No dependency was added:** SHA-256 comes from `ring`, already in the tree, and bounded concurrency uses a 40-line helper instead of the `futures` crate.
- **Not investigated further:** no binary-size analysis tool (`cargo-bloat`, `bloaty`) is installed, and none was installed.
- **Within targets:** every build stays under 20 MB.

### CLI startup and short-command peak RSS (`scripts/benchmark.py`, 3 interleaved rounds of 100 runs after 10 warm-ups)

| Binary | `--help` medians, ms | `instance list --json` medians, ms | `doctor` medians, ms | Peak RSS help / list / doctor (KiB) |
|---|---|---|---|---|
| dev.9 full | 2.10 / 2.64 / 3.01 | 5.34 / 3.49 / 4.13 | 5.18 / 1.71 / 2.48 | 6,732–6,788 / 8,148–8,332 / 7,884–8,208 |
| dev.10 full | 1.71 / 1.88 / 4.62 | 2.21 / 4.84 / 4.27 | 4.36 / 2.00 / 4.65 | 6,832–7,032 / 8,500–8,676 / 8,320–8,524 |
| dev.9 CLI-only | 2.56 / 2.16 / 4.00 | 3.56 / 2.53 / 2.02 | 2.80 / 3.24 / 3.22 | 6,488–6,540 / 7,904–8,272 / 7,916–7,968 |
| dev.10 CLI-only | 2.00 / 4.67 / 4.04 | 4.54 / 2.08 / 1.80 | 2.23 / 2.10 / 3.32 | 6,408–6,696 / 8,048–8,300 / 7,784–8,172 |

- **Startup:** medians move by ±3 ms between rounds for the same binary, and dev.9 and dev.10 overlap on every command. No startup change is measurable.
- **Peak RSS:** +0.1–0.4 MiB for the full build (the larger mapped binary). The CLI-only build is unchanged.

### Offline preparation of Minecraft 26.3 (`scripts/profile_preparation.py`, same owned root, 2 interleaved series × 3 runs)

| Binary | Peak HWM median (series 1 / 2), KiB | Duration median, s |
|---|---|---|
| dev.9 full | 15,412 / 15,612 | 1.474 / 1.462 |
| dev.10 full | 16,016 / 15,856 | 1.462 / 1.483 |
| dev.9 CLI-only | 15,132 / 15,088 | 1.463 / 1.474 |
| dev.10 CLI-only | 14,972 / 15,140 | 1.465 / 1.464 |

- **Duration:** unchanged.
- **Peak RSS:** +0.2–0.6 MiB for the full build (a small regression); CLI-only is unchanged.

### TUI per density (real PTY, 120×32, a focused harness built on `scripts/tui_pty.py`'s `Tui`: 5 starts, 3 s idle, 60 screen-switch inputs; 2 rounds)

| Density | First frame median, dev.9 / dev.10 | Idle RSS (KiB), dev.9 / dev.10 | Input → render median (p95), dev.9 / dev.10 |
|---|---|---|---|
| Compact | 4.49, 4.29 / 4.34, 4.18 ms | 11,104, 10,976 / 11,404, 11,596 | 1.38 (1.55), 1.44 (1.59) / 1.43 (1.64), 1.45 (1.66) ms |
| Comfortable | 4.00, 4.31 / 4.20, 4.16 ms | 11,164, 10,912 / 11,400, 12,044 | 1.41 (1.59), 1.44 (1.64) / 1.38 (1.57), 1.44 (1.67) ms |
| Spacious | 4.28, 4.82 / 4.66, 4.16 ms | 11,164, 11,116 / 12,112, 11,216 | 1.34 (1.60), 1.47 (1.70) / 1.44 (1.65), 1.42 (1.63) ms |

- **Idle CPU:** 0.0 % in every run.
- **Latency:**
  - **Measured:** unchanged at about 1.4 ms median and 1.6–1.7 ms p95.
  - **Goal:** the 1 ms target is not met, by about 0.4 ms.
  - **Rendering is not the bottleneck:** an ordinary screen renders in well under 1 ms (see below), so most of the time is the PTY round trip (the harness's write, the input thread, channel handoff, terminal write and the harness's wake-up).
  - **No change made:** nothing was changed without a profile pointing at the launcher's own work.
- **Idle RSS:** +0.1–1.1 MiB, still below 12 MiB in every run.

### Large workloads (`PRISM_TUI_BENCH=1`, release, 160×48, 200 renders, incl. buffer copy; both versions in this session)

| Density | 500 instances, dev.9 / dev.10 | 500 worlds | 64-item selection | Console, 20,000 lines (drawn over the Selection screen) |
|---|---|---|---|---|
| Compact | 0.785 / 0.762 ms | 0.847 / 0.844 ms | 0.492 / 0.597 ms | 0.734 / 0.872 ms |
| Comfortable | 0.750 / 0.757 ms | 0.827 / 0.827 ms | 0.475 / 0.572 ms | 0.717 / 0.837 ms |
| Spacious | 0.720 / 0.717 ms | 0.810 / 0.814 ms | 0.435 / 0.569 ms | 0.689 / 0.846 ms |

- **Selection screen:** +0.1 ms, from its new second line per entry (selection age, or the "needs attention" reason).
- **Console row:** the console overlay is drawn over the Selection screen in this benchmark, and its code is byte-identical to dev.9, so its increase is the same +0.1 ms.
- **Other screens:** unchanged.
- **`worlds::list`** of 500 worlds: 5.2 ms for both versions.

### Dependency planning
- **Fixture** (in-memory provider, release build, `PRISM_PLAN_BENCH=1`): 100 projects with 10 shared libraries in 0.76 ms; 250 projects with 25 libraries in 2.3 ms. Exactly one version-list request per project in both, so shared libraries are fetched once.
- **Live five-mod batch** (Sodium, Lithium, Iris, FerriteCore, Mod Menu on fresh Fabric 1.21.1 instances; warm cache; 2 × 3 interleaved runs; requests = pooled HTTPS requests in the verbose log):

| Binary | Requests per batch | Wall time (s) | Peak RSS (KiB) |
|---|---|---|---|
| dev.9 | 10, 10, 10, 10, 10, 10 | 1.70*, 0.33, 0.29, 0.32, 0.36, 0.32 | 13,960–14,836 |
| dev.10 | 9, 9, 9, 9, 9, 9 | 0.27, 0.29, 0.47, 0.31, 0.29, 0.31 | 14,308–15,028 |

\* the first run of the session (cold connection).

- **Requests:** dev.10 makes one fewer, because exact dependency versions are fetched in one bulk request. So the goal of not increasing requests for equivalent plans holds.

### Not measured
- **Persistent selection and history I/O** is not benchmarked separately: one small atomic write per change, covered by tests.
- **Network timing at the 100-project scale** was measured only against the in-memory provider: live requests are rate-limited by Modrinth and depend on the network.

## 0.1.0-dev.9

**Host:** Fedora, Linux 7.3.5, x86_64, Rust 1.100.1. dev.8 was rebuilt from `git archive v0.1.0-dev.8` with the same toolchain and profiles under `target/bench-dev8/`; its sizes match the dev.8 report byte for byte. The host ran a desktop session (load average about 2), so only same-session, interleaved comparisons are meaningful.

### Binary size

| Build | dev.8 (bytes) | dev.9 (bytes) | Change |
|---|---|---|---|
| Full release (TUI) | 13,303,560 | 13,909,672 | +606,112 (+4.6 %) |
| CLI-only release | 11,498,592 | 11,901,728 | +403,136 (+3.5 %) |
| Size-optimized (`release-size`) | 10,405,080 | 10,833,552 | +428,472 (+4.1 %) |

The growth comes from Quick Play, the SRV resolver, density rendering, pause/resume, datapacks, world transfers, backup policies and the pack editor. No dependency was added: flate2, idna (through reqwest's `url`) and rustix were already in the tree. Every build stays under 20 MB.

### CLI startup and short-command peak RSS (`scripts/benchmark.py`, interleaved, 3 rounds of 100–200 runs)

| Binary | `--help` median (3 rounds), ms | `instance list` median, ms | `doctor` median, ms | Peak RSS help / list / doctor (KiB) |
|---|---|---|---|---|
| dev.8 full | 2.82 / 2.07 / 2.37 | 2.17 / 2.96 / 3.12 | 2.26 / 2.12 / 4.96 | 6,356–6,408 / 8,096–8,208 / 7,516–7,880 |
| dev.9 full | 3.96 / 2.34 / 3.28 | 2.09 / 2.24 / 2.95 | 2.83 / 2.36 / 2.15 | 6,688–6,816 / 8,292–8,360 / 8,232–8,288 |
| dev.8 CLI-only | 1.92 / 2.82 / 2.62 | 2.59 / 3.66 / 2.12 | 2.52 / 2.98 / 2.04 | 6,344–6,528 / 7,752–8,068 / 7,744–8,056 |
| dev.9 CLI-only | 2.33 / 2.96 / 2.78 | 3.66 / 2.45 / 2.02 | 2.72 / 3.72 / 2.14 | 6,576–6,804 / 8,148–8,224 / 8,048–8,252 |

- **Medians:** they move by up to ±2 ms between rounds for the same binary (host noise), and dev.8 and dev.9 overlap on every command, so no startup regression is measurable. The dev.8 report's 1.46 ms was measured on a quieter host; these rounds don't reproduce that level for either version.
- **Peak RSS:** +0.2–0.5 MiB from the larger mapped binary. This is a small regression, still far below the 100 ms and 20 MB targets.

### Offline preparation of Minecraft 26.3 (`scripts/profile_preparation.py`, same owned root, interleaved, 2 series × 3 runs)

| Binary | Peak RSS median (series 1 / 2), KiB | Duration median, s |
|---|---|---|
| dev.8 full | 15,432 / 15,532 | 1.489 / 1.468 |
| dev.9 full | 15,820 / 15,648 | 1.495 / 1.469 |
| dev.8 CLI-only | 14,996 / 14,676 | 1.477 / 1.468 |
| dev.9 CLI-only | 14,852 / 14,964 | 1.489 / 1.461 |

Duration is unchanged. Peak RSS differs by −0.1 to +0.4 MiB, within the binary-size baseline.

### TUI per density (`scripts/tui_pty.py`, real PTY, 120×32; each density set in the root's `tui.toml`)

| Build / density | First frame median | Idle CPU | Idle RSS | Input → render median (max) |
|---|---|---|---|---|
| dev.8 (single density) | 4.1 ms | 0.0 % | 10,904 KiB | 1.42 ms (10.4) |
| dev.9 compact | 4.1 ms | 0.0 % | 11,460 KiB | 1.48 ms (10.5) |
| dev.9 comfortable (default) | 4.3 ms | 0.0 % | 11,260 KiB | 1.43 ms (13.7) |
| dev.9 spacious | 4.5 ms | 0.0 % | 11,012 KiB | 1.38 ms (6.5) |

Idle RSS stays below the 12 MiB goal. The 1.38–1.48 ms latency is slightly above the 1 ms goal and equal to dev.8's 1.42 ms in this session; the dev.8 report's 1.1 ms came from a quieter host.

### Large workloads (`PRISM_TUI_BENCH=1`, release build, 160×48, 200 renders each; the time includes the test's buffer-to-text copy, so these are upper bounds)

| Density | 500 instances | 500 worlds | 64-item selection | Console, 20,000 lines |
|---|---|---|---|---|
| Compact | 1.34 ms (p95 1.49) | 1.67 ms (p95 2.16) | 0.83 ms | 1.31 ms |
| Comfortable | 1.32 ms (p95 1.44) | 1.61 ms (p95 2.03) | 0.81 ms | 1.31 ms |
| Spacious | 1.29 ms (p95 1.49) | 1.59 ms (p95 1.88) | 0.74 ms | 1.27 ms |

`worlds::list` over 500 synthetic worlds (each with level.dat and a region file) takes 8.2 ms. Taller rows don't slow rendering: fewer items are drawn per frame.

### Not measured

Server status and DNS timing against real servers: only owner-configured servers may be contacted, so this was checked with local fixtures only. Backup throughput on large real worlds: none were available (the owner's worlds are never used for testing).

## 0.1.0-dev.8

**Host:** Fedora, Linux 7.3.5 x86_64. Times are wall clock; RSS is the GNU `time` peak.

### Batch install vs repeated single installs (measured)

**Setup:**
- five mods (Sodium, Lithium, Iris, FerriteCore, Mod Menu), plus their dependencies Fabric API and Placeholder API;
- fresh Fabric 1.21.1 instances in an isolated scratch root, with a warm shared cache;
- 3 repetitions per mode;
- requests counted as hyper's pooled-connection returns (approximately completed HTTP requests).

| Mode | Wall time (s) | Peak RSS (KiB) | API requests |
|---|---|---|---|
| `mod install` ×5, one project each | 1.25 / 0.60 / 0.75 | 13,372 / 13,584 / 13,272 | 18 / 18 / 18 |
| `mod install` with 5 projects, before the bulk-lookup fix | 1.20 / 0.53 / 0.39 | 13,656 / 13,324 / 13,412 | 20 / 19 / 19 |
| `mod install` with 5 projects, dev.8 final | 1.18 / 0.31 / 0.33 | 13,536 / 13,456 / 13,444 | **10 / 10 / 10** |

**Results:**
- No file is downloaded twice; shared dependencies are planned once, and downloads go through the bounded `fetch_many`.
- The first repetition of every mode includes connection setup.
- A 4-mod batch dry run against live Modrinth: 1.10 s, 12.4 MiB.

### TUI (from the final validation gate's PTY harness)

| Measure | dev.7 | dev.8 |
|---|---|---|
| First frame, median | ~5 ms | 5.0 ms (4.2–5.5) |
| Idle CPU | 0.0 % | 0.0 % |
| Idle RSS | ~10.3 MiB | 10.9 MiB |
| Input to render, median | 0.3–0.9 ms | 1.1 ms (max 10.4 ms) |

The console polls only while following (4 Hz) and is bounded at 20,000 lines. Opening a large log reads only its last 4 MiB; unit-tested on a file over 4 MiB.

### Binary size (same toolchain rustc 1.100.1, same profiles; dev.7 rebuilt from `git archive v0.1.0-dev.7`)

| Build | dev.7 (bytes) | dev.8 (bytes) | Change |
|---|---|---|---|
| Full release (TUI) | 12,333,000 | 13,303,560 | +970,560 (+7.9 %) |
| CLI-only release (`--no-default-features`) | 10,856,328 | 11,498,592 | +642,264 (+5.9 %) |
| Size-optimized (`release-size`, TUI) | 9,680,016 | 10,405,080 | +725,064 (+7.5 %) |

The rebuilt dev.7 sizes match the dev.7 report byte for byte, so the baseline is reproducible. The growth comes from the new NBT, worlds, servers, crash, export, selection, keybinding and console code. All builds remain under the indicative 20 MB target.

### CLI startup and short-command peak RSS (`scripts/benchmark.py`, 10 warm-ups + 100 runs, warm cache)

| Binary | `--help` median / p95 ms | `instance list --json` median / p95 ms | `doctor` median / p95 ms | Peak RSS help / list / doctor (KiB) |
|---|---|---|---|---|
| dev.7 full | 1.355 / 3.554 | 1.603 / 3.960 | 1.405 / 4.291 | 6,196 / 7,912 / 7,660 |
| dev.8 full | 1.458 / 4.477 | 1.691 / 3.652 | 1.832 / 4.420 | 6,356 / 7,972 / 7,860 |
| dev.7 CLI-only | 1.639 / 4.026 | 1.831 / 5.281 | 1.909 / 3.977 | 5,896 / 7,708 / 7,200 |
| dev.8 CLI-only | 1.574 / 4.506 | 1.569 / 3.939 | 1.572 / 5.284 | 6,568 / 8,072 / 7,876 |
| dev.7 release-size | 1.448 / 4.480 | 1.852 / 4.868 | 1.447 / 3.284 | 6,020 / 7,248 / 7,636 |
| dev.8 release-size | 1.595 / 3.548 | 1.753 / 4.779 | 1.748 / 4.441 | 6,392 / 7,816 / 7,876 |

- **Startup:** median differences are within ±0.4 ms run-to-run noise. Within each build pair, dev.8 is faster on some commands and slower on others, so no startup regression can be claimed.
- **Peak RSS:** +60 to +680 KiB (≈ +0.1–0.7 MiB), from the larger mapped binary. This is a small regression, still far below the 100 ms and 20 MB indicative targets.

### Offline preparation of Minecraft 26.3 (`scripts/profile_preparation.py`, same owned profiler root, interleaved, 2 series × 3 runs)

| Binary | Peak RSS median (series 1 / 2), KiB | Duration median (series 1 / 2), s |
|---|---|---|
| dev.7 full | 14,936 / 15,156 | 1.950 / 2.018 |
| dev.8 full | 15,380 / 15,432 | 1.757 / 1.998 |
| dev.7 CLI-only | 14,536 / 14,576 | 1.808 / 1.982 |
| dev.8 CLI-only | 14,840 / 14,732 | 1.973 / 1.934 |

- **Peak RSS:** +0.2–0.4 MiB in dev.8, matching its larger startup baseline (the startup phase alone is 14.5 MiB). No phase grew beyond that.
- **Duration:** the versions overlap within host variance. Both are about 0.1–0.3 s slower than the dev.7 report's numbers measured on another day, so only same-session comparisons are meaningful.

### Not measured

- **What:** world-metadata parsing at scale and graph performance with large selections.
- **Covered instead by:** unit-level bounds tests only (NBT limits; the batch planner's 64-item bound).

No numbers are estimated.

## 0.1.0-dev.7 — paired against a rebuilt dev.6 baseline

Same host and toolchain as dev.6 (Fedora 44, a mid-range 6-core desktop x86_64 CPU, Rust 1.100.1). dev.6 was rebuilt from
`git archive v0.1.0-dev.6`; its binaries are byte-identical in size to the dev.6 report
(10,264,464 / 8,159,424 bytes).

### Binary size

| Build | dev.6 | dev.7 | Change |
|---|---|---|---|
| release (default, CLI + TUI) | 10,264,464 | 12,333,000 | +20.2 % |
| release, CLI only (`--no-default-features`) | — | 10,856,328 | +5.8 % vs dev.6 |
| release-size (CLI + TUI) | 8,159,424 | 9,680,016 | +18.6 % |
| release-size, CLI only | — | 8,600,952 | +5.4 % vs dev.6 |

The TUI adds ≈1.48 MB (Ratatui, Crossterm, Tokio multi-thread runtime, TUI code). All builds
remain below the 20 MB target.

### CLI startup (`scripts/benchmark.py`, 10 warm-ups + 100 runs; medians)

| Binary | `--help` | `instance list --json` | `doctor` | RSS help / list / doctor (KiB) |
|---|---|---|---|---|
| dev.6 release | 1.282 ms | 1.511 ms | 1.400 ms | 5,824 / 6,980 / 7,460 |
| dev.7 release (TUI) | 1.242 ms | 1.599 ms | 1.399 ms | 6,632 / 8,372 / 8,272 |
| dev.7 CLI only | 1.311 ms | 1.444 ms | 1.505 ms | 6,112 / 7,564 / 7,520 |
| dev.6 release-size | 1.304 ms | 1.557 ms | 1.419 ms | 5,416 / 7,200 / 7,152 |
| dev.7 release-size (TUI) | 1.313 ms | 1.641 ms | 1.490 ms | 6,108 / 7,820 / 7,596 |
| dev.7 release-size CLI only | 1.449 ms | 1.595 ms | 1.447 ms | 5,796 / 7,232 / 6,948 |

Startup time is unchanged within noise. **Regression:** short-command RSS +0.8–1.4 MiB in the TUI
build (larger binary mapped), +0.3–0.6 MiB CLI-only.

### Offline preparation of Minecraft 26.3 (`scripts/profile_preparation.py`, interleaved, 2×3 runs)

| Binary | Peak RSS median (two series) | Duration median |
|---|---|---|
| dev.6 | 16,124 / 16,312 KiB | 1.735 / 1.739 s |
| dev.7 (TUI build) | 15,532 / 15,668 KiB | 1.644 / 1.672 s |
| dev.7 CLI only | 14,556 KiB | 1.657 s |

The dev.6 commit-time spike (verify→commit phase 16.4 MiB) is gone: commit now carries the previous
generation as raw JSON. The CLI-only build is back at the dev.5 level (14.3 MiB); the TUI build's
remaining ~1 MiB is the larger binary's startup baseline. The record stays 677,546 bytes.

### Content workloads (`scripts/bench_content.py`, 1 warm-up + 5 runs, same data)

| Workload | dev.6 | dev.7 | Peak RSS dev.6 → dev.7 |
|---|---|---|---|
| Shader settings, Complementary (407) | 30.5 ms | 32.8 ms | 12,404 → 13,976 KiB |
| Shader settings, Photon (398) | 42.9 ms | 44.7 ms | 15,440 → 16,980 KiB |
| Shader settings, Solas (429) | 31.0 ms | 31.1 ms | 13,052 → 14,112 KiB |
| Update check, 49 mods (network) | 608.5 ms | 267.2 ms | 11,656 → 12,892 KiB |
| Update check, 75 mods (network) | 983.5 ms | 399.0 ms | 11,988 → 13,388 KiB |

Update checks are 2.3–2.5× faster (one batched `version_files/update` request). Shader parsing adds
the classification pass (+0–2 ms).

### TUI (`scripts/tui_pty.py` on the release binary; real PTY, xterm-256color, 120×32)

| Measure | Result |
|---|---|
| Start to first rendered frame (5 runs) | median 5.3 ms (4.4–6.4) |
| Idle CPU over 3 s | 0.0 % (no wakeups when idle) |
| Idle RSS | ≈10.2–10.5 MiB |
| Input-to-render (screen switch, 12 samples) | median 0.89 ms, max 6.3 ms |
| RSS after navigating all screens | ≈13.8 MiB |
| 500 instances listed | 11.4 MiB; navigation 0.02–4 ms |
| Shader editor on Complementary (live instance) | first frame 32 ms; 17.0 MiB after navigation, edits and search; idle 0 CPU ticks |
| Background prepare of a 26.3 instance (3,640 files) | 2.57 s; peak 20.2 MiB; input-to-render 0.3–1.0 ms during the task; 9 throttled redraw bursts |
| Resize 120×32 → 60×18 → 40×10 → 30×8 → 200×60 | no crash; "too small" message at 30×8 |

All TUI figures are far below the 300 ms startup / 50 MB idle targets.

## 0.1.0-dev.6 — paired against a rebuilt dev.5 baseline

Host: Fedora 44, Linux 7.3.5, a mid-range desktop x86_64 CPU (12 logical / 6 physical cores), 32 GB-class RAM, NVMe;
Rust 1.100.1 (persistent tools). The dev.5 baseline was rebuilt from `git archive
v0.1.0-dev.5` with the same toolchain: its release binary is **8,326,632 bytes**,
byte-for-byte the size reported in dev.5, so the comparison is reproducible.

### Size and startup (`scripts/benchmark.py`, 10 warm-ups; medians)

| Binary | Size (bytes) | `--help` | `instance list --json` | `doctor` | RSS help / list / doctor (KiB) |
|---|---|---|---|---|---|
| dev.5 release | 8,326,632 | 1.104 ms | 1.184 ms | 1.183 ms | 5,336 / 6,440 / 6,384 |
| dev.6 release | 10,267,200 (+23.3 %; final build 10,264,464) | 1.629 ms | 1.626 ms | 1.399 ms | 6,064 / 7,436 / 7,168 |
| dev.5 release-size | 6,693,400 | 1.064 ms | 1.176 ms | 1.477 ms | 4,964 / 6,288 / 5,932 |
| dev.6 release-size | 8,161,784 (+21.9 %; final build 8,159,424) | 1.328 ms | 1.522 ms | 1.497 ms | 5,632 / 7,088 / 6,712 |

A second run in reversed order (200 runs) gave dev.6 / dev.5 `--help` 1.362 / 1.023 ms,
`list` 1.645 / 1.734 ms, `doctor` 1.464 / 1.128 ms. **Regression:** `--help` +0.3–0.5 ms
and +0.6–1.0 MiB RSS (≈100 more minor page faults: larger binary and command tree; new
code for content management, modpacks, shader settings, resource packs, completions
via `clap_complete`). All values remain far below the 100 ms / 20 MB CLI targets.

### Offline preparation of Minecraft 26.3 (`scripts/profile_preparation.py`, 5 runs, owned profiler root)

| | Peak RSS median (min–max) | Duration median |
|---|---|---|
| dev.5 (schema-1 record) | 14,328 KiB (14,144–15,144) | 2.082 s |
| dev.6, first run (migrates schema 1 → 2) | 16,072 KiB | 2.091 s |
| dev.6 (schema-2 record, final code) | 16,344 KiB (16,052–16,432) | 2.081 s |

Per-phase maxima (dev.5 → dev.6): startup 12.3 → 13.6 MiB, materialize 12.9 → 14.0,
verify 14.3 → 16.4, install state 14.3 → 14.2. **Regression ≈ +2 MiB**: ~1.3 MiB baseline
from the larger binary plus decoding the previous generation (compact + expanded lists
coexist briefly) at commit. An earlier dev.6 encoder that cloned both generations peaked
at 17.2 MiB and was replaced by a borrowing serializer. Duration is unchanged.

**Installation record size** (same 26.3 instance with rollback generation):
3,757,400 → 697,598 bytes (−81 %); 5,227 file descriptors identical after round trip.

### New content workloads (`scripts/bench_content.py`, release, 1 warm-up + 5 runs)

| Workload | Median | Min–max | Peak RSS |
|---|---|---|---|
| Shader settings, Complementary Reimagined r5.10 (382 files, 407 settings) | 31.4 ms | 30.2–31.9 | 12,404 KiB |
| Shader settings, Photon v1.4 (528 files, 398 settings) | 42.9 ms | 41.3–43.2 | 15,364 KiB |
| Shader settings, Solas 3.9 (316 files, 429 settings) | 29.3 ms | 28.7–30.2 | 13,152 KiB |
| `modpack inspect` (exported FO, 51 files, 26 overrides) | 4.6 ms | 4.3–5.3 | 9,456 KiB |
| `mod scan` (49 managed JARs, metadata + SHA-1) | 50.5 ms | 48.8–53.7 | 10,516 KiB |
| `mod list` (75 managed) | 4.7 ms | 4.0–5.3 | 9,320 KiB |
| `mod search` (network) | 147.0 ms | 137.1–152.3 | 10,900 KiB |
| Dependency planning, explicit version (network) | 58.1 ms | 48.4–69.3 | 11,656 KiB |
| Update check, 49 mods (network, sequential) | 765.8 ms | 732.1–941.4 | 11,412 KiB |
| Update check, 75 mods (network, sequential) | 1,454.4 ms | 1,199.4–1,497.4 | 11,952 KiB |

Network figures depend on Modrinth latency (uncontrolled). Single live runs: Fabulously
Optimized 5.2.8 modpack install (52 files + Fabric preparation) 4.31 s / 17.8 MiB;
Cobblemon 1.8.4 (77 files, 2,436 overrides; partly cached by an interrupted attempt)
6.96 s / 19.9 MiB; Forge 47.4.10 processors with Fedora JDK 25 13.36 s / 39.3 MiB.
Idle CPU/RAM: not applicable (no resident process; TUI not implemented).

## Final 0.1.0-dev.5 — paired against the preserved dev.4 binary

Host: Fedora 44, Linux 7.3.5, x86_64, 12 threads, 31 GiB RAM; Rust 1.100.1 (rustup
stable, `~/.local/share/prism-cli-dev`). Baseline: OpenCode's preserved
`prism-dev4-baseline` (`prism 0.1.0-dev.4`, 7,365,320 bytes, SHA-256 prefix
`88629775e72aed79`). Shared host, no CPU pinning; single-machine samples only.

**Reconciliation:** dev.4 shipped `release` = 7,365,320 bytes and `release-size`
(`opt-level = "s"`) = 5,975,224 bytes; the handover's "5.98 MB" was the size profile.
dev.4 tests: 87 core unit + 10 CLI integration (the "78" in the handover was the dev.3 baseline).

### Size and startup (`scripts/benchmark.py`, 10 warm-ups, 100 runs)

| Binary | Bytes | help median / p95 ms | list JSON median ms | doctor median ms | help RSS KiB |
|---|---:|---|---:|---:|---:|
| dev.4 release | 7,365,320 | 0.829 / 2.165 | 0.972 | 0.941 | 4,368 |
| dev.5 release (`3`) | 8,326,632 | 0.942 / 2.276 | 1.135 | 1.183 | 5,252 |
| dev.5 release-size (`s`) | 6,693,400 | 1.528 / 3.788 | 1.398 | 1.168 | 4,968 |

Regression: +961,312 bytes (+13.1 %), about +0.1–0.2 ms and +0.9 MiB on short
commands (new sandbox/installer/version/Modrinth code). Still far below the 100 ms /
20 MB indicative targets. `s` saves 19.6 % size but is slower here; keep `3`.

### Peak RSS of offline preparation (`scripts/profile_preparation.py`)

Latest release 26.3, 5,218 content files, one owned profiler root, alternating
binaries, 5 runs per round, 2 ms `/proc` sampling:

| Binary | Round 1 median (min–max) KiB | Round 2 median (min–max) KiB |
|---|---|---|
| dev.4 | 21,472 (20,932–21,852) | 22,580 (21,260–23,244) |
| dev.5 | 15,192 (13,932–15,964) | 14,084 (13,764–15,432) |

OpenCode's single-run 19,096 → 12,024 KiB (different root/state) is **confirmed in
direction and magnitude** (≈ −7 MiB, −33 %), not in absolute value. Cause: ordinary
reads skip the previous generation and JSON state streams through bounded readers
and writers. Peak now sits in verification and the commit write; the 3.7 MB record
duplicates absolute paths/URLs for two generations (next optimization; not changed
late in this milestone to avoid a record-schema change).

### Paired preparation (`scripts/compare_preparation.py --network`, 26.3, fresh roots, sequential)

| Step | dev.4 s / peak KiB | dev.5 s / peak KiB |
|---|---|---|
| Online preparation (1.23 GB logical) | 17.504 / 24,732 | 18.727 / 21,660 |
| Offline repair pass | 2.039 / 21,260 | 1.892 / 14,280 |
| Offline verified reuse | 1.937 / 25,968 | 1.879 / 14,216 |
| Allocated disk bytes | 1,249,820,672 | 1,249,824,768 (+1 verification record) |

Online throughput ≈ 66–70 MB/s (logical bytes / wall time); CDN and OS caches were
uncontrolled, so the 1.2 s online difference is not attributed to code. CPU
(user+sys) was 7.20 s vs 7.07 s.

### Progress rendering overhead

Offline preparation, 6 alternating runs each: `--progress` (piped) wall median
1.882 s, CPU 1.827 s; `--quiet` 1.942 s, CPU 1.840 s. No measurable overhead.

### Live loader preparation (single runs, isolated root, includes downloads)

| Workload | Wall s |
|---|---:|
| Quilt 0.30.2 + Vanilla 1.20.1 (fresh) | 17.3 |
| Quilt 0.30.2 + Vanilla 26.3 | 16.6 |
| NeoForge 26.3.0.118 (Vanilla cached) | 6.5 |
| Forge 66.1.9 on 26.3 (Vanilla cached) | 7.7 |
| NeoForge 21.1.268 + Vanilla 1.21.1 (fresh, full processor chain) | 18.8 |
| Forge 47.4.28 on 1.20.1 (processors, Vanilla cached) | 13.6 |

No idle/TUI/FPS measurements exist: the CLI has no idle state, there is no TUI, and no
game was launched.

## Final 0.1.0-dev.4 — same-session preserved dev.3 comparison

Production sources were frozen before both profiles were built. Same host/toolchain,
`scripts/benchmark.py`: 10 warmups + 100 process samples, sequential fixed order, one
compatible portable store, single GNU time RSS/CPU sample per command. Numbers include
process launch/wait; warm shared-host/OS caches and scheduling limit causal attribution.
Raw outputs were kept on the development machine and are not part of the repository.

| Binary | Bytes | Command | Median ms | P95 ms | Peak RSS KiB |
|---|---:|---|---:|---:|---:|
| preserved dev.3 | 6,752,648 | help | 0.840 | 1.298 | 4,136 |
| preserved dev.3 | 6,752,648 | list JSON | 0.934 | 1.764 | 5,060 |
| preserved dev.3 | 6,752,648 | doctor | 0.930 | 1.469 | 4,996 |
| dev.4 release (`3`) | 7,365,320 | help | 0.906 | 1.647 | 4,244 |
| dev.4 release | 7,365,320 | list JSON | 0.964 | 1.448 | 5,452 |
| dev.4 release | 7,365,320 | doctor | 0.969 | 1.430 | 5,336 |
| dev.4 release-size (`s`) | 5,975,224 | help | 0.853 | 1.464 | 4,244 |
| dev.4 release-size | 5,975,224 | list JSON | 1.079 | 1.619 | 5,592 |
| dev.4 release-size | 5,975,224 | doctor | 0.968 | 1.422 | 5,204 |

Release grew **612,672 bytes (+9.1%)**, to **7.02 MiB**. Additional loader/installation/
account/CLI code and OAuth crypto usage account for added scope; ring/zeroize/base64
reuse already-transitive versions. No D-Bus or rendering framework was added. Short
command RSS samples increased **108–392 KiB**. Help/list/doctor medians increased
**0.066/0.030/0.039 ms**, below timing noise sufficient for strong causal claims; report
the observed slower samples rather than claim no cost. All remain below indicative startup
targets. The size profile saves **1,390,096 bytes (18.9%)**, but list is slower and doctor nearly unchanged;
retain `opt-level=3` provisionally. Neither safety nor diagnostics were removed for size.

### Paired network/cache/preparation and disk

`compare_prefetch.py --network` uses separate empty caches with identical **26.3**
metadata: **5,216 objects / 612,742,368 bytes**. `compare_preparation.py --network`
separately measures the same release's full Vanilla layout, then controlled client
corruption/offline repair and a second unchanged offline preparation behind a dead proxy.

| Workload | dev.3 wall s / peak KiB / CPU user+system s | dev.4 wall s / peak KiB / CPU user+system s |
|---|---|---|
| Full prefetch | 12.369 / 17,332 / 1.36+1.45 | 12.575 / 18,440 / 1.41+1.45 |
| Vanilla preparation | 14.647 / 22,796 / 2.78+2.55 | 14.991 / 22,252 / 2.76+2.55 |
| Offline corruption repair | 1.868 / 12,524 / 1.21+0.56 | 1.826 / 18,496 / 1.24+0.50 |
| Unchanged offline reuse | 1.760 / 12,692 / 1.19+0.48 | 1.838 / 18,632 / 1.22+0.50 |

Prefetch throughput is **49.5/48.7 MB/s** end-to-end, not wire speed. Prefetch took
**+0.206 s (+1.7%)**, preparation **+0.344 s (+2.3%)**. Offline reuse was
**+0.078 s (+4.4%)** and its peak RSS **+5,940 KiB**. Current/previous large installation
records require extra bounded parsing/cloning/serialization; this rollback cost is explicit.
Initial preparation RSS fell **544 KiB**; prefetch RSS rose **1,108 KiB**. A separate earlier dev.4 run took **17.274 s**
vs dev.3 **15.139 s**, illustrating variation; the dedicated paired table is not used to
hide the slower sample. No memory or throughput guarantee is inferred from one run.

After first preparation: dev.3/dev.4 logical storage **1,228,630,946 / 1,228,631,000
bytes**, identical allocated **1,249,386,496 bytes**, **15,663 files** each. This includes
verified cache plus materialized copies, not Minecraft user worlds. Subsequent commits
retain one previous native generation and a larger previous-state record; no general
user-data snapshot. Full two-version Fabric test with upgrades used **2,508,222,195
logical bytes** before the owned temporary root was removed.

### New Fabric/live workloads

| Operation | 26.3 wall s / peak KiB | 1.20.1 wall s / peak KiB |
|---|---|---|
| Fabric overlay installation (Vanilla already cached) | 2.820 / 22,028 | 2.964 / 18,540 |
| Read-only offline verification | 0.619 / 12,948 | 0.678 / 10,656 |
| Offline loader-file corruption repair | 1.830 / 19,412 | 2.081 / 15,512 |
| Verified rollback after removal | 0.665 / 12,904 | 0.705 / 10,768 |

Official Java installation took **1.547 s / 43,864 KiB**, offline reuse **0.200 s /
43,768 KiB**; RSS includes the Java probe child JVM, not launcher-only idle RAM. Legacy
1.7.10/native preparation took **3.375 s / 17,892 KiB**. Controlled JDK fixture passed;
it is not Minecraft. Real client transfer resumed from **4,096 bytes**, **0.440 s**;
verified cache reuse **0.086 s**. These are single-run network/cache timings.

Short-command GNU CPU samples round to **0.00/0.00 s**, not proof of zero CPU.
No persistent production UI/login/game process exists to measure meaningful launcher
idle RAM/CPU or TUI startup; these remain **not measured**, not claimed within target.
No FPS, GPU or real authenticated Vanilla/Fabric launch conclusion is drawn.
