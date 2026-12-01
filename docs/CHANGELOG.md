# Changelog

## 0.1.0-dev.13 — experimental (public pre-alpha preparation; nothing published)

### Minecraft's game files are not downloaded (temporary restriction)
- **What:** until Microsoft sign-in and ownership verification exist, this build refuses to download Minecraft's client, libraries and assets.
- **Where it is enforced:** in the core (`game_files`), before anything is created, locked or downloaded:
  - preparation, repair, and loader installation, change or removal;
  - creating with a loader or "Prepare now", modpacks with a loader, Prism imports with a loader;
  - `version fetch`.
- **Second line of defence:** the download manager refuses those hosts and objects.
- **No bypass:** there is no environment variable or option to lift it.
- **Messages:** in English and French. The JSON error code is `game_files_restricted`.
- **Unaffected:** metadata, metadata-only instances, Java runtimes, Modrinth search, resource packs and datapacks, worlds, servers, settings, local inspection, and content management on instances prepared earlier.
- **Tests:** the engine stays tested on synthetic fixtures. New regression tests cover the core, CLI and TUI routes. The progress PTY harness now measures verification.

### Owner decisions applied (identity, license, publication)
- **Renamed to TUI MC Launcher:**
  - **executable:** `tui-mc` (was `prism`);
  - **packages:** `tui-mc-launcher` and `tui-mc-core`;
  - **data namespace:** `tui-mc-launcher`.
- **Existing data stays visible:** legacy `prism-cli` directories are used while no new ones exist, and `tui-mc doctor` reports it. Nothing is moved.
- **Kept for compatibility:**
  - `.prism*` metadata files inside instances;
  - the former variables `PRISM_TUI_ASCII` and `PRISM_TUI_KEYBOARD`, now `TUI_MC_ASCII` and `TUI_MC_KEYBOARD`.
- **Prism Launcher import and export** keep their names (`tui-mc import prism`).
- **Licensed under MIT** (`LICENSE`, Copyright (c) 2026 Xyssaf). Cargo metadata declares the license, the author and the repository `https://github.com/issafalame-sudo/Tui-MC-luncher`. About, Report a bug (`o` opens the issue page after a confirmation) and the docs use that repository.
- **User-Agent:** now `tui-mc-launcher/<version> (+<repository>)`.
- **Public snapshot:** `scripts/export_public.py` exports an exact commit as an audited snapshot (no Git metadata, private records excluded, scanned, built and tested on its own). The publication procedure no longer involves the private history.
- **Release archives:**
  - named `tui-mc-launcher-<version>-x86_64-linux.tar.gz`;
  - include `LICENSE`;
  - their documentation links are rewritten to work inside the archive.
- **Hardware details removed:** the test machine's GPU model was replaced by synthetic test data, and its CPU model by a hardware class in BENCHMARKS.

### Added
- **Report a bug** (TUI: `b` on Home, Settings › Advanced, `r` on About) and **`prism doctor report`**: a privacy-sanitized diagnostic report built by one core service (`prism_core::report`).
  - **Shown first:** a full preview.
  - **Optional additions:** Java runtimes (`p` / `--java`); instance names (`n` / `--instance-names`) after a confirmation.
  - **Export:** to a new file only (`e` / `--output`); an existing file is never replaced.
  - **Issue tracker:** opens only when a repository URL was configured at build time, after a confirmation.
  - **Nothing is sent.**
- **Fuzzing:**
  - ten fuzz targets for untrusted input: NBT, `.mrpack` archives and indexes, mod jars, shader properties, Prism `instance.cfg`, settings TOML, pack and server JSON, provider JSON, crash logs;
  - a bounded stable-toolchain mutation campaign;
  - cargo-fuzz harnesses (`fuzz/`, nightly).
- **Release tooling:**
  - `scripts/package_release.py`: allow-listed Linux archive, third-party notices (cargo-about), CycloneDX SBOM, `SHA256SUMS`, archive re-verification, extracted-binary smoke test, glibc requirement check;
  - `docs/INSTALL.md`.
- **GitHub files** (never run):
  - workflows: CodeQL, fuzz, coverage, manual draft release with provenance attestation; a CI hardening and a Linux PTY job;
  - Dependabot;
  - issue and PR templates;
  - `scripts/check_workflows.py` (pinned SHAs, permissions, timeouts, no expression interpolation in scripts).
- **Documentation:**
  - a public README and SECURITY policy (GitHub private vulnerability reporting); docs/TESTER-GUIDE.md; tester and contributor sections in CONTRIBUTING.md;
  - release-management records (publication audit, release decisions and checklist, GitHub setup), kept in the private development repository;
  - draft release notes for 0.1.0-pre-alpha.1;
  - the previous developer README became the private development notes.

### Added (installation)
- **`install.sh`:** installs `tui-mc` into `~/.local/bin` (or `--prefix`).
  - **Release first:** it prefers a published GitHub Release that matches the system (x86_64, glibc 2.34+), verified by SHA-256 and an archive allow-list before anything runs. `--pre-alpha` and `--release TAG` select one.
  - **Source fallback:** `cargo build --release --locked`, offered only explicitly, with per-distribution instructions for missing prerequisites.
  - **Safety:** atomic installation, interruption-safe; it never replaces an unrelated `tui-mc` without `--force`.
  - **Never:** sudo, system packages, shell-file edits, or touching launcher data.
- **`uninstall.sh`:** removes only the recorded, unchanged executable and its record (dry run available), and lists the launcher data it keeps.
- **Scenario harness:** `scripts/test_install.py`, part of the gate and CI.

### Changed
- **Repository structure:**
  - `README.md` is the only Markdown file at the repository root; all other documentation lives in `docs/` (the install guide moved from `packaging/` to `docs/INSTALL.md`);
  - GitHub finds `docs/SECURITY.md` and `docs/CONTRIBUTING.md` there;
  - `scripts/check_docs.py` checks the structure, every relative link, and every `docs/` path named in source, scripts and workflows;
  - the public snapshot (`scripts/export_public.py`) leaves out the private specification, the feature-register tooling, development reviews and validation reports, the roadmap and design notes.
- **Bare `tui-mc`** opens the TUI in an interactive terminal (like `tui-mc tui`); from a script, a pipe, `TERM=dumb`, or with `--json`/`--quiet`, it prints the help instead.
- **Command-line help** no longer advertises the temporarily restricted commands as examples, and each restricted command says so in its own help.
- **Task titles are localized** (English and French). Tasks carry a typed kind, and the history records a stable operation name for it.
- **Text fields** accept up to 16 KiB and warn instead of silently truncating.

### Fixed (independent review of dev.12, a maintainers' development report)
- **Cache cleanup:**
  - it could delete files that generated loader installations or locally imported content depend on, and the previous versions kept for rollback (F1, F4);
  - it could race with an install in progress (F2): installs now take a shared cache lock, and cleanup an exclusive one.
