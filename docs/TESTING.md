# Testing and validation

## Tooling

### dev.13 checks
```sh
source ~/.local/share/prism-cli-dev/env.sh
PRISM_PTY_ROOT=<prepared root> PRISM_PTY_INSTANCE=<instance> \
  python3 scripts/validate.py --tools ~/.local/share/prism-cli-dev --require-audits
python3 scripts/check_workflows.py            # also part of validate.py (needs PyYAML)
python3 scripts/check_docs.py                 # documentation structure and links (also part of validate.py)
python3 scripts/test_install.py               # install.sh / uninstall.sh scenarios (part of validate.py)
python3 scripts/test_install.py --archive target/dist --source --network   # plus a real archive, a real source build, GitHub lookups
gitleaks git --redact .                        # full history (not part of validate.py)
```

- **Fuzzing** (bounded, stable toolchain, no coverage guidance; findings are written to `target/fuzz-findings/`):
  ```sh
  PRISM_FUZZ_SECONDS=30 cargo test --release -p tui-mc-core --lib \
    fuzzing::tests::campaign_all_targets -- --ignored --nocapture
  ```
  `PRISM_FUZZ_TARGET=<name>` restricts the run to one target. The coverage-guided harnesses are in `fuzz/` (nightly and cargo-fuzz; see fuzz/README.md).
- **Coverage** (cargo-llvm-cov 0.9.2; needs the `llvm-tools` component). Line and region coverage only: branch coverage needs nightly.
  ```sh
  T=~/.local/share/prism-cli-dev
  RUSTUP_HOME=$T/rustup CARGO_HOME=$T/cargo PATH=$T/bin:$T/cargo/bin:$PATH \
    cargo +stable-x86_64-unknown-linux-gnu llvm-cov --workspace --all-features --locked --summary-only
  ```
- **Release archive** (needs cargo-about 0.9.3 with `--features cli`, cargo-cyclonedx 0.5.10, readelf):
  ```sh
  python3 scripts/package_release.py --binary <tui-mc built with the official toolchain>
  ```
  Output goes to `target/dist/`. The script exits non-zero if any archive check, the checksum, determinism or the extracted-binary smoke test fails.
- **Public snapshot** (dry run of the working tree; real exports take `--commit <sha>`):
  ```sh
  python3 scripts/export_public.py --worktree --out target/public-export
  ```
  It exits non-zero on any secret, personal-data, hardware or private-path finding, or on a failed build or test of the snapshot.
- **Installer scenarios** (`scripts/test_install.py`): each runs with its own fake HOME, prefix and TMPDIR, with platform conditions simulated by PATH shims (`uname`, `getconf`, `ldd`, `cargo`, `rustc`). They cover:
  - dry run, archive install, reinstall, a custom prefix with a space, and a missing PATH entry;
  - a checksum mismatch, path traversal, symbolic links, extra files, a missing LICENSE and a wrong top directory;
  - an unsupported architecture, old glibc, musl, a non-Linux system, missing or old Rust;
  - refusal to overwrite an unrelated executable, and `--force`;
  - Ctrl-C during a build;
  - uninstall (dry run, real, a changed file, nothing installed), and preservation of launcher data under both directory names;
  - the installed `tui-mc` opening the TUI in a pseudo-terminal and printing help without one.

  ShellCheck runs when it is installed.
- **Report redaction:** `cargo test -p tui-mc-core report::` covers adversarial inputs (tokens, URLs with credentials, e-mails, IPv4/IPv6, home paths, user and host names, escape sequences, oversized fields) and checks that files are never overwritten. `cargo test -p tui-mc-launcher bug_report` covers the TUI flow.

### dev.12 checks
- **Core:**
  - `launch_edit`: argument splitting and joining; edits preserving keys and the header; stale-edit refusal; validation; held lock; first-file creation; instance overlays; saved settings reaching the built launch arguments (test-only session, nothing launched).
  - `cache_clean`: safe and unreferenced files only; recent files skipped; held object lock, changed file, symbolic link and tampered path refused.
  - Resolver: `unsafe_provider_metadata_blocks_one_project_and_planning_continues`, `cyclic_dependencies_resolve_once_each`.
  - Downloads: `metadata_requests_never_wait_behind_file_transfers` (failed before the fix).
