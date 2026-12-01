# Security policy

> **This is an experimental technical Pre-Alpha. Minecraft authentication and gameplay are not available in this release.** It has not had an independent security audit.

## Supported versions

Only the most recent pre-alpha release gets fixes. Development builds (`0.1.0-dev.*`) are not supported.

## Reporting a vulnerability

**Please do not report security problems in public issues, discussions or pull requests.**

Use GitHub's private vulnerability reporting: open the [Security tab](https://github.com/issafalame-sudo/Tui-MC-luncher/security) of the repository, then **Report a vulnerability**. The report is visible only to the maintainers. If that button is missing, open a public issue that says only that you need a private contact, **with no details**, and a maintainer will reply.

Please include:
- the affected version (`tui-mc --version`) and platform;
- what an attacker can do and what they need (a malicious modpack, a hostile server, local access…);
- steps or a minimal file that reproduces it;
- any sanitized logs. Never send real tokens or passwords: describe them instead.

This is a volunteer project without a security team, and no response time is guaranteed. Reports are acknowledged as soon as possible, and you are credited in the fix's release notes unless you prefer otherwise. Please give a reasonable time to fix the problem before disclosing it.

**In scope:**
- path traversal or overwrite through archives, modpacks, imports or provider metadata;
- command or argument injection;
- token or credential exposure;
- TLS or integrity-check bypass;
- terminal escape injection;
- privacy leaks in the diagnostic report;
- unsafe handling of symbolic links;
- destructive operations without confirmation.

**Not in scope:**
- **Mods doing what mods do.** Mods, shader packs and game code you choose to install run with your permissions; the launcher verifies downloads but cannot make a mod safe.
- **Vulnerabilities in Minecraft itself or in third-party services.** Report them to their owners.

**If you exposed a credential:** revoke it with the provider's official tools first.

## Design principles

- **No secrets anywhere:** no secrets in the source, no telemetry, no automatic uploads.
- **Authentication is fail-closed:** there is no offline or guest mode and no ownership bypass (AUTH_SETUP.md).
- **Downloads:**
  - HTTPS only;
  - TLS validation is never disabled;
  - sizes and hashes are verified before a file is used, and partial files are never published.
- **Untrusted input:** archives, metadata and imported instances are treated as untrusted, so extraction refuses traversal, links, special files and decompression bombs.
- **No surprise execution:** nothing from a mod, modpack or imported instance runs as a script or hook. Forge and NeoForge installer processors run only inside a bubblewrap sandbox, or not at all.
- **Destructive operations:**
  - they ask for confirmation, or need `--yes`;
  - where practical, they keep a backup or rollback copy.

This is not an audited security boundary. Do not point the launcher's data at an untrusted, shared writable directory.

## Current behavior

### dev.13
- **Game files (D9):** downloads of Minecraft's client, libraries and assets are refused in the core until sign-in and ownership verification exist.
  - **Download manager:** it refuses Mojang's library and asset hosts and the client/server JAR and mapping objects.
  - **No runtime switch:** nothing at run time lifts the restriction; only the core's own tests can, and that code is not in the build.
- **Diagnostic report (`tui-mc doctor report`, TUI Report a bug):**
  - **Removed:**
    - terminal control characters;
    - known secrets and secret-looking values;
    - URL credentials, queries and fragments;
    - e-mail and IP addresses;
    - the home directory, user name and host name;
    - instance names, unless added after a confirmation.
  - **Limits:** fields are size-limited, and it is written only to a *new* file (mode 0600, never following a symbolic link).
  - **Nothing is sent.** The issue tracker opens only when the build configured a repository URL, after a confirmation.
- **Cache cleanup and installs:** cleanup takes an exclusive cache lock, and installs, modpack operations, loader changes and runtime installs take a shared one, so a cleanup can no longer remove a file an install is about to use. Generated loader files, locally imported files and rollback versions are protected references (review findings F1, F2, F4).
- **JVM arguments:** options that run commands or load code are refused in launch settings and Prism imports:
  - `-XX:OnOutOfMemoryError`, `-XX:OnError`;
  - agents and `-Xrun`;
  - `-XX:VMOptionsFile`, `-XX:Flags`;
  - boot classpath and `--patch-module`;
  - heap-size aliases (F3).