- **JVM arguments:** options that run commands or load code (`-XX:OnOutOfMemoryError`, agents, `-XX:VMOptionsFile`…) and heap-size aliases are refused in launch settings and Prism imports (F3).
- **Settings comments:** saving a settings file with comments inside tables now keeps a copy of the original (F5).
- **CLI output:** text that comes from files and providers is printed without terminal control characters (F7).
- **Global launch settings:** an edit that would make an existing instance's settings invalid is refused (F8).
- **Missing instances:** `instance prepare` and loader changes on a missing instance no longer create the cache directory (a regression found by the integration tests during dev.13).
- **Test flake:** a credential-helper timeout test failed under slow coverage builds.

## 0.1.0-dev.12 — experimental (Phase 1 incomplete; feature completion before a public pre-alpha)

### Added
- **Global launch settings in the TUI.**
  - **Settings › Minecraft defaults** is an editor for `config.toml [launch]`: Java, minimum and maximum memory (`4G`, `4096M`), JVM and game arguments (shell-like quoting), window size, fullscreen.
  - **Editing:** edits are staged; `a` applies, `d` discards, `r` returns a field to its default, and leaving asks apply / discard / stay.
  - **Saving:** validated by the launcher's own rules, under a lock, refusing a field changed elsewhere since editing began, written atomically; other keys and the header comment are kept.
  - **Memory warnings** are advice, never refusals.
- **Settings › Java:**
  - choose the default Java (automatic, or a probed runtime; managed ones marked) and verify it;
  - install or repair the official runtime a Minecraft version needs (the same core path as `prism java install`);
  - a warning explains what a fixed Java means.
- **Instance settings:**
  - every launch override, with each value marked inherited, this instance, automatic, or unsaved;
  - `r` inherits one field, `R` restores all (the old file is kept);
  - mod installation policy and automatic world backups (before launch, after a session, interval, kept count, maximum age), saved under the instance lock with a stale check.
- **Cache management:**
  - Settings › Storage measures every storage area and previews a cleanup of the download cache in four categories: incomplete downloads, files no instance uses, copies of installed game files, cached version lists. Each category says what removing it means; confirmation is required.
  - `prism cache status` and `prism cache clean [--include …] [--dry-run] --yes` do the same from the CLI.
  - Never removed: instances, worlds, backups, credentials, shared game files and Java runtimes.
  - Every file is re-checked before removal: no symbolic links, unchanged since the preview, not recent, not being downloaded, still unreferenced.
- **Modpack updates and rollback from the Overview:**
  - `u` lists the pack's versions for the instance's Minecraft version; `b` rolls back to the previous version.
  - Both preview every change (files added, updated, removed; overrides; what is kept) and apply after `y`, through the core engine (stale previews refused, changes journaled).
  - Updates that change the mod loader are left to `prism modpack update`.
- **Home organization**, with the outlined title, subtitle and rounded panel unchanged:
  - sort by name, manual order, Minecraft version, loader, last played, play time or creation date (`o`);
  - favorites listed first (`f`); groups (`m`; the filter matches them); built-in icons with ASCII fallbacks (`i`); manual moves (`K`/`J`);
  - kept by instance id in `<data>/tui/organization.json`, with changes from several launcher sessions merged.
- **French:** the TUI's remaining English text moved into the catalogs (1,251 keys per language): the review, conflicts, task results, worlds, servers, datapacks, resource packs, shaders, console, dialogs, notes and help descriptions. Exceptions are listed in docs/LOCALIZATION.md.
- **Pre-alpha readiness assessment:** what a public technical preview still needs, by owner decision, external account, missing work and blockers.

### Fixed (independent review of dev.11; see a maintainers' development report)
- **Wrong instance:**
  - A shader-pack analysis finishing after switching instance could open (and apply to) the other instance's settings.
  - A resource-pack order listing could open over another workspace.
- **Paused batches:** cancelling a paused batch kept its one-time exceptions and wrongly said nothing had been applied. Committed kinds now leave the selection when the batch pauses.
- **Reviews over another instance:** a review shown over another instance's workspace closed silently on `e`/`p`/`x` and kept its exceptions.
- **Local `.mrpack` preview:** a late preview of another file could confirm the wrong pack.
- **Failed selection saves** were retried on every key and progress tick.
- **Shader selection** did not refresh the Shaders screen.
- **Create form:** any creation finishing wiped the form being typed.
- **History:** "Clear history" replaced a newer-schema history file.
- **Preferences:** saving replaced values written by a newer version.
- **Applied updates** were still announced as available.
- **Cache 304:** a 304 after cache eviction failed the request.
- **Placeholders:** a value containing a placeholder was filled twice.
- **Interrupted tasks:** an unreadable `/proc` entry marked another launcher's tasks interrupted.
- **Downloads:** metadata requests (searches, version lists) waited behind large file downloads; they now have their own connection limit.

### Fixed (found during dev.12)
- **One unreadable instance record hid every instance on Home:** readable instances are listed and the others reported.
- **Fresh install:** the first saved global setting failed when the configuration directory did not exist yet.
- **Background-task language:** messages composed in background tasks ignored the interface language.
- **Crash advice** named a launch setting that does not exist (`max_memory_mib`; it is `max_ram_mib`).
- **Settings › Minecraft defaults** read `config.toml` while drawing every frame.

### Changed
- **Resolver:** an unsafe identifier or file name in provider metadata blocks only that project (new `InvalidMetadata` diagnostic); planning continues and reports independent problems together.
- **Help overlay:** shows action descriptions in the interface language.

## 0.1.0-dev.11 — experimental (Phase 1 incomplete; Home, workspaces, creation, settings, languages, shared metadata cache)

### Added
- **Home startup screen** (`prism tui`):
  - a large "TUI LAUNCHER" title, always on one horizontal line:
    - from 92 columns: an outlined, shadowed block face (accent strokes, dim outline);
    - from 66 columns, or with ASCII borders: a plain 5-row block face (`#` in ASCII);
    - narrower or short terminals: one spaced line;
  - a letter-spaced, bold subtitle, separated from the title;
  - the user's real instances in a rounded card ("Your instances"; `+-|` with ASCII borders): status, version, loader, warnings, and a second line in Comfortable and Spacious;
  - the card fits its entries, is padded when space allows, and puts **+ Create instance** below a divider (when everything fits) with the page position in its lower border;
  - **+ Create instance** is always the last entry;
  - keys: Enter opens a workspace (never launches), `n` creates, `s` Settings, `a` About, `t` every task, `/` filter, `?` help, `q` quit;
  - mouse: a click selects, a second click opens;
  - a global task indicator.
- **Instance workspace.**
  - **Header:** instance, version, loader, status, tasks here and elsewhere, login state.
  - **Sidebar:** instance screens only: 1 Overview · 2 Mods · 3 Browse Modrinth · 4 Shaders · 5 Resource packs · 6 Worlds · 7 Servers · 8 Console · 9 Tasks · 0 Selection · `,` Instance settings. Mods and Resource packs, and Worlds and Servers, are now separate entries over the same screens.
  - **Overview:** details, content counts, memory and Java, verification, playtime, recent launches, this instance's tasks; Launch, Stop, Prepare, Verify, Repair, Open folder, Rename, Duplicate, **Export** (new in the TUI: Prism instance zip or folder) and Delete.
  - **Instance settings:** maximum memory, the instance's own mod policy (or inherit), and restoring inherited launch settings (the old file is kept aside). Each value is marked inherited or set by this instance.
