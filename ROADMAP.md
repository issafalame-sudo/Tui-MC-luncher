# Roadmap

## Release path (owner decision, dev.12)

- **0.1.0-dev.12:** feature completion and stabilization (this milestone).
- **0.1.0-dev.13:** public-release preparation: CI on GitHub, templates, security scanning, diagnostics export, Linux packaging with checksums (docs/PRE-ALPHA-READINESS.md).
- **0.1.0-pre-alpha.1:** first public technical preview, Linux x86_64. No login or gameplay.
- **0.1.0-alpha.1:** first playable release, after legitimate authentication and gameplay validation.

## Session handoff — 0.1.0-dev.12

**State:**
- **Version:** `0.1.0-dev.12`, experimental. Phase 1 stays incomplete: authenticated gameplay is blocked by authorization. Nothing was committed by this session.
- **Implemented:**
  - global and instance launch settings in the TUI (`launch_edit`, `launch_ui`);
  - Settings › Java (default runtime, verification, runtime install or repair);
  - cache measurement and cleanup (`cache_clean`, Settings › Storage, `tui-mc cache`);
  - modpack updates and rollback from the Overview;
  - Home organization;
  - the resolver's `InvalidMetadata` diagnostic;
  - a separate connection limit for metadata requests;
  - French for the TUI's remaining text;
  - 11 review fixes plus 4 suspected ones (docs/REVIEW-0.1.0-dev.12.md).

**dev.13, in order:**
1. **Owner decisions:** license, public name, vulnerability contact.
2. **GitHub files:** issue and PR templates, Dependabot and CodeQL workflow files, a Linux PTY CI job.
3. **Packaging:** a script with an archive allow-list, `SHA256SUMS` and third-party notices.
4. **Secret scan:** `gitleaks git` over the full history.
5. **Diagnostics:** an opt-in diagnostic report export.
6. **Fuzzing:** archive, NBT and state-file parsers (tooling needs approval).
7. **Task titles:** a separate task-kind field, so titles can be translated.
8. **Remaining cleanup:** unused Java runtimes and unreferenced shared files, after a verified reference check.


## Session handoff — 0.1.0-dev.11
- **Delivered:**
  - Home startup screen;
  - per-instance workspace with explicit navigation and layered Escape;
  - full-screen creation (custom, Modrinth modpack, local `.mrpack`, Prism import; CurseForge shown as unavailable);
  - global Settings in 13 categories, with Accounts and Diagnostics moved there;
  - English and French interface;
  - About;
  - shared Modrinth metadata cache with revalidation;
  - session-based interrupted-task detection;
  - one download manager per TUI session;
  - the dev.10 review fixes (docs/REVIEW-0.1.0-dev.11.md).
- **Deferred:**
  - other languages (no reviewed translations);
  - translation of workflow messages (review lines, diagnostics, task results);
  - instance icons and groups;
  - cache cleaning;
  - editing global launch defaults in the TUI;
  - Realms (needs authentication);
  - OptiFine configuration (no verified format);
  - Windows/macOS compilation (no toolchain installed).
- **Next (dev.12):**
  - after approval, authenticated gameplay;
  - move the remaining TUI messages to catalog keys;
  - reviewed translations for more languages;
  - edit global defaults in Settings;
  - a verified cache-cleaning tool;
  - binary-size work (see BENCHMARKS.md);
  - native Windows/macOS validation.

## Session handoff — 0.1.0-dev.10
- **Delivered:**
  - installation policies (Strict Release, Prefer Release, Beta, Allow All) with narrow one-time and persistent pre-release exceptions and fingerprint-bound approval;
  - typed multiple-conflict reports (CLI text, JSON, TUI);
  - the interactive installation review;
  - resolution for 256-project selections (cache, concurrent layer prefetch, seeded re-resolution);
  - persistent selections and task history;
  - the TUI datapack screen;
  - dev.9 review fixes;
  - the `draw.rs` split.
- **Deferred:** Realms Quick Play (needs authenticated Realms data), OptiFine configuration (no verified format), Windows/macOS compilation (no toolchain).
- **Next (dev.11):**
  - after approval, authenticated gameplay including Quick Play;
  - a metadata cache across plans;
  - a review of the TUI input path (latency) with a profiler;
  - native Windows/macOS validation;
  - Realms once authenticated.

## Session handoff — 0.1.0-dev.9
- **Delivered:**
  - Quick Play world and server joining (CLI and TUI `j`), with legacy `--server/--port`;
  - SRV resolution and `session.lock` detection;
  - display density modes;
  - pause/resume;
  - the resource-pack order editor;
  - automatic backups with retention;
  - datapacks;
  - world transfers;
  - dev.8 review fixes;
  - the TUI module split.
