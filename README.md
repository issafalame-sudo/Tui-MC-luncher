# TUI MC Launcher

A terminal-first launcher for Minecraft: Java Edition, written in Rust. It has a keyboard-driven text interface (TUI) and a scriptable command line (CLI), and both share one engine. The executable is `tui-mc`.

> **This is an experimental technical Pre-Alpha. Minecraft authentication and gameplay are not available in this release.**

TUI MC Launcher is an independent project by Xyssaf, and is not affiliated with or endorsed by:
- Mojang Studios or Microsoft;
- the Prism Launcher project;
- Modrinth or CurseForge.

It can import instances from Prism Launcher without modifying them. "Minecraft" is a trademark of Mojang Studios.

## Install

> **Experimental technical Pre-Alpha:** Minecraft sign-in and gameplay are not available, and Minecraft's game files are not downloaded (see below). Linux x86_64 is the tested platform.

### Option 1: from the source repository with `install.sh` (works today)

```sh
git clone https://github.com/issafalame-sudo/Tui-MC-luncher.git
cd Tui-MC-luncher
bash install.sh
tui-mc
```

**What `install.sh` does:**
- **Release first:** it looks for a published release binary that matches your system, and verifies its SHA-256 checksum and contents before running anything.
- **Source build otherwise:** **no release has been published yet**, so for now it offers to build this checkout with `cargo build --release --locked`. That needs Rust 1.100 or newer and a C compiler; if they are missing, it explains what to install for your distribution.
- **Where it installs:** `~/.local/bin/tui-mc`, or `--prefix DIR`.

**What it never does:**
- use `sudo`, install system packages, or edit your shell files;
- touch your launcher data.

If `~/.local/bin` is not in your `PATH`, it tells you how to add it.

`bash install.sh --help` lists the options (`--dry-run`, `--from-source`, `--pre-alpha`, `--archive`, `--prefix`). `bash uninstall.sh` removes only what the installer installed.

### Option 2: a precompiled binary from GitHub Releases (once published)

When a release is published on the [releases page](https://github.com/issafalame-sudo/Tui-MC-luncher/releases), download its archive and `SHA256SUMS`, then:

```sh
sha256sum -c SHA256SUMS
tar -xzf tui-mc-launcher-<version>-x86_64-linux.tar.gz
./tui-mc-launcher-<version>-x86_64-linux/tui-mc
```

You can also let the installer do it: `bash install.sh --pre-alpha` downloads and verifies the pre-alpha release, and `bash install.sh --archive FILE --checksums SHA256SUMS` installs an archive you already downloaded.

Details (file locations, PATH, uninstalling, data from development builds): [docs/INSTALL.md](docs/INSTALL.md).

## Temporary restriction in this pre-alpha

**TUI MC Launcher does not download Minecraft's game files** (the client, Mojang's libraries and the game assets) until Microsoft sign-in and game-ownership verification are available. This is a deliberate, temporary restriction, not a bug:
- **Refused:** preparing or repairing an instance, installing a mod loader (Fabric, Quilt, Forge, NeoForge), creating a modpack instance that needs a loader, importing a Prism Launcher instance that uses a loader, and `tui-mc version fetch`.
- **Before anything happens:** each refusal comes with an explanation, before anything is created or downloaded.
- **No bypass:** there is no option or setting to turn the restriction off.

It will be lifted only once sign-in and ownership checks exist. Mojang has **not** approved this project; nothing here implies that.

## What you can test

- **Instances:**
  - create instances from the official version list (metadata only), then rename, duplicate, delete with confirmation, organize (favorites, groups, sort order) and export them;
  - import Prism Launcher instances that use no mod loader (files only; read-only on the source).
- **Official Java runtimes:** install and verify them (`tui-mc java install --minecraft <version>`).
- **Modrinth:**
  - search mods, shader packs, resource packs, datapacks and modpacks, and read their details;
  - install resource packs and datapacks with a full review;
  - instances that were already prepared by an earlier development build keep full mod, shader and modpack management (updates, rollback, pinning).
- **Worlds and servers:** list, back up, restore, copy, import and export worlds; edit `servers.dat` and ping servers.
- **Settings:** global and per-instance launch settings, validated and saved atomically. The download cache is cleaned safely after a preview.
- **Diagnostics:** `tui-mc doctor`, crash-log analysis, and a privacy-sanitized bug report.
- **Interface:** the whole keyboard interface in English and French.