- **Navigation model** (`tui/nav.rs`): an explicit route. Escape closes dialogs, then text fields, then nested views, then asks about unsaved shader settings (apply / discard / stay), then returns Home. Returning Home or switching instances never stops or redirects tasks. Workspace Tasks shows that instance's tasks, and `a` shows every task.
- **Creation screen:**
  - **Custom instance:** name, identifier that follows the name, version type and search from the official manifest, loader and loader versions from official metadata ("recommended" only where Forge/NeoForge publish it), prepare now. Validation and a confirmation come before anything is created, and the form keeps its values on failure.
  - **Modrinth modpack** search, details and versions.
  - **Local `.mrpack`** with a validated preview.
  - **Prism Launcher import** (moved here).
  - **CurseForge**, shown as unavailable.
  - After creation, the new workspace opens.
- **Global Settings** (Home `s`, F3) in 13 categories:
  - Appearance with immediate effect;
  - Language;
  - Controls with in-place rebinding, validated for conflicts and reserved keys before `tui-keys.toml` is written atomically;
  - Downloads: parallel connections 2/4/6/8;
  - Content: default policy, metadata cache statistics and clearing;
  - Accounts and Advanced/diagnostics, moved here;
  - Storage: locations and free space;
  - Privacy and history: view, sanitized export, clear.
- **Internationalization:** compile-time embedded catalogs, only the active one parsed, English fallback, parameters, plurals, and tests for completeness, placeholders and the keys used in the source. **English and French** are complete; other languages are not shipped without a reviewed translation (docs/LOCALIZATION.md). The language switches immediately and is saved as `language` in `tui.toml`; the system language is used when none is chosen.
- **About** (Home `a`): version, build commit and compiler, platform, features, disclaimers, credits, direct dependency licenses. The repository URL is shown only when configured at build time (`PRISM_REPOSITORY_URL`); the project declares none, so none is shown and none is invented.
- **Shared Modrinth metadata cache** (`prism_core::modrinth::cache`):
  - memory only; public API GETs only; fresh for 10 minutes, then revalidated with `If-Modified-Since` (Modrinth answers 304 and sends no ETag);
  - bounded to 16 MiB and 2,048 entries (least recently used first);
  - identical in-flight requests de-duplicated; unparseable bodies dropped;
  - used by every TUI task in a session, and per process by CLI content commands;
  - measured live: planning 100 projects sends 106 requests instead of 404, and repeating a plan sends none (BENCHMARKS.md).
- **Reliable interrupted-task detection:** history records carry the launcher session (boot id, process start time from `/proc`, a random nonce). A reused pid, an earlier launcher with the same pid, or a reboot can no longer keep a dead task "running".
- **Performance:**
  - Ratatui's `layout-cache` was enabled; it had been disabled together with Ratatui's default features since dev.7. Home key + draw went from 0.233 to 0.057 ms in process; list moves now take 0.89–0.95 ms median in a real terminal (dev.10: 1.55–1.65 ms), and screen switches 1.07–1.15 ms (dev.10: about 1.5).
  - Release builds use fat LTO. Sizes against dev.10: full 14,402,760 B (−1.3 %), CLI-only 11,631,392 B (−4.6 %), size-optimized 10,414,000 B (−8.2 %). Idle RSS is about 1 MiB lower.
  - One HTTPS client and connection pool per TUI session (it was built per task), shared by all tasks with one connection limit.
  - Home builds only the visible rows; `draw::fit` is linear.

### Text size (investigated; guidance instead of a setting)
- **Investigation:** Konsole 26.08 offers no documented way for a program to change its own session's font size:
  - its D-Bus session interface has no font method;
  - the profile-property escape (`konsoleprofile`) does not change the font (KDE bug 446734; checked here with a separate Konsole window, whose grid stayed 47×199 at 9 and 19 pt);
  - only `konsole -p Font=…` at launch works (grid 50×228 at 9 pt, 25×106 at 19 pt), and it opens a new window.
- **Result:** no Text size setting was added. Settings › Appearance explains the terminal's own zoom: Konsole's Ctrl++ / Ctrl+- / Ctrl+0 and its profile font, tmux, SSH, or other terminals. The layout already adapts to zoom (a resize).

### Fixed (owner-reported, before approval)
- **Installed content did not appear until a restart.** After installing mods from Browse Modrinth, the Mods screen (2) showed the list it had read before the install.
  - **Cause:** opening Mods re-read the list only when the cached list belonged to another instance or kind. Completion handlers re-read it only when Mods was the visible screen at that moment, so a list read before the install was shown again. Single installs also left Browse's Installed marks stale while Browse stayed open.
  - **Fix:** content-changing tasks record what they change (mods, shader packs, resource packs). When one ends (done, failed, cancelled or paused), that instance's views are invalidated: a visible view is re-read at once, a hidden one when its screen opens. Overview counters and Browse marks follow. Reads carry sequence numbers, so an older read never replaces a newer one. Refreshes requested by one event are merged.
  - **Scope:** installs, batches, updates, rollback, removal, enable/disable, pinning, policy changes, local imports, identification and resource-pack order.
  - **Selection screen:** a partially successful batch now removes the projects of the kinds it committed from the selection.
- **PageUp/PageDown page size** was a process-wide value, shared between parallel tests. It is now per thread.

### Fixed (independent review of dev.10; see a maintainers' development report)
- **Leaking exceptions:** one-time pre-release exceptions (`e`) and the batch policy override (`p`) outlived a cancelled or failed review, and leaked into later Browse single installs. They now end with their review, and single installs never use them.
- **Single-plan approval:** TUI single-plan installs and update-all with a pre-release that needed approval failed after `y`. The confirmation now lists those pre-releases, and `y` approves exactly them for that plan.
- **Instance target:** a plan approved or paused for one Minecraft version or loader could be applied after the instance changed. `apply` now re-checks the target, and the fingerprint includes it.
- **In-place item removal:** an update dropped by a later exact pin left its dependencies planned. That path now re-resolves with a seed, like the others.
- **History size:** a history file over the 4 MiB read limit blocked every later history write. Writes are now bounded, and an oversized file is kept aside.
- **Newer-schema files:** they were overwritten by the next save of selections or history. They are now left untouched (the save is refused), and an unreadable file is kept aside.
- **Concurrent preference writes:** two launcher processes changing different preferences lost one change. `tui.toml` is now written under a lock and only the changed values are written.
- **Exact-version exceptions:** an exception naming a version that does not exist silently selected the newest build of any channel. It is now reported as "Chosen version unavailable".
- **Resumed or cancelled paused tasks** later showed as "interrupted" in the history. They are now recorded.
- **Quick Play conflict check:** custom game arguments `--server=host` and `--port=N` (with `=`) bypassed it.
- **Stale datapack results:** stale listings could reopen the datapack screen for another instance, and an older search could replace newer results. Both are dropped now.
- **Datapack `o` key:** it created folders (even while the world was open) and ignored errors. It now opens the validated world or datapacks folder.
- **Conflict reports:** they now name the blocked projects whose dependencies could not be examined, and a merged diagnostic keeps a second, different version.
- **Unsaved changes:** leaving the shader editor or the workspace with staged settings now offers apply / discard / stay; it used to offer discard / stay. A staged resource-pack order is no longer discarded without a question.
- **App teardown:** dropping the TUI app cancels outstanding work and bounds the runtime shutdown.