- **CLI output:** text that comes from files or providers has terminal control characters removed before printing (F7).
- **Settings:** a global edit that would make an existing instance's settings invalid is refused (F8). Long text input is bounded (16 KiB) with a visible warning (F6).
- **Release tooling:**
  - archives contain only allow-listed files;
  - they are checked for unsafe paths and modes after creation, then extracted and smoke-tested;
  - GitHub Actions are pinned to commit SHAs with minimal permissions, and `scripts/check_workflows.py` enforces this.

### dev.12
- **Cache cleanup:**
  - Only files the download cache creates are candidates (strict name patterns under `objects/sha1/<2 hex>/` and `metadata/*.json`).
  - Each file is re-checked before removal: a regular file (symbolic links are never followed or removed); inside the expected directory (a tampered path is refused); unchanged since the preview; old enough; its object lock free (not being downloaded); still unreferenced by any instance's content, modpack (including the rollback archive) or installation records.
  - If any instance cannot be read, everything it could reference is protected.
  - Instances, worlds, backups, credentials, shared game files, Java runtimes and lock files are never removed.
  - Confirmation is required, and the TUI refuses while tasks run.
- **Settings editing:** the launch-settings parser and its rules apply to every edit. Heap and classpath overrides in JVM arguments are refused, and Java argument-injection environment variables are rejected. Saves take the document's lock, refuse fields changed elsewhere and replace the file atomically.
- **Wrong-instance results:** shader-editor and pack-order results are accepted only for the shown workspace (review finding F1).
- **Exceptions:** one-time pre-release exceptions also end when a paused batch is cancelled or a review is dropped (findings F2, F3).
- **Terminal safety:** instance names, group names and listing problems are drawn without control characters, so no escape sequences reach the terminal. Group names are bounded and cleaned; icons are built-in glyphs only.
- **Resolver:** provider metadata with an unsafe identifier or file name never reaches a plan; it becomes a diagnostic for that project.

### dev.11
- **About and URLs:**
  - About never invents a repository URL; one is shown only when configured at build time;
  - URLs are sanitized: https only, credentials, query and fragment removed, a restricted character set;
  - a URL opens only after an explicit key and a confirmation, as one argument to the desktop opener (no shell);
  - the build commit is read from `.git` files without running `git`.
- **Metadata cache:** caches only GET responses from `https://api.modrinth.com/` (no credentials, no POSTs, no other hosts), in memory only, bounded (16 MiB, 2,048 entries). An unparseable body is dropped. Cached metadata only chooses versions: downloads are still verified (SHA-1/SHA-512), and stale-plan and target checks run in `apply`.
- **Plans and approvals:** the plan fingerprint now covers the Minecraft version and loader facets, and `apply` refuses a plan made for another target. TUI single-plan confirmations list the pre-releases they approve. One-time exceptions never outlive their review.
- **Keybinding edits:** validated as a whole (unknown actions, reserved keys Esc, Ctrl-C, ? and F1, conflicts) before `tui-keys.toml` is replaced atomically.
- **State files:** history is bounded on disk. Newer-schema selection or history files are never overwritten, and unreadable or oversized ones are kept aside. `tui.toml` is written under a lock.
- **Task history:** process identity uses the boot id, process start time and a nonce, so a reused pid is never mistaken for the launcher.
- **Datapacks:** the folder opener uses validated world paths and creates nothing.

### dev.10
- **Pre-release approval:**
  - A plan with pre-releases the user did not choose or allow cannot be applied without an approval bound to its SHA-256 fingerprint (instance, kind, policy, resolved versions and file hashes); `apply` re-checks it.
  - One-time exceptions are never turned into persistent rules unless `--remember` is given.
  - Dependency, compatibility, incompatibility and hash checks are unchanged under every policy.
- **Persistent TUI state:**
  - Selections and task history live in `<data>/tui/` and hold no credentials or tokens.
  - Writes are atomic (temporary file, fsync, rename) under an advisory lock, and files are read with a 4 MiB bound without following links.
  - Unreadable files are kept aside under unique names, never deleted.
- **History sanitization:** messages and details pass the console redactor (token-like values), URL queries, fragments and `user:password@` are dropped, control characters are removed and lengths are bounded. Exports carry the same sanitized text.
- **Datapack import:** the archive is streamed into a private temporary copy with a length check, and that copy is validated and published (no re-read of the source after validation; 512 MiB bound; no in-memory buffering).
- **`session.lock`:** read-only lock files are probed with a shared lock.