- **Not run:** Prism GUI import validation, Windows/macOS compilation, in-game validation (authentication pending).
- **Next (dev.10):** after approval, authenticated gameplay including Quick Play; TUI datapack actions; Realms Quick Play; native Windows/macOS validation.

## Session handoff — 0.1.0-dev.8
- **Delivered:**
  - batch selection and installation (TUI and CLI) with a unified planner;
  - dev.7 review fixes;
  - configurable keybindings;
  - TUI console;
  - crash analysis;
  - worlds and servers (CLI and TUI);
  - Prism export;
  - safe redirects;
  - Oculus configuration.
- **Deferred, documented in KNOWN_ISSUES:**
  - pause/resume control;
  - TUI resource-pack ordering;
  - periodic world backups.
- **Next (dev.9):** after approval, authentication and owned-account gameplay validation; then datapacks, the transfer of worlds between instances, the pause/resume control and the TUI resource-pack order editor.

Authoritative scope: root `AGENTS.md`. The exhaustive, source-addressable [FEATURES.md](FEATURES.md) retains **all** requirements, constraints, examples and delivery rules. Nothing omitted here is dropped from scope. Update the registry evidence, this roadmap and validation report at each milestone. Do not equate configured CI or mock tests with real platform/game validation.

## Session handoff — 0.1.0-dev.7

**Current: Phase 1 in progress, not complete (authentication blocked). Phase 3 content features complete for Modrinth (incl. whole-pack updates); Phase 4 started (Prism import); Phase 5 started (functional TUI: dashboard, content, browser, shader editor, tasks, import, diagnostics).** Read `docs/REVIEW-0.1.0-dev.7.md`, `docs/VALIDATION-0.1.0-dev.7.md`, `docs/TUI.md`. `AGENTS.md` unchanged; no license selected.

Next (dev.8): authentication + owned-account gameplay once approved; TUI live logs and world/server screens; resource-pack ordering in the TUI; customizable keybindings; Prism export; safe redirect handling for `.mrpack`; binary-size reduction.

## Session handoff — 0.1.0-dev.6

**Current: Phase 1 in progress, not complete (authentication blocked). Phase 2: four loaders prepared and live-verified, gameplay unvalidated. Phase 3: Modrinth mods (updates/rollback/pins/channels/dependencies), `.mrpack` modpacks, shader packs with a dynamic settings engine, and resource packs implemented and live-tested; CurseForge disabled pending an API key.** Read `docs/REVIEW-0.1.0-dev.6.md`, `docs/VALIDATION-0.1.0-dev.6.md`, `KNOWN_ISSUES.md`. `AGENTS.md` unchanged; no license selected.

Next (dev.7): authentication and owned-account gameplay once approved; TUI foundation (Ratatui) consuming the shader-settings/content JSON models; whole-pack modpack updates; parallel/bulk update checks; lazily decoded rollback generation (memory); Oculus/OptiFine config adapters once verified; Prism instance import (Phase 4).

## Session handoff — 0.1.0-dev.5

**Current: Phase 1 in progress, not complete (authentication blocked). Phase 2: Fabric, Quilt, Forge and NeoForge preparation implemented and live-verified, gameplay unvalidated. Phase 3: Modrinth slice started.** Read `docs/REVIEW-0.1.0-dev.5.md`, `docs/VALIDATION-0.1.0-dev.5.md` and `KNOWN_ISSUES.md`. `AGENTS.md` unchanged; no license selected.

Next (dev.6 / toward 0.2.0): owner-approved authentication then owned-account Vanilla
and loader gameplay validation; Modrinth updates/rollback/optional dependencies and
`.mrpack` import; relative-path installation records (memory); CurseForge only with an
owner-provided API key; Windows/macOS processor strategy; shell completions.

## Session handoff — 0.1.0-dev.4

**Current: Phase 1 in progress, not complete; Phase 2 Fabric preparation started.** Read `docs/REVIEW-0.1.0-dev.4.md`, `docs/VALIDATION-0.1.0-dev.4.md` and `AUTH_SETUP.md`. Historical reports/baselines remain preserved. Root `AGENTS.md` is unchanged; no first-party license was selected.

dev.4 adds reusable aggregate progress, read-only inspection/offline verification,
launch-settings validation, process/runtime regression fixes, secure account metadata/
Linux Secret Service infrastructure, mock OAuth and transactional Fabric preparation/
upgrade/removal/rollback. Real login/gameplay remain blocked by pending Minecraft approval
and missing owner client ID; Entra registration itself succeeded. Do not mark Phase 1
or complete Fabric gameplay support finished. Next: approved provider integration and
owned-account Vanilla/Fabric validation, then additional loaders/content providers.