### Changed
- Dependency: `critical-section` 1.2 (MIT/Apache-2.0), required by Ratatui's `layout-cache` feature.
- `prism tui` opens on Home instead of the instance list. The Instances, Accounts, Settings, Import Prism and Diagnostics sidebar entries moved to Home, Settings and the creation screen; their functionality is kept.
- Keybindings:
  - action ids are unchanged;
  - `settings.memory` is now `instance.memory` (old files keep working through an alias);
  - new contexts `home`, `instance`, `create`, `settings`, `about`;
  - F2/F3/F4 open Settings › Accounts, Settings and Settings › Advanced.
- About reports the build commit and compiler (`prism --version` is unchanged).

## 0.1.0-dev.10 — experimental (Phase 1 incomplete; installation policies, conflict reports, persistent state, datapack screen)

### Added
- **Installation policies.** Strict Release (`release`), Prefer Release (`prefer-release`), Beta (`beta`) and Allow All (`alpha`).
  - **Prefer Release:** picks release builds. When a project has no compatible release, it proposes the least experimental compatible build (beta, then alpha) as a flagged exception that must be approved before anything is installed.
  - **Default:** Prefer Release, when neither the command, the instance nor the launcher default names a policy. Instances that set a policy keep it, and no stored setting is migrated.
  - **Where it is set:** CLI `--policy` / `--channel` (new values `prefer-release`, `strict`, `all`); per instance with `prism mod channel --instance X <policy>` or `c` on Mods & content; launcher-wide with `prism mod channel --launcher <policy>` or Settings `i` (`<config>/content-policy.toml`).
  - **Browse `c`** now only filters which versions are highlighted in project details. It never changes the installation policy.
- **Pre-release exceptions and approval.**
  - **What needs approval:** every pre-release in a plan that you did not choose yourself.
  - **How approval works:** it is bound to the plan's SHA-256 fingerprint (instance, kind, policy, resolved versions and file hashes). A changed plan needs a new approval, and `apply` refuses unapproved plans.
  - **CLI:**
    - `--approve-prerelease` approves the shown plan once (without it, exit status 3 and nothing changes);
    - `--allow-prerelease PROJECT[@beta|@alpha|@version]` gives narrow one-time exceptions, which also work under Strict Release and for dependencies;
    - `--remember` stores those exceptions as persistent per-instance rules, only on request;
    - `prism mod allow` lists, adds and removes rules.
  - **TUI:** the installation preview lets you approve one exception with Space or all shown with `A` (one action that approves and installs). `e` allows a restricted project once, and `p` changes this batch's policy.
- **Multiple-conflict reports.** The planner keeps going after a blocking problem and reports every independently discoverable one as a typed diagnostic:
  - **Kinds:** no compatible version, channel restriction, conflicting exact pins, user-pin conflict, incompatible exact requirement, unavailable chosen version, declared or installed incompatibility, duplicate selection, not found, missing dependency, file collision, strict refusal, no loader, graph bound, provider failure.
  - **Each diagnostic has:** project names, versions, the dependency chain (`required by`), the channels that exist and corrective actions.
  - **Incomplete reports:** provider failures and the graph bound mark the report incomplete ("other problems may exist").
  - **Output:** human-readable in the CLI; `--json` includes the typed report under `error.conflicts`; the TUI review shows it.
- **Interactive installation preview (TUI).** One scrollable, filterable review per selection:
  - **Shows:** plans and blocking problems; selected projects, resolved versions, channels, dependencies, optional dependencies, already installed content, kept and held entries, exceptions, size and files.
  - **Rows:** two per entry, except in Compact density or short dialogs.
  - **Mouse:** clicks select, the wheel scrolls.
  - **Keys:** `y` install · Space approve · `A` approve all and install · `e` allow once · `p` policy · `x` remove from the selection · `v` choose a version · `/` filter.
- **Resolution at scale.**
  - **Bounds:** raised to 256 projects per plan and 4,096 resolution steps.
  - **Requests:** a per-plan version cache and concurrent prefetching of each dependency layer (6 requests in flight, exact versions in one bulk request) keep one version-list request per project.
  - **Seeding:** exact dependency requirements are seeded and resolved again (at most 8 passes) instead of patching items in place.
  - **Determinism:** planning is deterministic, and the fingerprint is stable.
  - **Measured:** a 100-project fixture plans in 0.76 ms and a 250-project one in 2.3 ms, with one lookup per project.
- **Persistent selections** (`<data>/tui/selections.json`, on by default, Settings `s`).
  - **What is restored:** per-instance queues with exact versions and selection times, after a restart.
  - **Saving:** atomic, under a lock, merging other launcher processes' edits by generation.
  - **Problems:** a corrupt file is kept aside.
  - **On restore:** deleted instances' queues are dropped with a note, and a background check (two bulk requests) flags unpublished projects, unavailable or incompatible chosen versions, and content installed since.
  - **Installation** never starts automatically.
  - **Clearing:** Settings `X` clears every queue after confirmation.
- **Persistent task history** (`<data>/tui/history.json`, retention 200 by default, Settings `h`: 200 / 1000 / 50 / off).
  - **When it writes:** when a task starts and when it ends, never per progress update.
  - **What it stores:** operation, instance, timestamps, status, file and byte totals, and the sanitized error with its explanation (secrets, URL queries and credentials removed).
  - **After a crash:** tasks left running by a launcher process that no longer exists become *interrupted*, never successful, and nothing restarts.
  - **History view (Tasks `H`):** filter by status (`f`), instance (`i`) and text (`/`), Enter for details, `E` for a sanitized report, `X` to clear.
- **Datapack screen (TUI).** Worlds & servers → `P` on a world:
  - shows the installed packs with format compatibility and enabled state from `level.dat`, next to the world's metadata;
  - Space/`e` enables or disables (backup first, unknown NBT preserved, refused while the world is open);
  - `x` removes recoverably, `i` imports a ZIP or folder, `o` opens the folder;
  - `/` searches Modrinth datapacks and installs a verified one.
- **Settings:** default installation policy (`i`), persistent selections (`s`), history retention (`h`) and clear every selection (`X`). They are saved in `tui.toml` (`selections`, `history`) together with theme, borders and density.