### dev.9
- **Direct joins:**
  - World folders are validated (one plain component, no reserved characters), must contain `level.dat`, and may not be links.
  - Values are passed as separate process arguments, never through a shell. Supervisors get them the same way.
  - The authentication gate is unchanged, and there is no offline mode.
- **DNS:**
  - Only the system's configured nameservers are queried, and only for servers the user configured or selected.
  - Query ids are random; responses are validated by id, flags and question, and stray datagrams are ignored.
  - Name decompression has a loop guard, answers are limited to 64 KiB, timeouts are 2 seconds per attempt, and lookups are cancellable.
  - SRV targets must be valid host names; a "." target means "service not available".
- **World-in-use protection:** `session.lock` is probed with the same lock type Minecraft uses (POSIX `fcntl` / `LockFileEx`) without following links, and changes are refused while it is held.
- **Downloads:**
  - Resume uses `If-Range`, so a changed remote file never splices onto stale bytes; hashes are verified before publication as before.
  - Address checks also block 64:ff9b:1::/48, fec0::/10, Teredo and 6to4-embedded non-public IPv4.
- **Datapacks:** imports pass the archive policy (traversal, links, sizes, ratio). A pack without `data/` is refused as a resource pack. Functions are never executed.
- **`level.dat`:** edits are backed up first and refused while the world is open.
- **Prism export:** chat command history, user caches and the Essential mod's account folder are excluded. Mods may keep other secrets in their own folders, so the exported file list should be reviewed before sharing.
- **Automatic backup pruning** deletes only automatic backups unless the user opts in for manual ones.

### dev.8
- **Redirects:**
  - followed manually (automatic following stays off), at most 5 hops;
  - each hop re-validated: HTTPS only, no downgrade, no credentials or fragments, loop detection;
  - targets restricted to allow-listed release-storage hosts;
  - requests carry no authentication headers, so none can be forwarded.
- **SSRF and DNS rebinding:** download URLs naming loopback, private, link-local, CGNAT, unique-local or documentation addresses (or `localhost`, `.local`, `.internal`, single-label hosts) are refused. The production client's DNS resolver drops non-public addresses at connect time. Hashes and sizes are verified exactly as before.
- **NBT:** bounded depth (64), decompressed size (32 MiB), element counts and total nodes. Invalid modified UTF-8 is refused, never rewritten. Fuzz-style hostile inputs and a gzip bomb are tested.
- **Worlds and archives:**
  - imports go through the shared archive policy (safe names, no links or special entries, size and expansion-ratio limits);
  - folders are staged and published with a no-replace rename;
  - symbolic links are refused, never followed;
  - operations are refused while the game runs, and deletion takes a backup first.
- **Servers:** the status check contacts only the server the user selected, with a timeout and a 1 MiB reply bound. MOTD and version text are sanitized, and nothing scans the network.
- **Crash analysis and console:** read-only. Input is tail-bounded and redacted (token patterns), and control characters are removed before display or export.
- **Prism export:** never writes credentials, launcher records or journals, logs, the Java path or environment variables (which may hold secrets), and never executes anything.
- **TUI:**
  - worker panics no longer leave the terminal unrestored mid-session;
  - background results never replace an open dialog, so an unseen plan can't be confirmed by a stray key;
  - keybinding files can't rebind the recovery keys.

### dev.7

- **TUI**: no subprocess except `xdg-open` with the path as one argument (no shell); never starts without a terminal; pack/provider text is sanitized before display (no terminal escape sequences reach the screen); destructive actions require confirmation (instance deletion requires typing the identifier); dependency protections are enforced by core (the TUI does not offer `--force`).
- **Transactions**: journals record additions only after the file is created, so rollback never deletes a user's file; collisions are refused before any change; both content and pack journals are recovered before every operation; backups whose originals cannot be restored are preserved, not deleted.
- **Prism import**: read-only on the source (verified by path/size/mtime digests), skips links/special files and `.prism*` names, excludes logs/caches, never imports accounts, commands or Java paths; JVM arguments only if launch-setting validation accepts them; records are validated before use.
- **Content records** from any origin are validated (safe file names, identifiers) before paths are built.
- **Pack updates** re-verify every planned file under the lock and refuse if anything changed since the plan.

### dev.6