dev.3 adds verified Java installation/recovery/repair/management, Vanilla layouts and repair,
native extraction/legacy assets, inherited launch settings, provider-independent argument
construction, child supervision/logs/history/playtime/control, test-only ownership fixtures,
and explicit authentication setup requirements. Real official runtime/preparation and a
controlled JDK fixture passed; no authenticated Minecraft launch occurred. Next priority:
owner authorization + verified exchange contracts, real keyring/account/refresh integration,
then an owned-account Vanilla launch. Inherited/ancient metadata and non-Linux native
validation remain non-auth work. Never borrow IDs or bypass ownership checks.

## Phase 0 — Foundation (local gates complete; external gates outstanding)

- [x] Inspect repository and Fedora tooling; preserve original work.
- [x] Initial upstream/license/API investigation and dependency assessment (`docs/RESEARCH.md`).
- [x] Minimal Cargo workspace, shared services, typed errors and stderr tracing.
- [x] Versioned TOML, safe initialization, missing/corrupt configuration behavior, path policy.
- [x] Exhaustive feature registry with drift guard and all-phase roadmap.
- [x] Local metadata vertical slice, CLI automation and regression tests.
- [x] CI definitions for Linux/Windows/macOS, format/lint/test/release, security policy.
- [ ] Observe successful hosted CI; Windows/macOS runtime validation is not yet available.
- [x] Pin reviewed CI action revisions and audit-tool versions.
- [ ] Establish project distribution license before public distribution.
- [x] Establish local security/performance baseline and record real gate results in the delivery report.
- [x] Independent complete code review, interrupted-creation repair and full local validation protocol before Phase 1 (`docs/PHASE0-REVIEW.md`).
- [x] Review current PortableMC Rust API/dependency/ownership behavior before choosing independent async services (`docs/PHASE1-RESEARCH.md`).

## Phase 1 — Minecraft Core (in progress)

Completed non-auth vertical slice: official metadata/cache, managed Java installation,
Vanilla preparation/repair/offline layouts, argument builder, controlled child lifecycle,
redacted logs and history. Phase 1 remains incomplete: authentication/accounts/secure
refresh/offline identity, real owned-account gameplay, broad inheritance/ancient formats,
production detached validation and non-Linux native support. Authentication has genuine
external authorization/documentation blockers; other unfinished work is not falsely blocked.

1. HTTPS client with connection reuse, size limits and timeouts. Streaming central download manager: bounded parallelism/queue, progress/speeds/ETA, cancellation, pause/range resume when supported, retries/backoff, bandwidth/API limits, hashes, deduplication, shared cache and interruption cleanup.
2. Dynamic official release/snapshot/alpha/beta manifests; OS/CPU rules, inherited components, assets/libraries/natives/client, hash verification and repair. No hardcoded latest versions or redistribution.
3. Java discovery (version/vendor/architecture), runtime tests, metadata-driven compatibility, isolated verified runtime installation, global/instance overrides, GC/arguments and unused-runtime management.
4. Authorized Microsoft OAuth/browser/device flow, Xbox Live/XSTS/Minecraft tokens, entitlements/profile; secure keyring abstraction and explicit no-keyring behavior; multiple accounts/default/switch/remove/logout, refresh, ownership-gated offline mode, skin/cape data and official operations where available. Application registration/approval is an external gate.
5. Verified playable Vanilla instance creation/update with inherited settings. Launch builder and direct subprocess execution: memory/resolution/fullscreen/JVM/game args, environment/GPU, consented hooks, GameMode/MangoHud/priority, accounts/direct connect, detached/console/launcher-close modes, graceful/confirmed-force stop, state/multiple processes/playtime.
6. Live logs and launch history; unit/mocked integration tests plus a **real owned-account Vanilla launch** before the `0.1.0` playable milestone.

## Phase 2 — Modloaders (Fabric/Quilt/Forge/NeoForge preparation implemented; gameplay unvalidated; target 0.2.x)

dev.4 implements common adapter + Fabric official preparation/discovery/upgrade/removal/
offline repair/verified rollback; latest/1.20.1 live files tested. Real Fabric gameplay,
Quilt/Forge/NeoForge and installer/processor support remain unfinished.

Vanilla/common loader interface, Fabric, Quilt, Forge, NeoForge. Official metadata, compatible/specific versions, install/update/change/repair/verification; extra libraries, installers and processors, proven incompatibilities and real launch tests. Consent and trust boundaries for executable installers.

## Phase 3 — Content management (Modrinth mods/modpacks/shaders/resource packs implemented in dev.6; CurseForge blocked on API key; target 0.3.x)