### Fixed (independent review of dev.9; see a maintainers' development report)
- **Pause and cancel in Tasks:**
  - Cancelling a task while it was pausing left a "paused" task that could not resume and kept the batch busy until restart. It now ends as cancelled and releases the batch.
  - Pausing a multi-kind batch after one kind was applied was reported as a failure, and resuming would have replayed the applied kind. It now pauses, and resumes only the remaining kinds.
  - Errors after partial success keep their category (`Error::Partial`).
- **Batch planning:** retargeting to a dependency's exact pin could override a version you chose for an installed project, and skipped incompatibility and `--strict` checks. Exact builds are now seeded and fully re-resolved, and your choices are never overridden.
- **World export:** exporting a world into a folder of itself that did not exist yet bypassed the self-archive check and created the folder inside the world.
- **Datapack ZIP import:** imports were read fully into memory, could be truncated silently above 512 MiB, and the source was re-read after validation. The archive is now streamed into a private copy with a length check, and that copy is what is validated and published.
- **Automatic backups:** an invalid `backup-policy.toml` or a backup failure aborted the launch, or hid a finished session's result. Both are now reported as warnings.
- **`before_risky`:** it was documented as configurable but was never read. Backups before deletions, moves and `level.dat` edits are always made, and `--before-risky false` is refused with an explanation.
- **Server status:** the SRV lookup could run up to 6 s past the status timeout. It is now inside the timed work.
- **Invalid `tui.toml`:** the kept copy overwrote an earlier one. Copies now get a unique name (`tui.toml.invalid-<time>-<n>`), as do selections and history.
- **Instance deletion:** the selection was cleared even when the delete failed.
- **Read-only `session.lock`:** it made every world operation fail. It is now probed with a shared lock.
- **Quick Play:** a custom `--quickPlay…` game argument could mask a missing metadata argument, and custom `--server`/`--port` could duplicate the target. Both are refused for joins.
- **Retention:** backups created in the same second now sort deterministically.

### Changed
- `prism mod|shader|resourcepack install` and `update` print the installation policy and mark each pre-release ("needs approval", "approved for this plan", "one-time exception", "allowed by a persistent rule", "your exact choice").
- The TUI batch confirmation became the interactive review.
- `tui/draw.rs` was split into `draw/{content,shaders,worlds,tasks,panels,overlays}.rs` (2,562 → 562 lines), with new `review.rs`, `datapacks_ui.rs`, `history.rs` and `persist.rs`.

## 0.1.0-dev.9 — experimental (Phase 1 incomplete; direct joining, density, Phase 6 continued)

### Added
- **Direct world joining.** `j` on a world, `prism world join <instance> <world>`, or `prism launch <instance> --world <folder>`.
  - Uses Quick Play's `--quickPlaySingleplayer <folder>`, detected from each version's own metadata. It is present from 1.20 (23w14a) and absent in 23w13a and 1.19.4.
  - The world is identified by its folder name; a display name that matches exactly one world is accepted.
  - Spaces, Unicode, `'` and `$(…)` reach the game as a single process argument, with no shell involved.
  - Refused for missing or invalid worlds, worlds open in Minecraft, instances already running, and versions without Quick Play (with a hint to launch normally).
  - `--dry-run` validates the join without authentication.
- **Direct server joining.** `j` on a server, `prism server join <instance> <server>`, or `prism launch <instance> --server <address>`.
  - Uses Quick Play's `--quickPlayMultiplayer`, which receives the configured address unchanged; Minecraft resolves it, including SRV.
  - Older clients get `--server/--port` instead, but only if their `Main` class declares those options. This was verified on the official 1.7.10, 1.12.2 and 1.16.5 JARs, and the options are absent in 1.20.1.
  - Hostnames, IPv4, IPv6 (`[v6]:port`), explicit and default ports, and IDNA names are supported.
  - Authentication is still required: a join validates, then stops at the authentication gate while approval is pending.
- **DNS SRV resolution** (`_minecraft._tcp`) for status checks and legacy joins.
  - A minimal, bounded resolver with no new dependency. It uses the system's nameservers, random query ids, response and question validation, a TCP fallback, 2-second timeouts, cancellation, and RFC 2782 priority/weight selection.
  - Status checks now report the resolved endpoint and keep the original host in the handshake.
- **World-in-use detection through `session.lock`.** The same POSIX `fcntl` (or Windows `LockFileEx`) lock Minecraft holds, so worlds open in other launchers are detected. All world changes, backups, transfers, datapack edits and joins honour it.
- **Display density.** Compact, Comfortable (the default) and Spacious: 1, 2 or 3 terminal rows per item. Settings `d` changes it live and saves it to `tui.toml`.
  - Lists show secondary details on a second row.
  - Small terminals fall back to one row per item.
  - Mouse hits, wheel, PageUp/PageDown, Home/End and selection follow the row height.
  - A scroll indicator ("1–5 of 40") is shown on overflow.
- **Pause and resume of downloads.** In Tasks: `p` pauses, `r` resumes, `c` cancels.
  - Tasks show their state: queued, downloading, verifying, pausing, paused, resuming, done, failed or cancelled.
  - Pausable tasks are instance prepare/repair, content plans and batch installs.
  - A pause stops at a safe point: transactions roll back, verified partial downloads are kept, nothing is published, and no worker or lock is held while paused.
  - A resume continues the partial files with `Range` + `If-Range` (ETag or Last-Modified), and changed remote files restart from zero.
- **Resource-pack order editor** (Mods & content → resource packs → `o`): enabled list (highest priority first) and available list.
  - `K`/`J`/`T`/`B` move a pack up, down, to the top or bottom; Space enables or disables; `a` previews and applies; `d` discards.
  - Changes are applied as one atomic `options.txt` edit that keeps every other option and is refused if the file changed meanwhile (`resourcepacks::set_order`).
- **Automatic world backups.** `backup-policy.toml`, `prism world backup-policy|auto-backup|prune`.
  - Triggers: before a launch, after a supervised session, and on a schedule while the TUI runs.
  - Retention by count, size budget and age applies only to `world-backups/auto/`; manual backups are pruned only with an explicit opt-in.
  - Worlds open in Minecraft are skipped.
- **Datapacks.** `prism datapack list|import|install|remove|enable|disable`, and a list view in the TUI (`P` on a world).
  - Format checks use the game's data pack version.
  - Modrinth installs (`loaders: datapack`) are verified (size, SHA-1, SHA-512).
  - Enable/disable edits `level.dat`'s `DataPacks` lists, after a backup and only while the world is closed.
  - Removal is recoverable, and imports are validated untrusted archives.
- **World transfer between instances.** `prism world transfer … [--move --yes] [--dry-run]`, and `t` on a world.
  - Copies by default and never overwrites.
  - Warns about the data version (newer or older), loader, mods and datapacks.
  - A move verifies the copy, backs up the source, then deletes it.