- **TUI (TestBackend):**
  - `launch_settings_are_staged_validated_and_saved`;
  - `storage_cleanup_previews_confirms_and_removes_only_cache_files`;
  - `modpack_rollback_is_previewed_confirmed_and_keeps_user_files` (overrides-only fixture packs, stale preview);
  - `home_organization_sorts_groups_and_persists` (damaged record, escapes, filter, mouse, restart, 300 instances);
  - `dev11_review_findings_stay_fixed` and `failed_selection_saves_are_reported_once_per_change` (review F1–F11, S3);
  - `french_renders_every_screen_within_narrow_layouts` (every workspace screen, every Settings category and help, at 50×16, 80×24, 120×32);
  - `appearance_explains_terminal_zoom…` kept;
  - opt-in benchmark `bench_home_large_list`.
- **Real PTY (gate), 3 new checks:**
  - launch settings: a global default saved and inherited after a restart; an instance override saved, then inherited values restored;
  - Home organization from two concurrent sessions, merged and kept after a restart;
  - the cache cleanup preview.
- **Not covered by the gate:** modpack update and rollback are exercised by the TestBackend test with fixtures and by a live `modpack update --dry-run` (docs/BENCHMARKS.md). A real-terminal modpack check needs a previous archive created through Modrinth.
- **Localization:** catalogs complete with matching placeholders, keys used in the source, fallback and plurals (existing tests), French layouts (above).

### dev.11 checks
- **TUI (TestBackend):** 52 tests, 7 new:
  - `home_is_the_first_screen_and_create_is_always_the_last_entry`: start screen, title, real instances, Create last, keys n/s/a/t, filter, Enter opens the workspace, sidebar contents, Esc Home, 303-entry list;
  - `escape_layers_and_tasks_survive_switching_instances`: dialog, then text field, then Home; tasks keep their instance across switches; workspace and global task views; stale results dropped;
  - `creation_validates_and_creates_only_after_confirmation`: identifier suggestion, duplicates, invalid ids, version types, a stale loader list ignored, confirmation, nothing created on refusal, CurseForge unavailable;
  - `language_switches_immediately_and_survives_restarts`: French at once and after a restart; narrow terminals; unknown value falls back;
  - `concurrent_processes_keep_each_others_preferences`: two processes, two different preferences, both kept; unknown keys kept;
  - `controls_rebinding_is_validated_before_saving`: conflicts and reserved keys refused; rebinding through Settings;
  - `wide_and_accented_names_fit_on_home`: CJK and accents at 40, 60 and 120 columns.
- **Updated tests:** the shader editor test covers apply / discard / stay and Escape to Home; the earlier tests follow the new navigation.
- **i18n:** catalog validity and completeness, placeholder equality, every `t("…")` key present in English, fallback and plural rules.
- **Core:**
  - metadata cache: cacheability, expiry and revalidation, bounds and eviction, shared in-flight gate;
  - history: PID reuse, a different process start time, reboot, live session;
  - Quick Play: `--server=` and `--port=` forms;
  - keybinding alias.
- **Live, opt-in** (`cargo test -p tui-mc-core live_shared_cache -- --ignored --nocapture`): plans the most downloaded Fabric mods for 1.20.1 in 5, 25, 50 and 100 project selections, first and repeated, plus an uncached control, and prints the requests actually sent.
- **Real PTY** (`scripts/tui_pty.py`): 32 checks, covering:
  - Home as the first usable frame, Home contents, Home keys (n, s, a, t), Enter to the workspace and Esc back;
  - typing, then Escape, then Home;
  - French after a restart;
  - the earlier checks (24 restart combinations, overrides never saved, selections restored, quit paths, panic restore).
  - Latency is measured on Home (↑↓) and in the workspace (screen switches).

### dev.11 final fixes
- **Installed-content refresh** (TestBackend, offline, real core transactions through local imports):
  - `installed_content_appears_without_restarting`: Browse shown, then Mods; several installs while Mods is visible (selection kept, one scan per completion); two concurrent installs (one refused by the instance lock, the list shows exactly what was committed); Overview counters; Home during an install; disable and remove; a failed install.
  - `refreshes_never_apply_to_the_wrong_instance_or_an_older_read`: switching instances during an install; older and other-instance reads dropped; only the affected kind invalidated (resource packs, shader packs).
  - `failed_cancelled_and_partial_batches_invalidate_and_finish_their_selection`.
