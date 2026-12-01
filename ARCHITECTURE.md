# Architecture

## dev.13 additions
- **Identity:**
  - `APP_ID = "tui-mc-launcher"`, `APP_NAME = "TUI MC Launcher"` and `LEGACY_APP_ID = "prism-cli"` (`tui_mc_core`);
  - `AppPaths::discover` returns the legacy platform directories, marked `legacy`, only while none of the new config or data directories exists and a legacy one does. It never moves anything. `--root` is unaffected;
  - persisted file names inside instances (`.prism*`) are part of the on-disk format and are not renamed.
- **`tui_mc_core::report`:** one diagnostic-report service for `tui-mc doctor report` and the TUI "Report a bug" screen (`tui/bugreport.rs`).
  - **`Sanitizer`:** an ordered, testable pipeline. It drops control characters, runs the console redactor, then strips URL credentials, queries and fragments, e-mail addresses, the home path, user and host names, and IP addresses (not in version fields). Fields are bounded.
  - **`build`:** collects launcher, platform, terminal, sandbox, `doctor` checks, instance targets, optional Java runtimes and recent task errors. Instance names appear only on request.
  - **`write_new`:** writes a new file only (create-new, mode 0600, no link following).
  - **The CLI** passes the recent task failures from the TUI history file, and the terminal size.
- **Cache leases:** `DownloadManager::cache_lease()` takes `.prism-clean.lock` shared, and `cache_clean::apply` takes it exclusively. Every operation that reads cache objects after fetching them holds a lease until it commits:
  - content apply and local install;
  - modpack install and update;
  - Vanilla prepare;
  - loader change;
  - runtime install.
- **`TaskKind`:** TUI tasks carry a typed kind. Code dispatches on it instead of parsing the (now localized) title. `TaskKind::op()` gives the stable operation name that the history stores.
- **`tui_mc_core::fuzzing`** (hidden module): byte-level entry points for ten parsers of untrusted input, plus seeds and a deterministic mutation campaign. It is shared by the `fuzz/` cargo-fuzz crate (outside the workspace, nightly) and a stable `#[ignore]` test.
- **Release tooling (outside the program):**
  - `scripts/package_release.py`: allow-listed archive, notices, SBOM, checksums, verification;
  - `scripts/check_workflows.py`: workflow policy;
  - `packaging/about.toml` and `about.hbs` (cargo-about), `packaging/INSTALL.md`.

## dev.12 additions

- **`core/src/launch_edit.rs`:** typed edits of launch settings documents (`LaunchField`, `FieldEdit`):
  - parsing of what people type (sizes, shell-like argument quoting, absolute Java paths);
  - `apply`: under a lock, re-read the document; refuse fields whose value differs from the one editing started from; apply; validate the whole text with the launcher's parser; replace atomically;
  - used for `config.toml [launch]` and an instance's `launch.toml`.
- **`core/src/cache_clean.rs`:** storage measurement and download-cache cleanup.
  - `plan` lists candidates by category from strict file-name patterns, with references read from every instance's content, modpack and installation records.
  - `apply` re-checks each candidate (type, path, size and time, age, object lock, references) under a cleanup lock.
  - Used by Settings › Storage and `tui-mc cache`.
- **`core::instances::InstanceStore::list_lenient`:** readable instances plus unreadable directories (the TUI lists the former and reports the latter).
- **`core::content` resolver:** `ConflictKind::InvalidMetadata` blocks one project with unsafe provider metadata instead of aborting the plan.
- **`DownloadManager`:** a second semaphore (`api_slots`) for API/JSON requests, independent of file-transfer slots.
- **TUI modules:**
  - `launch_ui.rs`: one staged editor for the global and instance scopes, loaded and saved by background tasks; staged edits survive re-reads only for fields unchanged on disk;
  - `modpack_ui.rs`: modpack versions, previews and apply over the core `mrpack::plan_update`/`apply_update`; the change text is shared with the CLI (`content::pack_update_lines`);
  - `organize.rs`: Home sort, order, groups, favorites and icons in `<data>/tui/organization.json`, written by applying each change to the re-read file under a lock.