- **Tooling:**
  - an opt-in large-workload render benchmark (`PRISM_TUI_BENCH=1`);
  - 12 new smoke checks (132 in total);
  - the TUI split into `batch.rs`, `console_ui.rs`, `dialogs.rs`, `shaders_ui.rs`, `worlds_ui.rs` and `packs.rs` (`mod.rs` went from 4,087 to about 2,440 lines).

### Fixed (independent review of dev.8; see a maintainers' development report)
- **Batch planning:**
  - A batch containing a project and another project's exact pin of it (e.g. `[iris, sodium]`) failed where a single install worked.
  - A retargeted version's required dependencies were not resolved.
- **Batch state:**
  - Declining a batch preview left the batch "busy" until restart.
  - Deferred results could be dropped silently.
  - The busy flag was tracked by task title (now by task id).
  - Selection edits made while a batch ran were lost (the selection is now frozen during the batch).
- **Browse:** switching the content type could tag the previous results with the new type.
- **Rendering:** mouse motion cancelled pending redraws.
- **Keybindings:** global/context conflicts were only checked in one direction, and `"K"` silently meant `k`.
- **Prism export:** chat command history, user caches and the Essential mod's account folder were exported.
- **Console:**
  - Memory had no byte budget (now 32 MiB and 4 KiB per line).
  - Search lowercased every line on each frame (now cached).
  - A log replaced by a larger file wasn't detected.
- **Content:** stale plans downloaded everything before being refused.
- **Worlds and backups:**
  - World rename read `level.dat` without a size bound.
  - A world could be exported into its own folder.
  - The "newest backup" order broke at `_10`.
- **Selections** survived instance deletion.
- **Address checks** now also block NAT64 local-use, site-local, Teredo and 6to4-embedded private IPv4 addresses.
- **DNS:** `/etc/resolv.conf` (a systemd-resolved symlink on Fedora) was ignored by the bounded reader.
- **Tasks:** `running_tasks`, list trimming and exit handling ignored pausing and paused tasks.

### Fixed after the owner's manual dev.9 test
- **Border style was never saved.** Settings `a` changed only the running session. Theme, borders and density are now one preferences record (`theme`, `borders`, `density` in `tui.toml`), saved together on every change:
  - atomically (temporary file, fsync, rename), keeping keys this version doesn't know;
  - a failed save is reported ("applied for this session but NOT saved"), never silent;
  - an invalid file never crashes the TUI. Defaults are used with a warning, and the next change keeps the old file as `tui.toml.invalid-backup`.
- **Environment overrides leaked into the saved preferences.** With `NO_COLOR` set, changing the density or theme saved `theme = "mono"`. `NO_COLOR`, `PRISM_TUI_ASCII` and `TERM=linux|vt100` now apply per session only, and Settings says when one is active.
- **Density looked lost on shorter terminals.** Comfortable and Spacious dropped straight to one row whenever fewer than three items fit. Rows now step down one at a time (3 → 2 → 1), only as far as needed, and the saved density never changes. A restart in an unchanged terminal kept the density in every real-PTY run, before and after the fix.
- **Batch failures hid their cause.** This dates from dev.8, so it is not a dev.9 regression: the rebuilt dev.8 binary behaves the same. After a failed batch, a generic note ("The selection is kept: adjust it on the Selection screen and try again") replaced the actual error in the status line. A failed batch now opens a dialog with:
  - the problem category and the full error;
  - the instance's Minecraft version, loader and release channel;
  - each selected project and version;
  - what to do, with the keys for it.

  The selection is kept. Tasks → Enter shows the report again.
  - Planner errors name projects ("MezzConfig (mezzconfig) (required by Just Enough Items (JEI) (jei) 31.14.0.72 (release))") instead of ids such as `7tEfOcA7`.
  - Batch planning keeps the error type, so timeouts, connection failures, rate limits (429), unavailable versions (404/410), provider errors (5xx) and invalid responses are told apart instead of all becoming "invalid input".
  - `content::explain` classifies content errors; the dependency checks are unchanged.

### Changed
- `prism launch` gains `--world`, `--server` and `--dry-run`. Detached supervisors receive the join target as separate arguments.
- The TUI's `j` means Join on the Worlds and Servers screens (↓ still moves). It can be rebound.

## 0.1.0-dev.8 — experimental (Phase 1 incomplete; batch installation; Phase 6 started)

### Added
- **Batch installation.** A persistent per-instance TUI selection survives queries, pages, filters and screens. Keys: Space selects (no download), `a` selects all visible compatible results, Enter opens details, and the Selection screen (`0`) lets you remove entries, clear all and choose exact versions. **Install selected** is Ctrl-Enter (keyboard protocol) or `i`.
- **One shared plan for a batch.** One dependency graph across the whole selection: shared dependencies once, exact pins and conflicts checked together, channel policy, installed projects skipped, duplicate selections refused. Download size and file count are shown in one preview with one confirmation, then one verified, deduplicated, bounded-concurrent transaction per content kind. CLI: `prism mod install sodium lithium iris --instance fab`, with `project@version`, `--dry-run` and `--json`.
- **Worlds (CLI and TUI).** `prism world list|info|backup|backups|restore|duplicate|rename|delete|export|import`, built on a new bounded NBT module (`level.dat` metadata, unknown fields preserved). Nothing is ever overwritten, deletion takes a backup first, and every operation is refused while the game runs.
- **Multiplayer servers (CLI and TUI).** `prism server list|add|edit|remove|move|import|export|ping`, reading and writing `servers.dat` with unknown fields preserved. The status check (version, players, MOTD, latency) contacts only the selected server.
- **Crash analysis.** `prism crash analyze <instance>|--file` and the TUI console's `a`. Covers Java version, JVM start, memory, loader dependency reports, duplicates, wrong-loader mods, mixins, natives, the main class, corrupt archives, shaders, the graphics driver, missing classes and the network. Each finding is marked confirmed, probable or hypothesis, cites line evidence and is redacted; "Cause unknown" is reported when nothing matches.
- **TUI console** (Instances `l`). A bounded, incremental, redacted tail of the launch log. It is marked LIVE only from the launcher's process record and can follow, pause, scroll, search, filter by level, export, open the file and stop.
- **TUI Worlds & servers screen** (Instances `w`).
- **Configurable keybindings** in `tui-keys.toml`: per-context, validated (invalid or conflicting files fall back to defaults with a warning), with reset, template and searchable help. Esc, Ctrl-C, `?` and F1 are reserved.
- **Prism export.** `prism export prism <instance> <dir|file.zip> [--include-saves] [--dry-run]` writes instance.cfg, mmc-pack.json and `minecraft/`. It is round-trip tested with the importer; no credentials, launcher records, logs, Java path or environment variables are written.
- **Safe HTTPS redirects for verified downloads** (e.g. GitHub release assets in `.mrpack` files):
  - followed manually, at most 5 hops, HTTPS only, no credentials, loop detection;
  - targets limited to allow-listed storage hosts;
  - private, loopback and link-local addresses refused, both as literals and at DNS resolution (DNS-rebinding safe);
  - hashes and sizes verified as before.
