# Known issues and incomplete work

> **This is an experimental technical Pre-Alpha. Minecraft authentication and gameplay are not available in this release.** Nothing installed, prepared or joined has been validated in game.

## dev.13 additions
- **Installer:**
  - **No release yet:** no GitHub Release has been published, so `install.sh` builds from source (Rust 1.100+ and a C compiler).
  - **Release binaries:** they exist for Linux x86_64 with glibc 2.34+ only. Source builds on other architectures (for example aarch64) are allowed but untested.
  - **ShellCheck:** it was not available on the development machine, so the scripts were checked with `bash -n` and the scenario harness only.
- **Renamed to TUI MC Launcher:** the executable is now `tui-mc` (it was `prism`).
  - **Data directories:** the default directories are `tui-mc-launcher` (they were `prism-cli`). While none of the new directories exists, existing `prism-cli` directories keep being used (`tui-mc doctor` reports it); nothing is moved.
  - **Kept for compatibility:** files inside instances keep their `.prism*` names (`.prism-installation.json`, `.prism/`), and the former environment variables `PRISM_TUI_ASCII` and `PRISM_TUI_KEYBOARD` are still read.
  - **Not renamed:** test and benchmark variables (`PRISM_SMOKE_BIN`, `PRISM_FUZZ_SECONDS`, …) and the sandbox's internal mount paths are internal and keep their names.
- **Minecraft's game files are not downloaded (temporary):** this build does not download Minecraft's client, Mojang's libraries or the game assets, because sign-in and game-ownership verification are not available.
  - **What is refused:** preparing or repairing an instance, installing or removing a mod loader, creating an instance with a loader or with "Prepare now", creating a modpack instance that needs a loader, importing a Prism Launcher instance that uses a loader, and `tui-mc version fetch`. Each refusal happens in the core, explains why in English or French, and changes nothing.
  - **What still works:** metadata, metadata-only instances, Java runtimes, Modrinth search, resource packs and datapacks, worlds, servers, settings, and local inspection (`instance info`, `instance verify`).
  - **Instances prepared by earlier development builds:** they stay usable for content management (mods, shader packs, modpack updates that keep their loader). Their files are never removed.
  - **No bypass:** no environment variable, option or setting lifts the restriction.
  - **How it will be lifted:** only after Microsoft sign-in is approved and implemented and an ownership (entitlement) check runs before preparation. The change is then made in the source (`crates/core/src/game_files.rs`): the build-wide constant becomes a check of a verified, owned account, and the guard test `the_build_restricts_and_names_the_restriction` is updated deliberately. Mojang has not approved this project, and nothing in this build implies that.
- **No signatures:** archives come with SHA-256 checksums only. They are not signed with a project key, so a checksum downloaded from the same place proves integrity, not origin. The release workflow is designed to add a GitHub build-provenance attestation, but it has never run: no attestation exists yet.
- **Report a bug:** the sanitized report removes your home directory, user and host names, e-mail and IP addresses, URL credentials and queries, tokens and, by default, instance names. It cannot recognize every personal string: a world, server or mod name you typed into a setting or error can still appear. Read the report before sharing it. `o` opens the project's issue page in your browser after a confirmation; nothing is attached or sent.
- **Cache cleanup leaves lock files:** an object's `.lock` file is kept after its object is removed (another process may hold it). They are empty and harmless.
- **Cache cleanup and symbolic links:** a cache directory reached through a symbolic link (for example `~/.cache` linked to another disk) is refused, not followed. Use `--root` or point `XDG_CACHE_HOME` at the real directory.
- **Theoretical race in cleanup (not reproduced):** between the final check of a cached file and its removal, another process with write access to the cache could swap the file. Removal never follows symbolic links and is limited to the cache directory, so the impact is limited to removing a different cache file. A launcher process cannot trigger it: it holds the shared cache lock during installs.
- **Instance Java "automatic":** when a global default Java is set, an instance cannot override it back to automatic selection; it can choose a specific runtime. Clear the global default to return to automatic selection everywhere.
- **Edited settings files with inner comments:** saving keeps the original as `<file>.before-edit-<time>-<n>` next to it, because comments inside tables cannot be preserved. These copies are not cleaned up automatically.
- **Coverage:** branch coverage needs a nightly toolchain and was not measured; line and region coverage are reported.
- **Fuzzing:** the stable campaign is a bounded random mutation run without coverage guidance. The coverage-guided libFuzzer harnesses (`fuzz/`) are written and type-checked but need a nightly toolchain, which was not installed, so they were not run.