- **Background tasks:** `spawn` passes the interface language to the worker thread (the active language is per thread).
- **Help descriptions:** `keys::help_text` reads `help.<action id>` from the catalogs with the English description as fallback.

## dev.11 additions

- **Navigation** (`cli/src/tui/nav.rs`):
  - `Route::{Home, Workspace, Create, Settings, About, Tasks}` replaces the flat tab list;
  - the workspace's instance is fixed in `App::current` when it is entered, and `selected_instance()` returns it, never a list cursor;
  - `nav::ENTRIES` maps sidebar entries onto the existing screens (Mods and Resource packs share `Tab::Content`; Worlds and Servers share `Tab::Worlds`), so no content logic was duplicated;
  - Escape is layered (dialog, text field, nested view, unsaved changes, Home).
- **New TUI modules:**
  - `home.rs`: startup screen;
  - `create.rs`: creation workflow with background manifest and loader loading, sequence-checked;
  - `settings_ui.rs`: category and row model; earlier letter shortcuts still dispatch;
  - `workspace.rs`: header, sidebar, Overview, Instance settings;
  - `about.rs`;
  - `i18n.rs`: embedded catalogs, `crates/cli/locales/*.toml`, active catalog parsed lazily, thread-local language.
- **`build.rs`** (CLI): build commit read from `.git` files without a subprocess, `rustc --version`, and an optional `TUI_MC_REPOSITORY_URL`.
- **Shared metadata cache** (`core/src/modrinth/cache.rs`):
  - attached to a `DownloadManager` (`with_metadata_cache`); `DownloadManager::api` answers cacheable GETs from it (public Modrinth API only), revalidates expired entries with `If-Modified-Since`, and serializes identical in-flight requests on a per-URL gate;
  - the TUI keeps one manager and cache per session; CLI content commands get one per process;
  - plans still verify every file's hashes, and `apply` re-checks the instance target (now part of the plan fingerprint).