- Modrinth, approved CurseForge, local JARs and extensible provider adapters. All mod search/filter/sort/metadata/changelog/license/version operations; install/remove/enable/disable, individual/global updates, pins/rollback, mandatory/optional dependencies, duplicate/missing/client/server identification and evidence-based conflict detection.
- Modpacks: provider search/filter/sort, local `.mrpack`/CurseForge imports, complete/specific-version installs, overrides, custom creation/export/sharing, previews/backups, transactional updates and rollback with preservation of user configs. Never bypass provider restrictions.
- Resourcepacks: search/download/import/install/remove/update, enable/order, metadata/compatibility/dependencies and preference preservation.
- Shaderpacks: search/download/import/install/remove/enable/select/update, config/preset backup/import/export, engine compatibility adapters (Iris, technically possible OptiFine, documented Vitrail and extensions). Profiles only map to supported options; performance estimates must be labeled.

## Phase 4 — Prism compatibility and instance lifecycle (started in dev.7: Prism import, rename/duplicate/delete; target 0.4.x)

Prism import including configs/components/mods/shaders/resources/worlds/options/Java/arguments; preserve original trees, safe reference imports where possible, export instances/modpacks and real Prism fixtures. Finish create/delete-with-confirmation/rename/clone, groups/favorites/search/filter/all required sorts, size/open-folder, metadata/version/loader changes, playtime/last launch and global/instance inheritance.

## Phase 5 — Complete TUI (started in dev.7: functional core screens; target 0.5.x)

User-reviewed provisional design. Main sections: Dashboard, Instances, Accounts, Modpacks, Downloads, Logs, Java, System, Settings. Instance sections: Overview, Version, Mods, Shaders, Resourcepacks, Worlds, Servers, Java, Launch Settings, Config Files, Logs, Backups. Shared core only.

All specified customizable keyboard shortcuts; configurable themes/colors and 16/256/true color; small terminals/resize, Unicode/ASCII, contextual menus/modals/notifications/progress, instant search/pagination/scrolling, optional mouse. Event-driven redraw; terminal restoration on normal exit, errors, panic and interceptable signals. Full lifecycle/navigation/resize/cleanup tests.

## Phase 6 — Advanced features (not started; target 0.6.x)

- Worlds: metadata/NBT/name/size/save dates, import/export/clone/confirmed deletion/transfer; manual/automatic backups, restore/history, datapacks. Block risky writes to running worlds and back up before destructive/conversion actions.
- Servers: `servers.dat` import/export/edit, CRUD/favorites/search, address/status/player counts/MOTD/version/latency, supported direct connect; async bounded queries with timeouts.
- Structured mod/config file editor: JSON/TOML/YAML/Properties plus adapters, syntax validation/search; comparisons of instances/mod lists/versions/config, mod synchronization and change history.
- Shader editor: preserve original menus, read properties/language/GLSL/profiles/engine configs, bool/list/numeric/sliders; Ultra/High/Balanced/Performance/Low/Custom presets only when supported.
- Advanced logs/crash reporting: realtime coloring/filter/search/history/export/confirmed sharing/pruning; Java/memory/loader/dependency/mod/graphics/shader/network diagnosis with evidence lines and confirmed/probable/hypothesis/unknown confidence; redact secrets before export.
- Transactional backups/rollback, performance profiles and reproducible Minecraft benchmarks/comparisons; no unsupported FPS claims.
- Rich system/GPU/driver/RAM/disk/Java/OpenGL/Vulkan/desktop/Wayland-X11 information and optional low-overhead CPU/RAM/GPU/VRAM monitoring; unavailable means unavailable.
- Global language/theme/keys/paths/network/proxy/download/Java/Minecraft/launch/backup/update preferences; reset/import/export and schema migrations. Shell completion for Bash/Zsh/Fish/PowerShell; complete JSON/noninteractive/quiet/verbose/debug/dry-run/yes automation semantics.
- Stable extensible interfaces first; dynamic plugins only after engine maturity.

## Phase 7 — Production release (not started; target 1.0.0)

Review all registry entries, no silent omissions. Complete security/audit/dependency/license review; failure/interruption/rollback/network/archive/secret/injection tests; performance measurements and profile comparisons. Full documentation, reproducible release binaries/checksums and CI feature matrix. Validate real Fedora/Ubuntu/Debian/Arch/other Linux, Wayland/X11, NVIDIA/AMD/Intel and GNOME/KDE/Hyprland; real Windows/macOS tests, not merely cross-compilation. Publish only after mandatory gates pass and blockers are documented. No release is published by current CI.