- **Content is untrusted**: mods, shader packs, resource packs and modpacks are verified (size, SHA-1, SHA-512) and copied; never executed, compiled or loaded by the launcher. Downloads only from `cdn.modrinth.com` (content) or the `.mrpack` spec allow-list (`cdn.modrinth.com`, `github.com`, `raw.githubusercontent.com`, `gitlab.com`) over HTTPS without credentials, redirects or ports.
- **Archives** (mods, shader packs, resource packs, `.mrpack`) pass the shared archive policy (portable names, case-insensitive duplicates, no links/special/encrypted entries, size and ratio limits). `.mrpack` paths refuse traversal, absolute/drive/backslash forms, launcher-owned names (`.prism*`, `instance.toml`) and download/override conflicts before any write.
- **Shader parsing** is bounded (4096 files, 4 MiB per file, 96 MiB total), resolves includes inside `shaders/` only (`..` clamped), detects cycles, refuses symlinks in directory packs, and never evaluates code. Written values must be declared allowed values.
- **Transactions**: multi-file content changes are journaled and rolled back after errors, cancellation or crashes; rollback only deletes files whose content still matches what it wrote. Modpack instances are created pending and removed on failure; `abandon` refuses any instance without the marker.
- **Privacy**: `mod scan --identify` sends SHA-1 hashes of unmanaged files to Modrinth only when requested. No telemetry.
- **Config edits** (`iris.properties`, per-pack settings, `options.txt`) are atomic, preserve unrelated lines, and hold the instance lock (which the launch supervisor holds while a game runs).
- **Processor hardening** from the dev.5 review: Java homes exposed to the sandbox must be real runtime homes (never `$HOME`), output hashing never follows processor-made symlinks, hostile stage contents are removable or quarantined, generated shared libraries are not overwritten across installations. Hash checks are never relaxed (zlib-ng is diagnosed, not bypassed).
- **CurseForge**: no key is embedded or borrowed; integration disabled (docs/CURSEFORGE.md).

### dev.5

- **Installer processors (Forge/NeoForge)** run only on explicit loader installation,
  only on Linux, and only via `/usr/bin/bwrap` under `/usr/bin/prlimit` (fixed paths,
  never `PATH`): `--unshare-all` (no network), `--die-with-parent`, `--new-session`,
  `--clearenv`; read-only `/usr`, `/bin`/`/lib*` layout and the public `/etc` files a
  JDK needs (`java`, `alternatives`, `ld.so.cache`, `localtime`, `crypto-policies`,
  `pki/java`); fresh `/proc`, `/dev`, tmpfs `/tmp`; no home, D-Bus, XDG runtime,
  keyring or launcher configuration. Writable: a private stage only. Inputs are
  read-only binds over that stage, so the shared cache cannot be altered. Limits:
  2 GiB file size, 4096 fds, 30 CPU minutes, no core dumps, 15-minute wall timeout,
  2 GiB processor heap, 1 MiB log per processor. Processors may not create links or
  special files. Declared output hashes are enforced; nothing is published unless
  every processor succeeded. The sandbox reduces, but does not eliminate, risk
  (kernel attack surface remains).
- Installer libraries only from allowlisted official hosts, path equal to the Maven
  coordinate; tokens expand strictly (unknown → refusal); argv only, no shell.
- Maven XML: DTDs/entities refused, never expanded.
- **Verification records** (`.prism/verification.json`) are advisory history.
  `instance verify` holds the instance operation lock while hashing (so it reports
  `busy` during another operation) and then writes the record best-effort; failure to
  write or read it never changes the reported integrity result or a committed install.
- **Modrinth**: API at `api.modrinth.com`, files only from `cdn.modrinth.com`,
  verified by size, SHA-1 and SHA-512; filenames must be plain `.jar`; mods are never
  installed into Vanilla instances and never executed by the launcher.
- **Secret Service**: helper at fixed `/usr/bin/secret-tool`; secrets on stdin only;
  missing items, backend errors and cancellation are distinct; no plaintext fallback.