- **Task-history liveness** (`cli/src/tui/history.rs`): records carry a `Session` (boot id, `/proc` start ticks, nonce); a record is alive only when its session matches a running process.
- **Preferences:** `theme::save_changes` writes `tui.toml` under the state lock and only the values this process changed (merged with other processes' saved values; unknown keys kept).
- **Download manager:** one per TUI session (shared HTTPS client, pool and connection limit); tasks clone it, adding their own progress reporter.
- **Rendering:** Ratatui's `layout-cache` feature is enabled (it was off with the default features since dev.7), so unchanged layouts are not re-solved every frame. Home builds only visible rows.
- **Build profile:** release uses fat LTO (measured; see BENCHMARKS.md).

## dev.10 additions
- **`content/policy.rs`:**
  - `ChannelPolicy::PreferRelease`; `Allowance` (one plan) and `Rule` (`ContentRecord.rules`);
  - `Approval` per `PlanItem`;
  - `Plan::fingerprint` (SHA-256 over instance, kind, policy and items), `approve`, `check_approved` (enforced by `apply`);
  - `content-policy.toml` (launcher default);
  - `join_bounded` (bounded concurrent polling without a new dependency).
- **`content/diagnostics.rs`:**
  - `Diagnostic` / `ConflictKind` / `ConflictReport` (typed, sorted, merged per project, `complete` flag);
  - `Error::Conflicts` and `Error::Partial` (partial batch success keeps the failed kind's category);
  - `explain` classifies typed errors (string matching only remains for non-planner `Invalid` messages).
- **Resolver:**
  - `resolve` drives `resolve_pass` and restarts with an exact build seeded (at most 8 passes) instead of patching items;
  - every former early return records a diagnostic and continues;
  - `prefetch` fills a per-plan `Cache` (version lists with 6 in flight, exact versions in one bulk request).
- **TUI:**
  - `review.rs` (installation review);
  - `datapacks_ui.rs`;
  - `selection.rs` persistence, `history.rs` and `persist.rs` (atomic write, lock with retry, unique keep-aside);
  - `draw/` submodules (rendering split by screen group, shared layout in `draw.rs`).

## dev.9 additions
- **`quickplay.rs`** (shared): support is detected from metadata rules and the client `Main` class constant pool. `plan`/`preflight` are shared by the CLI and TUI, and `launch::build_joining` enables the metadata feature and placeholder or appends legacy arguments.
- **`dns.rs`:** a minimal SRV client; `servers::status_with` uses it.
- **`worlds/policy.rs`** (automatic backups) and **`worlds/transfer.rs`** (copy/move with preview); `worlds::session_locked` handles in-use detection.
- **`datapacks.rs`:** pack files plus `level.dat` `DataPacks` lists.
- **`resourcepacks::set_order`:** a staged order applied in one atomic edit.
- **Downloads:** an `If-Range` validator sidecar (`<object>.part.validator`) and a `Progress::resumed` counter.
- **TUI:**
  - `draw::Item` (primary and secondary lines) with `theme::Density` (rows per item), `HitMap::row_height` and `PAGE_ITEMS`;
  - pausable tasks via `Resume` and `start_resumable`;
  - `packs.rs` (order editor);
  - new modules `batch.rs`, `console_ui.rs`, `dialogs.rs`, `shaders_ui.rs`, `worlds_ui.rs` with plain `impl App` blocks moved from `mod.rs` (no new abstractions).

## dev.8 additions
- **`content::ContentManager::plan_install_many`:**
  - canonicalizes the selection with one bulk request;
  - feeds every request into the existing resolver (one shared graph);
  - reports already-installed projects and download totals.
  `apply` prefetches all files through `DownloadManager::fetch_many` (bounded, deduplicated) before the single journaled transaction.
- **CLI `mod install`** takes several projects. **TUI `selection.rs`:** a per-instance queue that is never downloaded from until confirmed; one plan per content kind; one unified preview.
- **New core modules** (`console::format_utc` formats dates):
  - `nbt.rs`: bounded, order-preserving;
  - `worlds.rs`: locked, staged, no-replace;
  - `servers.rs`: `servers.dat` plus Server List Ping;
  - `crash.rs`: a rule table with certainty and evidence;
  - `prism_export.rs`.
- **CLI `manage.rs`** (world, server, crash, export) shares these modules with the TUI. No logic is duplicated.
- **TUI:**
  - `keys.rs`: an action table translated to the handlers' default keys, with reserved recovery keys;
  - `console.rs`: an incremental ring buffer polled at 4 Hz only while following;
  - a Worlds & servers screen.
  Tasks run on the runtime's blocking pool, with panics caught.
- **Downloads:** manual, validated redirect following, and a public-address DNS resolver.

## dev.7 additions

- `crates/cli/src/tui/` (feature `tui`): `mod.rs` (state, focus, dialogs, bounded `sync_channel` of 256 messages, task registry, terminal guard and panic hook), `draw.rs` (pure rendering, hit map for mouse), `work.rs` (background operations calling core services on a 2-thread Tokio runtime), `shader_editor.rs` (staged edits), `widgets.rs`, `theme.rs`. Render loop blocks on the channel; redraw only when dirty; progress forwarded at ≤10 Hz while tasks run.
- Shared orchestration moved out of terminal code so the CLI and TUI reuse it: `milestone4::install_loader_task`, `content::{resolve_pack, create_from_pack, install_pack_task}`.
- Core: `mrpack/update.rs` (whole-pack update journal `.prism/modpack-transaction.json`), `prism_import.rs`, `InstanceStore::{rename, duplicate, delete}` (transaction namespace prefixes `copy-*`, `delete-*`), `content::recover_instance` (recovers both journals; called under the instance lock by every content, pack, resource-pack, duplicate and launch operation), `ContentProvider::{latest_versions, versions_by_id}` (batch endpoints), `installation::record::write_with_raw_previous`, `shader_settings::SettingClass`, `system::pci_names`.

## dev.6 additions

- `content.rs` — provider-independent engine for mods, shader packs and resource packs: `ContentKind`, `ChannelPolicy`, records (`mods/.prism-mods.json`, `<dir>/.prism-content.json`, schema 2), resolver (`plan_install/plan_update/plan_rollback`), `apply` and `remove` through one journaled transaction (`<instance>/.prism/content-transaction.json` + `content-backup/`; commit point = journal removal; recovery under the instance lock), `audit`, `adopt`, `install_local`, `refresh_names`.
- `modrinth.rs` — provider only: `ContentProvider` trait (search, project, projects, versions, version, artifact validation), rate-limit wait/retry via `DownloadManager::api`, `identify` (`POST /v2/version_files`).
- `mrpack.rs` — `.mrpack` plan/fetch/install/verify/export, pending-instance marker and `abandon/pending` for transactional creation.
- `shaders.rs` — shader-pack listing/validation, shader-loader detection (`ShaderLoader` adapter: Iris writes config; Oculus/OptiFine detected), Iris `iris.properties` selection.
- `shader_settings.rs` — dynamic settings model (`ShaderSettings`, `Setting`, `Screen`, `Profile`), `analyze/plan/write/export/import`; reads ZIP (any nested `shaders/` root) or directory packs through bounded `Source`.
- `resourcepacks.rs` — pack.mcmeta and game-format parsing, compatibility, options.txt list editing.
- `properties.rs` — Java Properties parsing and line-preserving editing; `mod_metadata.rs` — loader metadata from JARs; `zlib.rs` — ELF `DT_NEEDED` and zlib-ng diagnostics; `system.rs` — native platform report.
- `installation/record.rs` — schema-2 compact installation record (borrowing serializer, schema-1 reader).
- CLI `content.rs` — `mod|shader|resourcepack|modpack` share one `Common` subcommand set; `completions` in `main.rs`.
- The two-crate layout is kept: every feature is a core API; the CLI only parses, orchestrates and renders.

## dev.5 additions

Still two crates; the CLI only parses, renders and calls core APIs.

- `versions` — exact-token release-channel classification and total version ordering
  shared by Quilt, Forge and NeoForge (upstream listings are unordered).
- `loaders` — `LoaderKind` enum, `LoaderAdapter` for profile loaders (Fabric, Quilt),
  shared profile resolver, `ResolvedLoader` with `minimum_java_source` and
  non-classpath `files` (serde defaults keep dev.4 records readable).
- `installer_plan` — Forge-family discovery (`maven-metadata.xml`, Forge promotions,
  NeoForge naming scheme), read-only `inspect`, and `resolve`, which runs client
  processors through `sandbox` and returns a `ResolvedLoader` cached under
  `<cache>/metadata/<kind>/resolved-*.json`. A cached plan whose local files verify
  is reused without re-running processors (offline repair).
- `sandbox` — bubblewrap + prlimit job runner (see SECURITY.md) and JAR manifest parsing.
- `downloads` — `prism-local:` artifacts: launcher-produced content imported into the
  same content-addressed cache, never fetched from a network.
- `archives` — one validation policy for every ZIP/JAR, bounded entry extraction,
  class-file Java floor scan.
- `installation` — `change_loader(LoaderRequest)`, `remove_loader(expected)`;
  the pointer write is the commit point; housekeeping is best-effort.
- `modrinth` — `ContentProvider` trait, Modrinth API v2 client, `ModManager`
  (plan → verified install → record `minecraft/mods/.prism-mods.json`).
- CLI `progress_ui` renders the UI-independent `progress::Snapshot`; a future TUI can
  consume the same watch channel.


## dev.4 service boundaries

The workspace remains two crates. New modules: `loaders` exposes a small static
`LoaderAdapter` interface and official Fabric resolver; `installation` coordinates
atomic current/previous state; `progress` emits coalesced Tokio watch snapshots;
`accounts` separates metadata from `CredentialBackend`; `oauth` provides generic,
mock-tested RFC PKCE/state/loopback/device/refresh code disconnected from production login.

Fabric overlays merge with verified Vanilla metadata and use the same preparation,
rules, classpath/argument builder and runtime/process services. Official Maven checksum
sidecars/HEAD sizes supply missing profile integrity descriptors. No installer execution,
Fabric API injection, dynamic plugin framework or duplicated download engine.

`.prism-installation.json` is the single atomic authoritative pointer. Each commit retains
one previous installation, and native cleanup excludes both generations. A candidate never
deletes the old generation. Shared client/library/assets are keyed by version/path and
verified from the cache; this is not an all-filesystem snapshot or general modpack rollback.
Legacy `.prism-prepared.json` is read only when no new pointer exists. An interrupted
candidate is retried/repaired; owned stale generations are cleaned on a later commit.

Progress retains one snapshot, not an event per chunk. Shared counters are bounded and
publication is throttled to 100 ms except phase boundaries. Current windowed speed and
average speed are separate; concurrent downloads aggregate uniquely planned files.
CLI consumes snapshots only when terminal/explicit progress is enabled; JSON/quiet suppress
display. No permanent task, renderer dependency or idle timer is introduced.

Linux credentials use short-lived libsecret `secret-tool` over Secret Service: fixed
arguments, tokens on stdin, bounded zeroizing output, timeout/cancellation and reaping.
Metadata cannot establish ownership. Failed secure storage never falls back to disk.
Windows/macOS adapters are explicitly unavailable; provider login remains fail-closed.

## Retained dev.3 engine boundaries

The workspace remains two crates. `files` handles bounded atomic JSON/copy publication;
`runtimes` handles Mojang raw runtime manifests, confined link resolution and managed
runtime leases; `rules` centralizes host/feature/regex/version-range predicates;
`archives` extracts native ZIPs with count/size/ratio/path/link/type/CRC checks.
No new database, desktop framework, archive-installer shell or plugin system.

`vanilla` materializes verified cache objects into shared traditional Minecraft layouts,
selects libraries/classpaths, builds per-instance native generations and publishes a
prepared record only after verification. A per-instance operation lock excludes
preparation and launch. Recognized abandoned native scratch is recoverable; old owned
native generations are removed only under that lock, never user saves/configs.

`auth` is a trusted-provider boundary: a verified, nonexpired ownership grant is needed
by `launch::build`. The production provider currently fails closed, without accepting
arbitrary CLI tokens. Test-only providers never make a Minecraft authentication request.
Credential-backend interfaces fail explicitly when unavailable. AUTH_SETUP.md records
what is confirmed and what still requires official service authorization/documentation.

`launch` creates direct argument arrays and secret-redacted previews. `process` owns
the child, locks, bounded console channels, Unix stop socket, exit/playtime/history and
cleanup; `console` redacts before emission/persistence and supports bounded file follow.
Only explicit log follow polls (250 ms); idle supervisors wait on pipes/process/signals/
control events. Runtime leases prevent managed runtime removal during a supervised game.
The CLI remains presentation and orchestration; the engine contains no Clap or TUI logic.

Content-addressed raw cache and installed file layouts use copies, not writable hardlinks:
an installation repair must not silently mutate every cache consumer. Native generations
are per-instance. Large async verification/copy buffers are heap-backed to avoid nested
future stack growth; memory remains bounded by the download concurrency limit.

Historical milestone descriptions below describe the incremental evolution, not a claim
that current authentication, every legacy format or native non-Linux launch is validated.

## Phase 0 decisions

Two crates, not twenty empty ones:

- `crates/core` (`tui-mc-core`): typed errors, path policy, bounded metadata I/O, configuration, transactional local instance metadata, system detection and local diagnostics; Phase 1 adds download/cache/version and bounded Java-probe services. No terminal ownership, CLI arguments or shell interpolation.
- `crates/cli` (`TUI MC Launcher`, executable `tui-mc`): Clap parsing, stdout/stderr presentation, exit codes and tracing setup. Calls the core for all business logic. A later TUI consumes the same services rather than invoking CLI commands.

Small modules will become crates only when their dependency boundaries or complexity justify it. No SQLite, async runtime, HTTP stack, keyring, system polling or TUI framework is installed before a working feature needs it. There are no permanent background tasks. Heavy data is not scanned on startup; help/version/system information do not load configuration. Listing reads only instance metadata, not game trees.

## Storage boundaries

Configuration and each instance manifest are UTF-8 TOML, maximum 64 KiB per read or write. Initial publication uses a same-directory, private tempfile, flush-to-disk, atomic no-clobber persistence and Unix parent-directory sync. Initial manifests are never replaced; mutable engine JSON state uses bounded atomic replacement. Directory creation uses atomic `create_dir` reservation, so concurrent creators cannot merge or overwrite an instance. Instance identity is a portable ASCII identifier, separated from its Unicode display name.

`data/instances/<id>/instance.toml` schema 1 contains `schema_version`, `id`, `name`, the explicitly supplied `minecraft_version`, and `created_at_unix`. Creation reserves an empty `minecraft/`; dev.3 preparation subsequently materializes installation state. Loading validates schema and that manifest ID matches its directory. Sorting is deterministic, case-sensitive Unicode lexicographic by name, then ID; locale-aware sorting is not implemented.

Instance creation now stages the complete directory under an OS writer lock, fsyncs it and atomically publishes it (Linux NOREPLACE). Readers never observe a partial stage. Recognized abandoned creation scratch is recovered on the next create or explicit `instance recover`; cleanup preflights contents and never recursively deletes. Unexpected content and legacy incomplete final instances are preserved. See `docs/PHASE0-REVIEW.md` for the transaction protocol and regression tests.

**Limits:** store paths must be controlled by the same trusted OS user. Unix regular-file opens use no-follow/nonblocking flags and validate the opened descriptor; writes refuse existing ancestor symlinks. Malicious same-user ancestor replacement is not a sandbox boundary. Other-platform publication/durability remains experimental pending native tests. Further descriptor-relative confinement is required before untrusted imports.

Only schema 1 exists. Unknown schemas are refused rather than downgraded. Future migrations must create backups, validate old/new schemas, use atomic publication and preserve recovery paths.

## Planned boundaries

Phase 1 implements reusable HTTP/download services, manifests/rules, Java installation and an authentication-independent launch engine; real account authentication remains pending. Authentication must enforce ownership even if a reusable library supports unrestricted offline launching. Tokens belong in a secure credential backend, never TOML. Preserve async event/progress/cancellation APIs before the TUI and streaming/bounded concurrency for downloads. Spawn Java directly with argument arrays, never shell-interpolated strings. Complex component reuse remains gated on current API/license/security review (see `docs/PHASE1-RESEARCH.md`).

Phase 2 loader adapters consume the same manifests/download services. Phase 3 content providers share a dependency resolver and transactional installer. Phase 4 imports are read-only against the original Prism tree. Phase 5 owns terminal restoration and event-driven rendering only, with no duplicated domain logic. Phase 6 adds backup/rollback and further isolated adapters. Dynamic plugin loading is deferred until the engine is stable.

## Phase 1 services implemented so far

`downloads` owns a reusable HTTPS client, bounded semaphore/task queue, cancellation, chunked writes, full size/hash verification, range-resume semantics and per-content locks. Cached objects use `cache/objects/sha1/<prefix>/<hash>` and are shared between instances; partial files never occupy the completed object name. A watch channel exposes throttled last-transfer progress without a permanent rendering/polling task. Tokio is initialized lazily only for network/Java CLI commands, not help/config/instance listing/doctor.

`minecraft` validates the dynamic official index, snapshots it atomically for explicitly requested offline use, follows hash-bound metadata descriptors, parses bounded library/asset models and prepares shared-cache downloads. It refuses unsupported inheritance/rule/legacy cases. It is not yet an installer/launch builder or an entitlement verifier.

`java` searches bounded, deduplicated JAVA_HOME/PATH/managed candidates, executes fixed bounded property probes without shells, normalizes architecture and resolves the exact metadata-declared major. dev.3 adds installation/preparation/process/log services described above. Authentication, secure accounts and real game validation remain incomplete, never bypassed. PortableMC reuse evaluation and official API observations are in `docs/PHASE1-RESEARCH.md`.