- **Real PTY** (gate): "installed content appears without a restart": a local import that finishes while Browse is shown, then Mods; and one while Mods is shown. It fails with the binary before the fix.
- **Live, opt-in** (`scripts/tui_refresh_live.py <binary>`, network): your reported steps with real Modrinth installs in isolated roots, scenarios A–E. A: Mods, Browse, batch, Mods. B: Mods visible at completion. C: Home and another instance during the install. D: Home, then the same instance. E: a single install with Browse's Installed mark.
- **Text size:** `appearance_explains_terminal_zoom_instead_of_a_fake_text_size_setting`: Konsole, tmux, SSH and other terminals; lines fit the panel in English and French; Appearance keeps exactly its three settings.

### dev.10 checks
```sh
cargo test -p tui-mc-core --lib -- content        # policies, approvals, exceptions, multi-conflict reports, large graphs
PRISM_PLAN_BENCH=1 cargo test --release -p tui-mc-core --lib -- large_selections --nocapture
cargo test -p tui-mc-launcher --bin tui-mc -- tui       # review, persistent selections, history, datapack screen, restarts
python3 scripts/tui_pty.py target/release/tui-mc  # adds restart checks for selections/history and selection restore
```
- **Policies:** a deterministic JEI → MezzConfig fixture (the owner's 26.3 case); a 24-project selection with one beta-only project; one-time and persistent exceptions; approvals bound to the fingerprint (a tampered plan is refused).
- **Conflicts:** five independent kinds in one report (complete); a provider timeout marks the report incomplete; JSON shape.
- **Scale:** 100 and 250 projects with shared libraries: one version list per project, deterministic plans and fingerprints.
- **Persistence:** real restarts through `start`; two processes saving at once (merged); corrupt files kept aside; history interruption and retention.
- **Live (Modrinth, scratch copies of the owner's instances):** JEI + Sodium on 26.3 Fabric under Prefer Release (one review, one approval, installed), Strict Release with four independent problems, `--allow-prerelease … --remember`, and Nvidium with `--approve-prerelease`.

### dev.9 checks
```sh
python3 scripts/validate.py --tools ~/.local/share/prism-cli-dev --require-audits   # full gate
cargo test -p tui-mc-core --lib -- quickplay dns servers worlds datapacks resourcepacks downloads content::tests::batch
cargo test -p tui-mc-launcher --bin tui-mc -- tui           # density, join, pause/resume, packs, keybindings
PRISM_TUI_BENCH=1 cargo test --release -p tui-mc-launcher --bin tui-mc -- bench_large --nocapture
# Real official client JARs for legacy join detection (opt-in):
PRISM_REAL_CLIENT_JARS=a.jar:b.jar PRISM_REAL_CLIENT_EXPECT=1:0 cargo test -p tui-mc-core --lib -- real_client
```
- **Quick Play:**
  - Arguments are built from the exact rule shapes of the official 1.20.1, 1.21.1 and 26.3 metadata.
  - The world folder is passed as one argument, including spaces, Unicode and shell metacharacters.
  - Only the requested feature is enabled, and a missing argument is refused.
  - Legacy `--server/--port` detection is checked against real 1.7.10, 1.12.2, 1.16.5 and 1.20.1 JARs.
  - An end-to-end dry run was done on a prepared 1.12.2 instance.
- **DNS:** a fixture nameserver checks stray-id replies, NXDOMAIN, SERVFAIL, truncation, "." targets, compression loops, explicit ports, timeouts and cancellation. A status check follows SRV to a local stand-in.
- **`session.lock`:** a separate process holds a POSIX lock (as Java does) and every change is refused; listing still works.
- **Pause/resume:**
  - a 2 MB transfer is paused mid-stream, keeping its prefix and validator, then resumed with Range + If-Range;
  - a changed remote file is refused;
  - TUI states: pausing → paused → resumed; non-pausable tasks; cancel while paused.
- **Density:** every screen renders at 6 sizes in each density; mouse row mapping and PageDown are checked per density; selection is preserved; small terminals fall back; the setting persists.
- **Packs, backups, datapacks, transfers:**
  - resource-pack `set_order`: atomic, stale-refusal, built-ins kept;
  - backup retention: automatic only, opt-in manual, worlds locked by another process skipped;
  - datapacks: import, enable/disable, recoverable removal, hostile archives;
  - transfers: copy, verified move with backup, links refused.

### dev.8 checks
```sh
python3 scripts/validate.py --tools ~/.local/share/prism-cli-dev --require-audits   # full gate
cargo test -p tui-mc-core --lib -- content::tests::batch nbt worlds servers crash prism_export downloads
cargo test -p tui-mc-launcher --bin tui-mc -- tui        # selection, batch, keybindings, console, worlds
python3 scripts/tui_pty.py target/release/tui-mc    # 21 checks incl. Ctrl-Enter (CSI 13;5u), protocol pop, and 24 real restarts checking theme/border/density persistence
```
- **Batch planner:** shared and deduplicated dependencies, conflicting exact pins, duplicate or conflicting selections, unknown projects, mixed channels, already-installed skips, cancellation and mid-apply rollback with existing content preserved.
- **Live Modrinth checks (scratch root only):** a batch install of 4 mods; a re-run that skips them; a mixed batch.
- **Live console:** validated with a controlled stand-in (a process record marked running while the process lock is held, with appended lines) and with existing logs. No game runs.
- **Server status:** tested against local stand-in servers in Rust and Python. No public server is contacted.
- **Redirects:** local fixtures cover a legitimate relative redirect, a loop, too many hops, an unlisted host, credentials, a downgrade, private and loopback targets, and the address-classification tables.

### Persistent tools (dev.5)

The Fedora toolchain lacks rustfmt/clippy (packaged), cargo-audit (not packaged),
cargo-deny and gitleaks (packaged). Two supported setups:

```sh
# Non-privileged, reproducible (default dir ~/.local/share/prism-cli-dev, ~700 MB):
python3 scripts/dev_tools.py install     # pinned: cargo-audit 0.23.0, cargo-deny 0.22.2,
                                          # gitleaks 8.30.1 (SHA-256 verified), private
                                          # rustup stable with rustfmt+clippy if needed
python3 scripts/dev_tools.py check
python3 scripts/validate.py --tools ~/.local/share/prism-cli-dev --require-audits

# Privileged alternative (owner decision): sudo dnf install rustfmt clippy cargo-deny gitleaks
# then: cargo install --locked cargo-audit --version 0.23.0
```

The script never edits shell profiles or the default toolchain; `env.sh` in the tool
directory can be sourced per shell. Benchmark/live scripts honour `PRISM_BENCH_TMP`
instead of `/tmp/opencode`.

### dev.7 checks

```sh
python3 scripts/tui_pty.py target/release/tui-mc        # real PTY: startup, latency, idle CPU/RSS, resize, quit, panic restore, preference persistence across restarts
cargo test -p tui-mc-launcher --bin tui-mc tui                # Ratatui TestBackend rendering + key/mouse flows + editor model
CARGO_TARGET_DIR=target/cli-only cargo build --release --no-default-features
PRISM_SMOKE_BIN=target/cli-only/release/tui-mc python3 scripts/smoke.py
```

`validate.py` now also runs Clippy without default features, builds the CLI-only binary,
smoke-tests both binaries and runs the TUI PTY harness.

### dev.6 checks

```sh
# Full gate now also builds the release-size profile and runs 95 smoke checks:
PRISM_PTY_ROOT=<isolated root> PRISM_PTY_INSTANCE=<prepared instance> \
  python3 scripts/validate.py --tools ~/.local/share/prism-cli-dev --require-audits
# Real shader packs (downloaded, never committed; licenses do not permit redistribution):
PRISM_REAL_SHADER_PACKS=<dir with Photon/Complementary/Solas .zip> \
  cargo test -p tui-mc-core real_shader_packs -- --nocapture
# Lossless schema-1 → schema-2 installation record migration on a real record:
PRISM_REAL_INSTALLATION_RECORD=<dev.5 .prism-installation.json> \
  cargo test -p tui-mc-core real_record_compaction -- --nocapture
# Content workload timings (ms resolution, GNU time peak RSS):
python3 scripts/bench_content.py target/release/tui-mc --root <root> --runs 5 "label=<args>" ...
```

Unit tests use an in-memory `ContentProvider` with files placed in the verified cache, so
install/update/rollback/transaction/recovery tests need no network. Live Modrinth tests
(mods, shaders, resource packs, two real modpacks, interruption) were run live during development (they need the network and are not part of the default test run).

### dev.5 opt-in real-environment checks

```sh
# PTY progress (needs an isolated root with a prepared instance):
PRISM_PTY_ROOT=/path/root PRISM_PTY_INSTANCE=id python3 scripts/validate.py --tools ...
python3 scripts/progress_pty.py target/release/tui-mc --root /path/root --instance id
# Real Secret Service with a synthetic, uniquely namespaced credential (always deleted):
PRISM_REAL_SECRET_SERVICE=available cargo test -p tui-mc-core real_secret_service -- --nocapture
PRISM_REAL_SECRET_SERVICE=unavailable DBUS_SESSION_BUS_ADDRESS=unix:path=/nonexistent \
  cargo test -p tui-mc-core real_secret_service
# Locked keyring (manual, owner only): lock the wallet in KWalletManager, run the
# "available" test and expect a Secret Service error, not a prompt-free success.
# Peak RSS (owned profiler root):
python3 scripts/profile_preparation.py target/release/tui-mc --root DIR --setup-network
python3 scripts/profile_preparation.py target/release/tui-mc --root DIR --runs 5
```

The bubblewrap confinement unit test runs whenever `bwrap` works and skips with a
message otherwise. Forge/NeoForge/Quilt/Modrinth live checks are manual (network).


- Stable Rust 1.100+, `rustfmt`, `clippy`.
- Python 3.11+ for repository tools (stdlib only).
- `cargo-audit` and `cargo-deny` for required dependency gates; `gitleaks` recommended for secret scans.

The initial Fedora toolchain lacked formatter/linter/audit tools. Validation uses isolated tools under `/tmp/opencode`, without root or default-toolchain changes.

```sh
python3 scripts/validate.py --require-audits
```

This runs the registry drift guard, Python registry tests, formatting and format check, all-target/all-feature compilation, strict Clippy, all-feature and no-default-feature workspace tests, available audits/secret scan, locked release build and real release smoke tests. Without `--require-audits`, absent audit tools are explicitly reported Not run. No Cargo feature flags are currently defined; the feature matrix is a future guard.

Manual equivalent:

```sh
python3 scripts/sync_features.py --check
python3 -m unittest discover -s tests -v
cargo fmt --all
cargo fmt --all -- --check
cargo check --workspace --all-targets --all-features --locked
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --all-features --locked
cargo test --workspace --no-default-features --locked
cargo audit
cargo deny check
cargo build --workspace --release --locked
python3 scripts/smoke.py
git diff --check
```

## Coverage and limitations

Core unit tests cover injected environment/path policy, default/corrupt/future/unknown configuration, serialization roundtrips, no-overwrite publication, oversized/non-UTF8 documents, portable IDs/traversal/device names, Unicode/display names, duplicate creation, incomplete/mismatched records and existing symlinks on Unix. CLI unit tests validate argument definitions/conflicts. Real local CLI integration tests cover help/version/read-only behavior, init/create/info/list, JSON/quiet streams and exit codes, dry-run, corrupt-config recovery and concurrent creation. Python tests ensure all kinds of specification content survive registry generation and stale/missing evidence fails.

Release smoke tests use isolated portable roots, spaces/Unicode, invalid arguments and recovery; no personal accounts or downloads. Real account/gameplay, general old-schema migration, user backups and TUI navigation/resize remain untested/unimplemented. Installation pointer rollback has separate local/live coverage below.

## dev.4 progress/accounts/Fabric regressions

New tests cover concurrent coalesced progress/cache counts, JVM override rejection,
read-only installation status/verification, effective config validation, typed detached
forwarding, canonical runtime aliases, Secret Service helper stdin transport/unavailable
backend/timeout reaping, metadata without tokens, PKCE RFC vector/state, callback
denial/duplicates/expiry/cancellation, local code/device exchange and refresh retention/
rotation/errors. These are **local mocks**, not Microsoft/Secret Service service approval.
Killed Fabric workers at candidate/committed checkpoints establish old-or-complete-new
pointer recovery; failures/cancellation/concurrent locks preserve committed state.

```sh
python3 scripts/fabric_live.py --network
cargo build --workspace --profile release-size --locked
python3 scripts/benchmark.py /path/to/preserved-dev3 target/release/tui-mc target/release-size/tui-mc
python3 scripts/compare_prefetch.py --network /path/to/preserved-dev3 target/release/tui-mc
python3 scripts/compare_preparation.py --network /path/to/preserved-dev3 target/release/tui-mc
```

The opt-in Fabric script dynamically resolves latest Minecraft plus explicit 1.20.1,
prepares Vanilla/Fabric, independently hashes files, corrupts a test-owned loader JAR,
repairs offline behind an unusable proxy, removes/rolls back/upgrades the loader,
checks preserved user files/no implicit Fabric API and confirms gameplay is blocked.
Temporary roots are isolated under `/tmp/opencode`. It never touches owner instances.

GitHub Actions is configured for Linux/Windows/macOS but a local Linux run cannot establish hosted CI success or support on other platforms. Real game/auth/loader/Prism integration tests must be added as those milestones become available. Record fixtures and test prerequisites without committing proprietary game files or secrets.

## Phase 0 independent-review and Phase 1 additions

The independent review before Phase 1 added real subprocess kill/recovery tests at five creation checkpoints, ordinary-error cleanup, safe unexpected-content/legacy preservation, late destination and live-lock races, read-only concurrent readers, explicit inherited-lock release and corrupt/empty metadata/configuration regressions. The subprocess helper test is counted as an executed helper, not as a separate external integration claim.

Download unit tests use an actual loopback HTTP fixture (test-only HTTP permission is not compiled into production): interrupted response and byte-range resumption, ignored/invalid ranges, cancellation with flushed-prefix reuse, duplicate suppression, verified corrupt-cache repair, permanent HTTP errors, size bounds and production HTTPS policy. Version tests cover bounded/duplicate/foreign-host metadata, offline SHA-1 verification, unsafe library paths and explicit unsupported rules. Java tests cover parsed legacy/current properties, exact-major/architecture selection and a real temporary executable probe with deduplication. They are not real Minecraft, authentication or managed-runtime installation tests.

The Linux CLI integration regression sends SIGTERM to a running Java probe, checks structured cancellation/exit 130, and verifies the child was killed and reaped; it passed 20 repeated final-code runs. Separate actual-release smoke checks also passed for SIGINT, SIGTERM and SIGHUP. These are not forced-termination guarantees (SIGKILL cannot run cleanup). Native Windows/macOS signal behavior remains unvalidated.

Opt-in real integration checks (not ordinary CI; require network plus a compatible installed Java and download one official client into temporary storage):

```sh
python3 scripts/live_smoke.py --network
```

This runs eight real release commands against the dynamic official index, hash-bound metadata/offline cache, Java discovery/test/resolution, a resumed-or-restarted client download with independent size/SHA-1 verification and a verified cache hit. Output reports the actual resumed offset. It does not authenticate, install or launch Minecraft. No proprietary client file is retained in the repository or redistributed. For broader cache integration run `version fetch <id> --libraries --assets` in an isolated root.

## dev.3 runtime/preparation/engine tests

Runtime tests cover confined manifest links/cycles, verified offline staging/repair,
active shared leases vs removal, and actual killed installers at staged/copied/validated/
published checkpoints. Native ZIP tests reject traversal, Windows aliases, links, special
types, duplicate names and compression bombs. Preparation fixtures cover client/libraries,
virtual/resources layouts, native fingerprints, offline corruption repair, spaces/Unicode,
unknown placeholders, custom-resource preservation and bounded async future size.

Controlled child tests cover nonzero exit/crash/history/redaction, concurrent instance
exclusion, cancellation, graceful/confirmed-force stop, malformed control requests,
separate supervisor control and inherited-pipe drain bounds. Console tests cover invalid
UTF-8, long/partial lines, bounded retention, filtering/follow cancellation and crash files.
These are not authenticated Minecraft tests. Production has no synthetic-provider switch.

```sh
python3 scripts/phase1_live.py --network --legacy --java-fixture
```

This explicitly downloads an official runtime, dynamically prepares the latest release,
independently hashes every prepared/native file, corrupts a test-owned client and repairs
offline with an unusable proxy, prepares the legacy 1.7.10 fixture, and confirms production
launch refuses missing authentication. `--java-fixture` uses the installed verified JDK's
compiler/runtime to execute a local fixture through the real builder/supervisor, including
custom JVM/environment arguments and redaction. The Rust JDK test is ignored by default
because it requires explicit `PRISM_TEST_JAVA` and `PRISM_TEST_JAVAC`; the live script
provides them and executes it explicitly. No Minecraft authentication/game request uses
synthetic credentials. Runtime probe RSS includes a JVM child and is not launcher idle RAM.