## What does not work yet

- **No Microsoft login and no playing.** Authentication needs an approved application, which this project does not have yet. There are no offline or fake accounts, and no account or ownership checks are bypassed.
- **No game files:** see the restriction above, which also means no new mod-loader instances.
- **CurseForge is unavailable** (no approved API access).
- **Platforms:** Linux x86_64 only, and only Fedora has been tested.
- See [docs/KNOWN_ISSUES.md](docs/KNOWN_ISSUES.md) for the full list.

## Quick start

Run `tui-mc` in a terminal to open the interactive interface (`tui-mc tui` does the same; from a script or pipe, `tui-mc` prints the help). To keep everything in a throwaway folder, add `--root`:

```sh
tui-mc --root ~/tui-mc-test
```

**In the TUI:**
- **Home** lists your instances: `n` creates one, Enter opens it, `s` opens Settings, `b` reports a bug, `?` shows every key, `q` quits.
- **Inside an instance**, the number keys switch screens: Overview, Mods, Browse Modrinth, Shaders, Resource packs, Worlds, Servers, Console, Tasks.

**From the command line:**

```sh
tui-mc instance create demo --version 1.21.1      # an example version; metadata only
tui-mc resourcepack install fresh-animations --instance demo --dry-run
tui-mc mod search sodium
tui-mc java install --minecraft 1.21.1
tui-mc instance list --json
tui-mc doctor
```

Every command has `--help`. Most also accept:
- `--json` for scripts;
- `--dry-run` for previews;
- `--yes` for non-interactive confirmation.

## Reporting bugs

1. **Make a sanitized diagnostic report:**
   - in the TUI: press `b` on Home, or use Settings › Advanced › Report a bug;
   - or from the command line: `tui-mc doctor report --output report.txt`.
2. **Read it.** It removes:
   - your home path, user and host names;
   - e-mail and IP addresses, tokens and URL credentials;
   - instance names, unless you add them.

   It cannot recognize every personal string, so review it before sharing.
3. **Open an issue** with the *Bug report* template on the [issue tracker](https://github.com/issafalame-sudo/Tui-MC-luncher/issues) and attach the report. Nothing is ever sent automatically, and there is no telemetry.

**Security problems:** don't open a public issue. Follow [docs/SECURITY.md](docs/SECURITY.md) instead.

**Test plan:** [docs/TESTER-GUIDE.md](docs/TESTER-GUIDE.md).

## Privacy

The launcher sends no telemetry and uploads nothing on its own. It contacts only:
- Mojang's official metadata and download servers;
- Modrinth's API and CDN;
- the mod loaders' official metadata servers;
- Minecraft servers you ping.

## Status and plans

This is a technical pre-alpha (0.1.0-dev.13 is the current development version). The first playable release needs Microsoft sign-in and game-ownership verification, which also lifts the game-file restriction above; neither exists yet. [docs/FEATURES.md](docs/FEATURES.md) lists every planned feature with its real status, and [docs/CHANGELOG.md](docs/CHANGELOG.md) records what changed.

## Documentation

- **Users and testers:**
  - [docs/INSTALL.md](docs/INSTALL.md): install, file locations, uninstall;
  - [docs/TESTER-GUIDE.md](docs/TESTER-GUIDE.md): what to test and how to report it;
  - [docs/KNOWN_ISSUES.md](docs/KNOWN_ISSUES.md): limitations;
  - [docs/TUI-NAVIGATION.md](docs/TUI-NAVIGATION.md): every key of the interface;
  - [docs/AUTH_SETUP.md](docs/AUTH_SETUP.md): why login is unavailable.
- **Contributors:**
  - [docs/CONTRIBUTING.md](docs/CONTRIBUTING.md): how to report bugs and contribute;
  - [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) and [docs/TESTING.md](docs/TESTING.md): how it is built and tested;
  - [docs/SECURITY.md](docs/SECURITY.md): the security policy and how to report vulnerabilities privately.
- **Project:** [docs/FEATURES.md](docs/FEATURES.md), [docs/CHANGELOG.md](docs/CHANGELOG.md) and [docs/BENCHMARKS.md](docs/BENCHMARKS.md).

## License

[MIT](LICENSE). Copyright (c) 2026 Xyssaf.

Third-party crates keep their own licenses. Release archives include `THIRD-PARTY-NOTICES.txt` and a software bill of materials (`SBOM.cdx.json`).