- HTTPS metadata/cache/runtime/Fabric preparation and direct Java probes/child supervision are implemented. Production login/launch refuse unavailable authorization; no arbitrary token/guest bypass. Generic OAuth is local-mock tested, not production authentication. No shell-interpolated execution, telemetry or world deletion.
- Account metadata is separate from credentials/entitlement. Linux credentials use libsecret `secret-tool`/Secret Service with fixed arguments, stdin secrets, bounded zeroizing output, timeout/cancellation and reaping. Missing/locked backend fails explicitly; no plaintext fallback. Treat PATH/helper installation as trusted executable selection. Real isolated Secret Service success and Windows/macOS adapters remain unvalidated/unavailable.
- PKCE S256 uses secure RNG/SHA-256, state uses constant-time HMAC validation, callbacks bind loopback with bounded request size/time and exact Host/path/state checks. OAuth responses/errors are bounded/redacted; refresh borrows old credentials so failures retain them. No client secret is used. Transient HTTP/JSON library allocations are not guaranteed zeroized, and no process-memory secrecy guarantee is claimed.
- Loader changes use official metadata/Maven and verified files with one atomic installation pointer and a verified rollback target; no downloaded installer/scripts or Fabric API mod are executed/installed. SHA-1 is integrity metadata, not a signature or trust guarantee. Custom JVM main-class/classpath/heap overrides and Java-injection environment variables are rejected.
- Portable instance IDs reject traversal, separators, control characters and reserved Windows device names. Unicode display names are separate.
- Unix metadata opens use no-follow/nonblocking flags and validate the opened descriptor; writes reject existing ancestor symlinks. Reads/writes are size-bounded. Initial metadata writes use no-clobber persistence/private temporary files; staged instances are synced and atomically published on Linux under an OS lock, with restricted cleanup/recovery.
- Corrupt configuration is not overwritten. Parser error excerpts/config contents are not printed or logged.
- Unsupported schemas are refused. Incomplete instance directories are reported, not silently removed.

- Downloads accept HTTPS without URL credentials/fragments, refuse redirects, enforce size/hash limits and never publish partial files. Cache repair replaces only launcher-owned cache objects after verification, under the content hash lock. Cancellation drains file writes and unlocks cooperatively. API/body/credential data is not included in transport errors.
- Java probes are explicit operations, not startup scans: absolute resolved executable, fixed argument array, removed Java argument-injection environment options, bounded stdout/stderr, timeout and child reaping. Probing still executes the selected local program; do not point JAVA_HOME/PATH at untrusted executables.
- Official runtime manifests are hash-verified and restricted to first-party HTTPS sources. Raw files are verified before isolated installation, manifest links resolve only to manifest files and are copied (no filesystem symlinks). No installer scripts are executed. Active shared leases prevent ordinary concurrent removal/repair.
- Native ZIP extraction rejects traversal, aliases, links/special/encrypted entries, duplicate names and count/expanded-size/compression-ratio excesses; it checks decompressed lengths/CRC and publishes only owned native generations. Malicious-archive fixtures passed; this is not a universal proof against every archive attack.
- Known credentials/profile IDs and explicit environment values are redacted before console/persistent logs, with additional common secret-key patterns and bounded line/retention sizes. Tests use only synthetic secrets. Arbitrarily transformed secrets or all personal data cannot be guaranteed redacted; no public log-sharing feature is enabled.
- Process stop uses the live instance supervisor socket, not an external saved PID. Forced stop requires explicit permission. Failed supervision kills/reaps its directly owned child rather than silently abandoning it; SIGKILL/power loss and arbitrary mod descendants cannot be fully controlled. Imported hooks are not executed.

**Not guaranteed:** confinement against malicious same-user concurrent ancestor replacement, power-loss recovery on every filesystem, native non-Linux behavior, mod safety, unavailable credential storage or universal archive/log-redaction safety. See `KNOWN_ISSUES.md`. Untrusted instance/modpack imports remain unsupported. Mods and JARs can execute arbitrary code; hash verification cannot prove they are safe.

## Review and reporting

Run `cargo audit`, `cargo deny check` and a secret scan before delivery. Audit findings and database freshness must be reported, not hidden by broad ignore rules. CI defines the same dependency gates; running a scan does not guarantee absence of vulnerabilities.

`cargo deny` checks all third-party licenses (including dev dependencies). Its private-workspace exception applies only to the two unpublished first-party crates while the owner selects a distribution license; it does not grant redistribution rights or waive any dependency advisory. Public distribution remains blocked until that decision.

Report suspected problems as described in "Reporting a vulnerability" above; do not post tokens, personal paths, credentials, world data or exploit-sensitive logs in public issues.

Future authentication must use an authorized application, official service contracts, ownership checks and a secure system credential store with explicit no-keyring handling. No plaintext-password/token fallback or TLS-validation bypass is permitted.