## dev.12 additions
- **Localization:**
  - Core-engine messages (shared with the CLI) and provider texts stay English in the French interface (docs/LOCALIZATION.md). Task titles are localized since dev.13.
  - No other language is shipped: no reviewed translation exists.
- **Launch settings:** editing them does not make gameplay possible; authentication is still blocked. Environment variables are edited in the files only (`[launch.environment]`, `launch.toml`). TOML comments other than the leading header are not preserved when a settings file is saved.
- **Modpack updates in the TUI:** an update that changes the mod loader or Minecraft version is explained and left to `tui-mc modpack update`.
- **Cache cleanup:**
  - Only the download cache is cleaned. Unused managed Java runtimes and shared libraries or assets no installation references are reported but not removed: that needs a verified reference check across installations.
  - Cleaning "Files no instance uses" can remove the cached copy of a locally imported file that is no longer installed (it cannot be downloaded again).
  - Files modified in the last 10 minutes (partial downloads: 1 hour) are left alone.
  - The TUI refuses to clean while its own tasks run. Another launcher process's downloads are protected by the object locks and the age rule.
- **Home organization:**
  - Icons are built-in symbols only (no images).
  - Last-played and play-time sorts have nothing to sort by until launches are possible.
  - Moving an instance (`K`/`J`) switches to manual order.
- **Downloads:** the separate limit for metadata requests means up to 4 extra connections during large downloads; Modrinth's rate limit counts requests, not connections, so it is unaffected.
- **Instance listing:** an unreadable instance directory is reported on Home and skipped; the CLI's `instance list` still fails on it (by design: it is a script interface).

## dev.11 additions
- **Text size:** TUI MC Launcher cannot change the terminal's font size. Konsole (checked on 26.08) and other terminals offer no documented, reliable way for a program to change its own running session's font. Use the terminal's zoom (Konsole: Ctrl++ / Ctrl+- / Ctrl+0); Settings › Appearance explains it per terminal. Display density is unrelated to the font.
- **External changes:** content changed outside the launcher (another `tui-mc` command, a file manager) is not watched; nothing polls the disk. Press F5 on the screen to re-read it. Changes made by the TUI itself refresh automatically.
- **Localization coverage:** only English and French are shipped. Messages produced inside existing workflows are still English, in both languages:
  - installation review lines, conflict diagnostics;
  - task titles and results;
  - world, server, datapack and shader-editor notices;
  - help action descriptions.
  Arabic right-to-left text is not supported by the terminal stack (docs/LOCALIZATION.md).
- **Settings (resolved in dev.12):** Minecraft defaults are now edited in Settings › Minecraft defaults, and the download cache is cleaned from Settings › Storage after a reference check. The cache and Java *locations* remain informational.
- **Repository URL:** About shows "not configured", because the project declares no repository URL. Set `TUI_MC_REPOSITORY_URL` at build time once one exists.
- **Creation:**
  - Creating with a loader always prepares the game (the loader installation needs it).
  - Instance icons and groups: resolved in dev.12 (Home `i` and `m`).
  - The loader "recommended" marker exists only for Forge and NeoForge (published promotions).
- **Metadata cache:**
  - Memory only: a new TUI session or CLI command starts empty, so the first plan of a session still sends one request per project.
  - Entries stay fresh for 10 minutes. A project updated on Modrinth within that window is seen on the next revalidation; files are always verified.
