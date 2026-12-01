# TUI MC Launcher

A terminal-first launcher for Minecraft: Java Edition, written in Rust. It has a keyboard-driven text interface (TUI) and a scriptable command line (CLI), and both share one engine. The executable is `tui-mc`.

> **This is an experimental technical Pre-Alpha. Minecraft authentication and gameplay are not available in this release.**

TUI MC Launcher is an independent project by Xyssaf, and is not affiliated with or endorsed by:
- Mojang Studios or Microsoft;
- the Prism Launcher project;
- Modrinth or CurseForge.

It can import instances from Prism Launcher without modifying them. "Minecraft" is a trademark of Mojang Studios.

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
- See [KNOWN_ISSUES.md](KNOWN_ISSUES.md) for the full list.

## Install

Download the archive and `SHA256SUMS` from the [releases page](https://github.com/issafalame-sudo/Tui-MC-luncher/releases), check the checksum, extract and run. The full instructions, including where files are kept and how to uninstall, are in [packaging/INSTALL.md](packaging/INSTALL.md).

```sh
sha256sum -c SHA256SUMS
tar -xzf tui-mc-launcher-<version>-x86_64-linux.tar.gz
cd tui-mc-launcher-<version>-x86_64-linux
./tui-mc --version
./tui-mc tui
```

No root access is needed, and there is no install script to pipe into a shell.

### Build from source

You need stable Rust 1.100 or newer.

```sh
cargo build --release --locked -p tui-mc-launcher
./target/release/tui-mc --help
```

## Quick start

Keep everything in a throwaway folder with `--root`:

```sh
tui-mc --root ~/tui-mc-test tui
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

**Security problems:** don't open a public issue. Follow [SECURITY.md](SECURITY.md) instead.

**Test plan:** [docs/TESTER-GUIDE.md](docs/TESTER-GUIDE.md).

## Privacy

The launcher sends no telemetry and uploads nothing on its own. It contacts only:
- Mojang's official metadata and download servers;
- Modrinth's API and CDN;
- the mod loaders' official metadata servers;
- Minecraft servers you ping.

## Documentation

- [packaging/INSTALL.md](packaging/INSTALL.md): install, file locations, uninstall
- [docs/TESTER-GUIDE.md](docs/TESTER-GUIDE.md): what to test and how to report it
- [KNOWN_ISSUES.md](KNOWN_ISSUES.md): limitations
- [FEATURES.md](FEATURES.md): the status of every planned feature
- [ROADMAP.md](ROADMAP.md), [CHANGELOG.md](CHANGELOG.md)
- [ARCHITECTURE.md](ARCHITECTURE.md), [CONTRIBUTING.md](CONTRIBUTING.md), [TESTING.md](TESTING.md), [SECURITY.md](SECURITY.md)
- [AUTH_SETUP.md](AUTH_SETUP.md): why login is unavailable

## License

[MIT](LICENSE). Copyright (c) 2026 Xyssaf.

Third-party crates keep their own licenses. Release archives include `THIRD-PARTY-NOTICES.txt` and a software bill of materials (`SBOM.cdx.json`).