- **Oculus configuration.** `config/oculus.properties` with Iris's keys, verified from the Oculus source.

### Fixed (independent review of dev.7; see a maintainers' development report)
- A pack update now re-verifies its plan under the lock (moved, changed and added files, and the archive hash) and recovers both journals first. Before, a file edited after planning could be lost; the dev.7 notes claimed this fix but it had not actually been applied.
- TUI worker tasks run on the blocking pool, so file work no longer starves signal and progress handling. A task panic is reported as a failure, and the terminal is restored only for UI-thread panics.
- Background results no longer replace an open dialog, so a stray `y` can't confirm an unseen plan.
- Stale scan results are dropped.
- Remove targets the instance captured when the dialog opened.
- An editor with staged changes is never replaced.
- `instance duplicate` refuses running or half-installed sources and keeps the modpack record.
- Pack-update files are journaled before they are written; ignored errors are now reported.
- Backup names no longer collide within the same millisecond.

### Changed
- Batch planning canonicalizes the whole selection with one bulk `GET /v2/projects?ids=` request: 10 API requests instead of 18 for five single installs (BENCHMARKS.md).
- Dependency: `flate2` is now direct, with the same feature set zip already uses, so no new crate.
- TUI screens 1–9 are unchanged. Selection is `0`; Worlds & servers is reached from Instances (`w`). Instances `l` opens the console, Enter the launch history.

## 0.1.0-dev.7 — experimental (Phase 1 incomplete; Phase 4 started; first TUI)

### Added
- Terminal UI `prism tui` (Cargo feature `tui`, default; `--no-default-features` builds the CLI without Ratatui/Crossterm): Instances dashboard, Mods & content manager, Modrinth browser, Shaders with an interactive staged settings editor, Tasks (real progress, cancellation), Prism import, Accounts, Settings (themes, memory), Diagnostics. Keyboard + mouse, themes with NO_COLOR/ASCII fallbacks, responsive layouts, terminal restoration on exit/error/panic/signals. See docs/TUI.md.
- Shader settings classification from pack evidence: visible, hidden (editable), internal macros (per-program defines, include guards, capability defines; read-only) and informational single-value entries (read-only). Pack text is sanitized (§ codes, control characters).
- Whole-modpack updates and rollback: `prism modpack update|rollback` (diff preview, user changes kept, consent for removals, verified downloads, journaled apply, loader change first and reverted on failure, Minecraft changes refused).
- Prism Launcher import (Phase 4): `prism import prism [--list] NAME --id ID [--dry-run] [--exclude-saves]`; packwiz-indexed Modrinth mods registered as managed after SHA-512 verification; source never modified.
- `prism instance rename|duplicate|delete --yes` with crash-safe staging/detaching.
- Batched update checks (`POST /v2/version_files/update` with `version_types`), installed-version dates via `GET /v2/versions?ids=`.
- GPU names from the local PCI ID database (`/usr/share/hwdata/pci.ids`).
- `scripts/tui_pty.py` (real-PTY TUI harness); smoke checks 95 → 105 (run against both the TUI and CLI-only binaries); validation builds and smoke-tests the CLI-only binary.

### Fixed
- Content rollback could delete a user's identical pre-existing file after a collision (journal listed adds before they were written).
- Interrupted pack and content transactions are now recovered together before every operation (including launch and duplicate).
- Pack update plans are re-checked under the lock; edits made after planning are never overwritten.
- Imported or hand-edited content records are validated before their names are used as paths; Prism imports never copy `.prism*` files.
- Iris `.txt`/`iris.properties` edits preserve Latin-1 bytes (no double encoding).
- Automatic updates no longer downgrade entries without a recorded date (Prism/modpack origin); a no-op pack update no longer replaces the rollback target; `modpack update` stays on the instance's Minecraft version; managed updates are recognised in pack plans.
- Others: see a maintainers' development report.

### Changed
- Installation commit carries the previous generation as raw JSON (no decoding): offline-preparation peak RSS back to 14.6 MiB (CLI-only) / 15.6 MiB (TUI build).
- Dependencies: `ratatui` 0.30.2 (MIT) with crossterm 0.29 (MIT), optional; Tokio `rt-multi-thread` only with `tui`; serde_json `raw_value`.

## 0.1.0-dev.6 — experimental (Phase 1 incomplete; Phase 2 gameplay unvalidated; Phase 3 in progress)