- **Interrupted-task detection:** needs `/proc` (Linux) for the process start time. On other platforms only the pid can be tested, and a record from another process with the same pid stays "running" until that process ends.
- **Size and memory:** the code grew by about 0.4 MiB of `.text`. The binaries are smaller than dev.10 only because release builds now use fat LTO, which also makes them build about 40 % longer. The first frame is unchanged within the noise (±0.4 ms). Screen switches remain about 1.1 ms, mostly terminal round trip. See docs/BENCHMARKS.md.

## dev.10 additions

- **Authentication and gameplay:** still blocked pending Minecraft API approval. Nothing installed or joined has been validated in game.
- **Policies:**
  - Prefer Release is the default only where nothing is configured. Earlier unconfigured installs behaved like Strict Release (refused). They now get a proposal that needs approval: nothing is installed without consent.
  - Exact dependency pins to pre-releases (e.g. Iris → a Sodium beta) now need approval under every policy except Beta / Allow All. Scripts that relied on the dev.6 "explained exception" need `--approve-prerelease`.
- **Conflict reports:** the planner continues past genuine conflicts but stops at provider failures and the 256-item / 4,096-step bound (reported as incomplete). Duplicate mod identifiers inside JARs are reported by `mod audit`, not by the planner, because they need the downloaded files.
- **Large selections:** requests stay at one version list per project; there is no metadata cache across plans or sessions yet. The 256-project bound is a deliberate limit.
- **Persistent selections:** the restore check needs the network (two bulk requests). Offline, entries are restored unchecked and a note says so through the task error.
- **Task history:** interruption detection uses the recorded process id (`kill(pid, 0)` on Unix). A reused pid could keep a dead launcher's task "running" until that process exits. On Windows, earlier running records are marked interrupted.
- **Datapack screen:** Modrinth search uses the `datapack` loader facet. Activation still needs the world's `DataPacks` record. Behaviour is never validated in game.
- **Realms:** not implemented. The metadata declares `--quickPlayRealms ${quickPlayRealms}` behind `is_quick_play_realms`, but Realm ids come only from the authenticated Realms API, so no controls are shown until authentication is approved.
- **OptiFine:** still detection only (no verified configuration format).
- **Cross-platform:** Windows/macOS compilation still not run (no target standard libraries or cross C toolchain in the environment).

## dev.9 additions

- **Direct joining is not validated in game.** Authentication is still pending, so the arguments are tested with fixtures, official metadata and real client JARs, and the launch stops at the authentication gate. Whether Minecraft actually opens the world or server has not been observed.
- **Quick Play:**
  - Singleplayer needs 1.20 (23w14a) or newer. Older versions are refused, with a normal-launch hint.
  - Realms Quick Play is not implemented.
  - `quickPlayPath` (the game's own log) is not enabled.
- **Loaders:** Forge and NeoForge inherit the vanilla Quick Play rules, but passing them through to the game is untested.
- **Legacy `--server/--port` with SRV:** old clients cannot follow SRV records themselves. For an address without a port, TUI MC Launcher resolves SRV and passes the target host, so the handshake carries the target instead of the configured name.
- **SRV selection:** TUI MC Launcher applies RFC 2782 priority and weight, while vanilla takes the first record. They agree with a single record.
- **DNS without resolv.conf:** with no readable `/etc/resolv.conf` (Windows), SRV is not checked and the default port is used.
- **Proxies:** when `HTTPS_PROXY` is set, target names are resolved by the proxy, so the public-address resolver cannot see them. Only the name and literal checks apply in that case (dev.8 review).
- **Pause/resume:** a pause cancels the current step at a safe point.
  - Downloads resume from verified partial files; non-download steps such as verification or extraction restart on resume.
  - Paused tasks are kept only for the TUI session.
  - The quit dialog does not list paused tasks; their partial downloads stay in the cache.
  - Per-file queueing inside the download manager is shown through progress, not as separate "queued" tasks.
- **Resource-pack priority** follows Minecraft's documented order (last entry wins). It has not been validated in game.
- **Datapacks:**
  - Activation needs the world's `DataPacks` record (written by 1.13+ when the world is opened).
  - The game also auto-enables new packs it finds on load.
  - Datapack behaviour is never validated, and the TUI lists datapacks read-only.
- **Scheduled backups** run only while the TUI is open; nothing is installed in the system. Very old worlds that write `session.lock` timestamps without locking are not detected by the lock probe.
- **World transfers:** mod differences are estimated from JAR file names. The data-version check needs a prepared destination; otherwise it falls back to comparing version names.
- **Prism export:**
  - The format was compared against a real Prism Launcher 11.1.1 instance (read-only): same `[General]` keys and component shape.
  - Prism 11 writes `ConfigVersion=1.3`; TUI MC Launcher writes 1.2, which newer versions upgrade.
  - Importing in the Prism GUI was not exercised. It would open a window on the developer's desktop; it remains a manual check on a copy of an instance.
- **Cross-platform:** the Windows and macOS checks were not run. The private rustup has no Windows/macOS standard libraries, and `ring` needs a cross C toolchain (MinGW/clang) for the target. Code paths are `cfg`-guarded (lock probing, DNS configuration, directory publication), but native runtime validation is pending.
- **OptiFine:** detection only. No reliable public documentation of its selection storage was found (unchanged since dev.8).

## dev.8 additions

- **Authentication and gameplay:** still blocked pending Minecraft API approval. The live console was validated with existing logs and a controlled stand-in session, never a real game.
- **Deferred:**
  - **Pause/resume:** cancelled downloads keep verified partial data and resume through HTTP Range on the next attempt, but no pause control exists yet; the TUI shows none rather than a non-functional one.
  - **Resource-pack ordering inside the TUI:** use `tui-mc resourcepack enable <pack> --position …`.
  - **Periodic world backups:** only the automatic backup before deletion exists.
- **Batch atomicity:** one transaction per content kind (mods, shader packs, resource packs). A failure in a later kind leaves earlier kinds applied and says so; the selection is kept.
- **Ctrl-Enter** is only distinguishable with the keyboard disambiguation protocol, enabled automatically on kitty, WezTerm, foot and Ghostty, or with `TUI_MC_KEYBOARD=enhanced`. Everywhere else, `i` installs the selection.
- **Redirects:** only to allow-listed storage hosts (GitHub/GitLab release storage, raw.githubusercontent.com, cdn.modrinth.com). Live GitHub redirects were not exercised in this milestone; local fixtures cover them. A proxy given by host name that resolves to a private address is refused by the public-address resolver; give it as an IP literal.
- **Server status** does not resolve DNS SRV records: give `host:port` for SRV-only servers. The check is status only, never a join test.
- **NBT** nesting is limited to 64 levels (the game allows 512), to stay within thread stacks. Real `level.dat`/`servers.dat` files nest about ten levels.
- **World "in use" detection** relies on this launcher's process lock. A game started by another launcher on the same folder is not detected.
- **Prism export** is round-trip tested with this launcher's importer only, not yet opened in Prism Launcher. Dependency components other than intermediary (LWJGL) are left for Prism to resolve. Environment variables, the Java path and custom game arguments are not exported.
- **OptiFine:** detected only. Its selection storage (`optionsshaders.txt`) is undocumented upstream and unverified, so nothing is written for it.
- **Oculus:** `oculus.properties` is written with Iris's keys (verified from source). Oculus's simpler option-condition parsing (no `1`/`0` booleans) is not modelled separately.

Milestone `0.1.0-dev.5` is experimental, **not stable or validated as playable**.

## dev.7 additions

- **TUI scope:** functional dashboard, content manager, browser, shader editor, tasks and import. Not yet: live log viewer, world/server screens, resource-pack ordering (CLI only), global settings editing beyond theme/memory, pause/resume (not offered), keybinding customization. Launch is shown as disabled (authentication pending).
- **TUI terminal support:** tested in a real PTY (xterm-256color). Not tested on Windows/macOS terminals or a true 16-color terminal; Unicode width follows Ratatui (ambiguous-width characters such as `…` count as one cell).
- **Shader classification is heuristic evidence, not Iris behavior:** Iris applies `.txt` values to every discovered option; TUI MC Launcher refuses edits to entries it classifies as internal macros (undocumented, not on screens/profiles/sliders, defined only in program files or inside preprocessor conditionals) or single-value informational entries. Hidden documented options stay editable.
- **Modpack updates:** Minecraft-version changes are refused in place; removing the loader is refused; the interrupted-update path is covered by an injected-failure test (a real SIGINT mid-apply was not achieved: the live update finished in 0.13 s). Pack files you updated through `mod update` are kept and reported.
- **Prism import:** modern OneSix instances only; custom components, `patches/` and jar mods are reported unsupported; Java path and commands are never imported; CurseForge-managed Prism mods stay unmanaged; tested on synthetic fixtures and one real Prism 9 Flatpak instance (Fabric 26.3, imported without saves).
- **Not done (investigated):** HTTPS redirect following for `.mrpack` downloads (still refused), Oculus/OptiFine configuration writing (formats unverified), processor memory limits (RLIMIT_AS breaks JVMs).
- **Measured regressions vs dev.6:** release binary +20.2 % (TUI build) / +5.8 % (CLI-only); short-command RSS +0.8–1.4 MiB (TUI build). See docs/BENCHMARKS.md.

## dev.6 additions

- **No gameplay validation.** Mods, shader packs, resource packs and modpacks are verified and placed, never executed; visual/gameplay compatibility is not claimed. Authentication remains blocked.
- **Dependency pins:** an exact `version_id` declared by a dependency is honoured for new installs even outside the channel (flagged; `--strict` refuses). Installed dependencies are never replaced implicitly; two different exact pins on one project are refused. Modrinth's `version_id` is not documented as "exact" vs "minimum"; TUI MC Launcher treats it as exact.
- **Records from dev.5 / modpacks** have no dependency declarations (`dependencies_known=false`): reverse-dependency guards and `--prune` are conservative for them until the entry is updated.
- **Update checks** issue one Modrinth request per managed project (sequential; ~0.77 s for 49 mods, ~1.45 s for 75); bulk `version_files/update` is not used because it cannot express the full policy.
- **Modpacks:** only `.mrpack` format 1; downloads that redirect (e.g. GitHub release assets) are refused because the HTTPS client does not follow redirects; whole-pack version updates are not implemented (per-mod updates are); overrides that collide with listed downloads are refused; Vanilla packs need `instance prepare` afterwards.
- **Shaders:** only Iris configuration is written (Oculus/OptiFine detected but their formats are unverified). Settings follow Iris's parser except: values are validated on write (Iris accepts any string), unknown keys are preserved, `*` uses declaration order, Iris's diamond-inheritance quirk is not reproduced. `shaders.properties` preprocessing is not evaluated (Iris also reads screens/profiles/sliders raw).
- **Resource packs:** format compatibility is not visual validation; the options.txt list order (last = highest priority) follows the game's serialization but was not confirmed in-game.
- **Installation record schema 2:** a dev.5 binary reports "unsupported installation record schema". To downgrade, move `.prism-installation.json` aside and run `instance prepare` / the loader install with the dev.5 binary (verified cache makes it offline-capable). The rollback generation is lost in that case.
- **Measured regressions vs dev.5 (same host):** release binary +23.3 %, `--help` +0.3–0.5 ms, short-command RSS +0.6–1.0 MiB, offline-preparation peak RSS ≈ +2 MiB (16.3 vs 14.3 MiB; a larger binary plus decoding the previous generation at commit). See docs/BENCHMARKS.md.
- **Processor memory:** no address-space limit (breaks JVMs); per-file size, CPU time and wall time remain bounded.
- **zlib-ng warning** is shown before Forge/NeoForge processors whenever the selected runtime links the system zlib-ng, even when a cached plan means no processor will run.
- **CurseForge** is disabled pending an approved API key (docs/CURSEFORGE.md).

## dev.5 additions

- **No loader has been gameplay-tested.** Fabric, Quilt, Forge and NeoForge preparation is verified; authenticated launch is blocked by pending Minecraft approval.
- **Forge on zlib-ng systems (Fedora 40+, others):** Java runtimes linking the system zlib (including Mojang's official Java 17 runtime on Fedora 44) produce bytes that differ from Forge's declared processor output hashes, so installation is refused. Workaround: `tui-mc forge install ID --java /usr/lib/jvm/java-25-openjdk/bin/java` (any Java ≥ the Minecraft requirement whose `libzip` bundles zlib). The check is never disabled. Upstream reports: PrismLauncher#3889, PrismLauncher/ForgeWrapper#3.
- Forge/NeoForge processors require Linux with `bwrap` and `prlimit` at system paths; Windows/macOS installation is unsupported. Legacy Forge (<1.13) and NeoForge 1.20.1 (`net.neoforged:forge` artifact) are unsupported. NeoForge snapshot builds have no derivable Minecraft id and are not listed per version.
- Generated loader files (`prism-local:`) are verified against declared hashes where installers declare them; otherwise against launcher-computed hashes after a sandboxed run (integrity, not upstream authenticity).
- The sandbox is namespace isolation (bubblewrap), not a VM; installer processors are still untrusted code.
- Modrinth: no mod update, rollback, optional-dependency display, CurseForge or local-JAR import yet. Removing a mod keeps dependencies installed with it. Requests are not proactively rate-limited beyond sequential use; HTTP 429 is reported.
- Secret Service: locked-keyring behaviour was not exercised against a real keyring (would require locking the developer's wallet); a disposable headless KWallet cannot be created without an interactive prompt.
- Peak RSS during offline preparation is ~14 MiB (from ~21–22 MiB in dev.4); installation records still duplicate absolute paths/URLs across two generations (3.7 MB for 26.3).
- Release binary grew 13.1 % (7,365,320 → 8,326,632 bytes); short-command RSS grew ~0.9 MiB.

## Retained from dev.4

- Locally executable Phase 0 review/repair gates are complete; external license/hosted-CI/platform validation gates remain. Phase 1 is in progress, not complete. All later feature families are retained in `docs/FEATURES.md`.
- Production Microsoft/Xbox/Minecraft authentication and ownership-gated offline sessions remain disabled. An Entra application registration exists; Minecraft approval is pending and no client ID is configured. Metadata list/select/remove and Linux Secret Service helper infrastructure exist; OAuth PKCE/state/loopback/device/refresh are mock-tested only. Real isolated secure-store success and Windows/macOS adapters remain unvalidated/unavailable. No guest/token bypass; a controlled Java fixture is not authenticated Minecraft.
- Java discovery/probing, verified official installation/recovery/repair, canonical shared leases, listing/info/confirmed removal and inherited settings are implemented. Official catalog coverage is limited (no Linux ARM64); unavailable requirements need a compatible manual runtime. Fabric Java minimum is combined with Minecraft's exact major; unknown/incompatible requirements fail. Automatic unused-runtime collection and mods/modpacks/import/export/world/server/shader/resourcepack management remain planned.
- Vanilla client/library/asset/logging layouts, classpaths, regex/feature/OS rules, bounded native extraction and legacy asset layouts are implemented. Real latest-release and 1.7.10 preparation passed; broad Alpha/Beta and inherited metadata remain unsupported, as do libraries without verified descriptors. OS-version rules fail when the host version is unavailable (currently detected on Linux only). These tests establish preparation/integrity, not successful gameplay or every old/native platform combination.
- Downloads use known SHA-1/size and HTTPS; integrity is not a signature/safety guarantee. Redirects are refused. Limits: JSON 8 MiB, artifacts 4 GiB, concurrency 1–16 (CLI 4), two retries. Aggregate throttled text progress exists, not a graphical bar. No bandwidth limiter, explicit pause, conditional TTL or automatic partial-cache purge. Integer Retry-After up to 30 seconds is honored; longer/date-form instructions stop retries.
- Fabric preparation/upgrade/removal/rollback uses official profiles/Maven and shared Vanilla preparation. Latest and 1.20.1 live preparation do not establish gameplay or every loader/version combination. Fabric API is separate/uninstalled; other loaders remain planned. One previous installation pointer/native generation is retained, not a general user-file snapshot. Shared version-path replacements are verified, but arbitrary upstream replacement at identical coordinates is not multi-version content isolation. A post-commit cleanup error is reported even though the new pointer may already be durable; inspect state before retrying. Default Fabric creation can leave metadata if preparation fails; retry `fabric install`.
- Async commands handle Ctrl-C and Unix SIGTERM/SIGHUP cooperatively. The child supervisor implements direct-child graceful SIGTERM, confirmed force-stop, exclusion, log persistence and exit/history/playtime with controlled-process tests. It does not sandbox/reap arbitrary mod descendants. SIGKILL/power loss cannot run cleanup; an interrupted supervisor record is reported as unknown, never blindly signalled by PID. Runtime leases disappear if a supervisor is forcibly killed.
- Persistent console data is capped at 64 MiB/launch; descendants retaining pipes trigger bounded 3-second drain and `logs_truncated`. No total-history retention/pruning policy, live syntax colors or advanced crash-cause analyzer exists. Redaction covers known credentials/profile IDs/environment values and common secret-key patterns; it cannot guarantee removal of arbitrary personal data or transformed secrets. Sharing remains unimplemented and requires future explicit confirmation.
- Detached CLI startup is implemented behind the unavailable auth provider, but real production detached orchestration is unvalidated. A separate controlled supervisor was tested, not an authenticated detached game. Native Windows graceful stop/control is unsupported. First-party paths must fit Unix socket path limits.
- Default instance creation reserves metadata/empty `minecraft/`; `--loader` (which also prepares content) is temporarily refused in this pre-alpha. Bare version IDs are syntactically checked, not gameplay-validated. `info` labels unverified state; offline `verify` reports content integrity only. Missing prepared game/native directories and unbound classpath entries require repair. Do not mistake records/cache objects for playable instances.
- Creation now uses locked staging and atomic publication, with explicit cleanup/recovery. `instance recover` or the next create cleans recognized uncommitted scratch only. Unexpected files/nonempty game directories and legacy incomplete final directories are preserved for manual recovery. No general delete/repair command exists yet.
- Paths must be controlled by the trusted OS user. Unix regular-file opens reject final symlinks without the old check/open race; writes reject existing ancestor symlinks. Hostile same-user ancestor replacement is still not sandboxed. No untrusted import support before stronger confinement. Linux uses atomic no-replacement directory publication; other platforms remain experimental.
- Only configuration schema 1 exists. Future versions are refused; automatic migrations are not claimed. Directory flush durability is implemented only on Unix and depends on filesystem behavior.
- System reporting currently includes only OS, architecture and available parallelism. The latter is **not** a claim about physical cores. GPU/memory/kernel/distro/desktop/monitoring fields are not fabricated.
- Only local Fedora execution has been validated. Other Linux distributions, Windows/macOS, display servers, GPUs and desktops are not established supported configurations. CI definitions alone do not prove support.
- CLI argument-parser errors/help/version are textual even with `--json`. JSON applies to implemented command results and runtime errors; log follow uses JSONL. Failed `doctor` reports checks on stdout with exit 1. Runtime removal and forced stop require explicit `--yes`. No interactive confirmation is silently assumed.
- The project is MIT-licensed (`LICENSE`). Approved OAuth application/Minecraft service access, a CurseForge key, real owned-account launch and hosted CI remain external gates. No stable artifacts are published.
- Cargo deny reports reviewed, unsuppressed duplicate-version warnings for getrandom and platform-specific syn/windows-sys. Advisory checks have no ignores.
- Absolute latency/RAM targets are provisional; short-lived metadata commands have no persistent idle state. No Minecraft FPS claim is made. See `docs/BENCHMARKS.md` for actual measurements and limits.