### Added
- Shared content engine (`content.rs`) for mods, shader packs and resource packs: channel policies (release/beta/alpha, per-instance default), exact versions, required-dependency resolution with documented pin policy, optional-dependency display, reverse-dependency guards, `--prune`, pinning, update checks/dry-run, journaled transactional install/update/rollback/removal with automatic crash recovery, local imports, `scan` (missing/modified/unmanaged/duplicate ids) with opt-in Modrinth hash identification and adoption.
- `prism modpack`: search, info, versions, `inspect`, transactional `install` from a local `.mrpack` or Modrinth (pending marker, removal on failure/cancel, `recover`), `verify --repair [--overrides]` (offline from cache), `export` (references only; no third-party redistribution).
- `prism shader`: Modrinth search/install/update/remove, ZIP and directory import, `packs`, `check` (Iris/Oculus/Sodium/OptiFine detection), Iris `select/enable/disable`, per-pack settings carried across updates.
- Dynamic shader settings engine (`shader_settings.rs`) following Iris's source rules: booleans, value lists, whitelisted consts, ambiguity, includes, dimension folders, screens/sub-screens/columns, sliders, profiles with inheritance, translations; `shader settings show/set/reset/profile/export/import` with validation, dry-run and JSON for the future TUI.
- `prism resourcepack`: Modrinth search/install/update/remove, import, `packs` with pack.mcmeta (all format fields) vs the client JAR's `version.json`, `enable/disable` and ordering that edit only the two pack lines of options.txt.
- `prism completions bash|zsh|fish` (clap_complete; printed only).
- `system info`: distribution, kernel, CPU model, logical/physical cores, RAM total/available, GPU vendor/driver/version, disks, session/desktop, sandbox support, zlib-ng; opt-in `--probe` and `--java`.
- Forge/NeoForge: zlib-ng diagnostics (ELF `DT_NEEDED` of the runtime's `libzip.so`) warn before processors run and list installed runtimes with bundled zlib; hash checks unchanged.
- Installation record schema 2 (compact, lossless; 26.3 record 3.76 MB → 0.70 MB) with schema-1 migration.
- `docs/CURSEFORGE.md` (requirements; integration disabled), `scripts/bench_content.py`.

### Fixed
- All confirmed findings of the independent dev.5 review (R1–R11, R13) and nine defects found by live testing; see a maintainers' development report.
- Fabric loaders without `min_java_version` (e.g. 0.14.22) now derive the Java floor from class files instead of failing.

### Changed
- `mods/.prism-mods.json` schema 2 (dev.5 schema 1 read and upgraded; dev.5 binaries refuse schema 2 safely).
- New dependency: `clap_complete` 4.6.12 (MIT OR Apache-2.0, clap-rs).

## 0.1.0-dev.5 — experimental (Phase 1 incomplete; Phase 2/3 work in progress)

- Preserve and complete OpenCode's dev.5 work; restore compilation/formatting and
  resolve every handover finding (see a maintainers' development report).
- Typed `LoaderKind` (Fabric, Quilt, Forge, NeoForge) compatible with dev.4 records;
  loader-specific messages and per-loader CLI help; `remove` refuses another loader.
- Quilt: live resolution fixed (meta publishes no Java minimum; derived from the
  verified loader JAR's class files). Live 1.20.1 and 26.3 preparation verified.
- Forge/NeoForge: version discovery with computed ordering and exact channel
  classification, read-only `inspect`, and installation with client processors in a
  bubblewrap sandbox (no network/home, read-only system, prlimit, timeout), declared
  output hashes enforced, launcher-side Mojang mappings, transactional publication,
  offline repair, upgrade, removal and rollback. Live: Forge 1.20.1/26.3,
  NeoForge 1.21.1/26.3. zlib-ng hosts need `--java` with a bundled-zlib JDK for
  hash-declaring Forge installers.
- Modrinth (Phase 3 start): search/info/versions with compatibility filters,
  verified install (size, SHA-1, SHA-512) with required dependencies, list,
  enable/disable and remove of managed mods. No mod updates/rollback yet.
- Progress: final renderer (files vs verified bytes vs network vs cache, smoothed
  speed and ETA, narrow/resize/dumb-terminal handling, no premature 100 %), real PTY harness.
- Transactions: the installation pointer is the only commit point; verification
  metadata and pruning are best-effort. `FileLock` unlocks on drop (fixes a flaky
  Busy race). Processor logs persist under `<cache>/loader-logs/`.
- Unified archive validation policy; Maven `@extension` coordinates; consolidated JSON reads.
- Secret Service: fixed helper path, not-found vs backend error, real synthetic
  round trip on the session keyring; unavailable bus fails closed.
- Persistent non-privileged tooling (`scripts/dev_tools.py`), `validate.py --tools`;
  no script depends on `/tmp/opencode` any more.
- No commit, tag, push, publication or license selection. Authentication and
  gameplay remain disabled pending Minecraft approval.

## 0.1.0-dev.4 — experimental

- Independent dev.3 review; preserve specification, owner instances and baseline binary.
- Official Fabric discovery, stable/explicit selection, verified Maven resolution and
  inherited Vanilla preparation; transactional upgrade/removal/offline repair/rollback.
  Fabric API remains optional/uninstalled; real gameplay still gated.
- Read-only instance inspection/offline verification and launch-settings validation.
- Coalesced lightweight aggregate progress for downloads/cache/materialization/verification;
  terminal/explicit-pipe output, JSON/quiet suppression, no rendering dependency.
- Account metadata/list/select/remove, secure Linux Secret Service helper interface,
  zeroizing secret containers and local mock PKCE/state/loopback/device/refresh tests.
  Owner registration succeeded; Minecraft approval/client ID remain external blockers.
- Fix JVM override/injection validation, canonical runtime leases, typed detached
  forwarding/PID readiness/graceful startup cancellation, accepted-control request loss,
  pipe-drain playtime, historical crash attribution and bounded cancellable file hashing.
- Preserve historical reports; current review/results in a maintainers' development report
  and a maintainers' development report. No commit/tag/push/publication or license selection.

## 0.1.0-dev.3 — 2026-11-29 (experimental, Phase 1 incomplete)

- Independently review dev.2 and preserve its actual release binary/performance baseline.
- Fix cancelled-empty-batch success and reject extraction/runtime filename aliases.
- Add verified official raw-file Java runtime installation, confined manifest-link
  materialization, isolated atomic publication, restartable staging, repair, inspection,
  confirmed removal and active-runtime leases.
- Add Vanilla shared file layouts, client/library/classpath selection, platform rules,
  bounded native ZIP extraction, assets and legacy layouts, logging configuration,
  explicit offline preparation and verified repair without overwriting custom resources.
- Add provider-independent argument/placeholder construction and configurable launch
  settings, controlled subprocess supervision, state/history/playtime/crash discovery,
  graceful/confirmed-force stop, redacted bounded logs, filters and log following.
- Add test-only synthetic authentication/ownership fixtures and fail-closed production
  authentication interfaces; document confirmed registration steps and unresolved
  Xbox/Minecraft approvals in AUTH_SETUP.md. No real authenticated launch claimed.
- Fix a preparation-stack overflow exposed by integration tests by moving large nested
  async buffers to bounded heap allocations; do not hide it by increasing stack limits.
- Retain first-party license choice for the owner; no external publication.

## 0.1.0-dev.2 — 2026-11-29 (experimental, Phase 1 in progress)

- Independently review all Phase 0 source, tests, scripts, dependencies and CI; record findings in a maintainers' development report.
- Replace exposed partial instance creation with locked staging, Linux no-replacement atomic publication, safe normal-error cleanup and restartable recovery. Add real killed-process, concurrent reader/writer, unexpected-content and late-destination regressions.
- Fix no-follow metadata opens/FIFO handling, empty existing config acceptance, directory durability, fallible stderr reporting and fork-inherited lock release.
- Evaluate current PortableMC source before choosing independent async service boundaries; record official documentation observations and authentication blockers.
- Add dynamic official version listing/resolution, verified metadata cache and explicit offline mode.
- Add HTTPS-only streamed hash/size-verified downloads, range resumption, cancellation, bounded parallel/deduplicated queue, retries/backoff and safe cache repair. Prefetch client/libraries/assets into a shared cache without claiming game installation.
- Add bounded Java detection/probing and exact major/architecture resolution from Minecraft metadata; no automatic runtime installation yet.
- Handle Ctrl-C and Unix SIGTERM/SIGHUP through cooperative cancellation; cancelled async commands exit 130 after cleanup. Add a real CLI signal/Java-probe reaping regression.
- Review new dependency licenses/security/size; preserve the original performance baseline. No first-party license selected, authentication bypass, borrowed application ID or stable release.
- Authentication/accounts, complete runtime management, Vanilla installation/launch, live game logs/process lifecycle and TUI remain incomplete and individually tracked.

## 0.1.0-dev.1 — 2026-11-29 (experimental, Phase 0)

- Initialize a two-crate Rust workspace, typed core errors and optional CLI diagnostics.
- Add XDG/portable roots, versioned TOML defaults/read/init and no-clobber bounded metadata storage.
- Add local instance metadata creation/list/info, read-only local doctor and minimal system info.
- Add regression/integration tests, release smoke utilities, exhaustive specification registry and staged roadmap.
- Define multi-platform CI and dependency security policy. Hosted execution is not yet verified.
- Preserve broken-pipe error kinds in JSON output, so normal pipeline closure is handled consistently; regression tested.
- No authentication, Minecraft installation/launch, Java management, import or TUI in this milestone.
