# Installing and removing TUI MC Launcher (Linux x86_64)

> **Experimental technical preview.** Minecraft authentication and gameplay are not available, and Minecraft's game files are not downloaded in this build. The launcher manages instances (metadata), Java runtimes, Modrinth content that needs no mod loader, worlds and servers, so testers can find bugs.

## Requirements

- Linux on x86_64 (64-bit Intel/AMD). Not supported: Windows, macOS, 32-bit or ARM systems.
- **glibc:** the minimum version is listed in RELEASE-NOTES.md. Archives built with the official Rust toolchain need glibc 2.34 or newer (for example Fedora 35+, Ubuntu 22.04+, Debian 12+, RHEL 9 and compatible, current Arch Linux), but only Fedora has actually been tested. If the program stops with "version `GLIBC_2.xx' not found", your system is too old for this archive.
- **A terminal:** any modern terminal for the text interface (`tui-mc tui`). 256 colours or true colour are recommended; ASCII-only mode is available.
- **Not needed in this pre-alpha:** `bwrap` (bubblewrap) and `prlimit`. They confine Forge and NeoForge installers, and mod loaders cannot be installed in this build: Minecraft's game files are not downloaded until sign-in and ownership verification exist (see docs/KNOWN_ISSUES.md).
- **No root access is needed.**
- **For a source build only:** Rust 1.100 or newer with Cargo, and a C compiler (gcc or clang).

## Install with `install.sh` (recommended)

`install.sh` and `uninstall.sh` are at the root of the [source repository](https://github.com/issafalame-sudo/Tui-MC-luncher):

```sh
git clone https://github.com/issafalame-sudo/Tui-MC-luncher.git
cd Tui-MC-luncher
bash install.sh            # or: bash install.sh --dry-run   to see what it would do
tui-mc
```

**Where the program comes from:**
- **By default:** the newest published GitHub Release with a Linux x86_64 binary, if your system can run it (x86_64, glibc 2.34 or newer).
  - **Verification first:** the archive is checked against `SHA256SUMS`, then its contents against an allow-list (no links, no unexpected files, no unsafe paths), before anything from it runs.
  - **Integrity, not origin:** releases are not signed, so the checksum proves integrity, not who published the file.
- **Otherwise:** it says why (no release published yet, or an unsupported system), then offers to build the checkout with `cargo build --release --locked`. In a terminal it asks first; from a script, pass `--from-source` or `--yes`.
- **No release has been published yet**, so today the installer builds from source.

**Options:**

| Option | Effect |
|---|---|
| `--pre-alpha` | Use the pre-alpha release (`v0.1.0-pre-alpha.1`) once it is published |
| `--release TAG` | Use a specific published release |
| `--archive FILE --checksums SHA256SUMS` | Verify and install a release archive you already downloaded |
| `--from-source` | Build this checkout (`cargo build --release --locked`) |
| `--prefix DIR` | Install to `DIR/bin/tui-mc` (default `~/.local/bin/tui-mc`) |
| `--dry-run` | Verify and report; change nothing (a source build is not run) |
| `--yes` | Accept the source-build fallback without asking |
| `--force` | Replace an existing `tui-mc` that this installer did not install |

**What it changes:**
- **Files:** only `PREFIX/bin/tui-mc` and a small installation record, `PREFIX/share/tui-mc-launcher-install/manifest`, used by `uninstall.sh`.
- **Existing program:** an existing `tui-mc` that it did not install is never replaced without `--force`.
- **Interruptions:** the new file is staged next to the old one and swapped in with an atomic rename. Ctrl-C at any moment leaves the previous installation working and removes the installer's temporary files.
- **Never:** it never uses `sudo`, never installs system packages, never runs a script it downloaded, and never edits your shell configuration.
- **PATH:** if the install directory is not in your `PATH`, it prints the line to add for bash, zsh or fish.

**Missing prerequisites for a source build:** it lists what is missing and the command for your distribution (for example `sudo dnf install gcc rust cargo` on Fedora, or `build-essential` plus rustup on Debian and Ubuntu, where the packaged Rust is usually too old). You run that command yourself.

**Exit codes:**

| Code | Meaning |
|---|---|
| 0 | Success |
| 2 | Usage error |
| 3 | No compatible release and no source build |
| 4 | Missing prerequisites |
| 5 | Verification failed (checksum or archive contents) |
| 6 | Destination problem (refused overwrite, not writable) |
| 7 | Unsupported platform |
| 130, 143 | Interrupted |

## Install a release archive by hand

### Verify the download

Next to the archive there is a `SHA256SUMS` file. In the folder that contains both:

```sh
sha256sum -c SHA256SUMS
```

`OK` means the archive is intact. The checksum proves integrity only: it does not prove who published the file, because releases are not signed. Download both files from the [official releases page](https://github.com/issafalame-sudo/Tui-MC-luncher/releases). If a release states that it was built by the project's release workflow, you can also check its build provenance with `gh attestation verify <archive> -R issafalame-sudo/Tui-MC-luncher`.

### Extract and run

```sh
tar -xzf tui-mc-launcher-<version>-x86_64-linux.tar.gz
cd tui-mc-launcher-<version>-x86_64-linux
./tui-mc --version
./tui-mc --help
./tui-mc            # in a terminal: the interactive interface (same as ./tui-mc tui)
```

The archive contains only:
- the `tui-mc` program;
- this guide;
- README, release notes, known issues and the security policy;
- third-party license notices;
- a software bill of materials (`SBOM.cdx.json`).

It contains no Minecraft files.

### Optional: install for your user

```sh
mkdir -p ~/.local/bin
install -m 0755 tui-mc ~/.local/bin/tui-mc
tui-mc --version
```

If `tui-mc` is not found afterwards, add `~/.local/bin` to your `PATH` (many distributions already do).

## Try it without touching your normal data

Every command accepts `--root DIR`, which keeps all launcher files under `DIR`:

```sh
./tui-mc --root ~/tui-mc-test tui
```

Use a fresh test root to try destructive actions (delete, rollback, cleanup) or to check whether a problem also happens on a clean setup.

## Where the launcher keeps files

Without `--root` the launcher follows the XDG directories:

| What | Default location |
|---|---|
| Configuration (`config.toml`, `tui.toml`, keybindings) | `~/.config/tui-mc-launcher/` (or `$XDG_CONFIG_HOME/tui-mc-launcher`) |
| Instances, worlds, Java runtimes, shared game files, task history | `~/.local/share/tui-mc-launcher/` (or `$XDG_DATA_HOME/tui-mc-launcher`) |
| Download cache (re-downloadable) | `~/.cache/tui-mc-launcher/` (or `$XDG_CACHE_HOME/tui-mc-launcher`) |
| Launcher state (logs) | `~/.local/state/tui-mc-launcher/` (or `$XDG_STATE_HOME/tui-mc-launcher`) |

**Data from development builds:** development builds made before the rename used `prism-cli` instead of `tui-mc-launcher` in these paths. While none of the new directories exists, the launcher keeps using the old ones, so nothing disappears, and `tui-mc doctor` says so. Nothing is moved automatically. To switch, close the launcher and rename each `prism-cli` directory to `tui-mc-launcher`.

`tui-mc doctor` checks the configuration, and `tui-mc system info` shows what the launcher detected. Settings › Storage in the TUI shows the actual paths and sizes.

## Troubleshooting

- **"version `GLIBC_2.xx' not found":** the system's C library is older than this build needs (see Requirements).
- **The TUI refuses to start:** it needs an interactive terminal (not a pipe), and `TERM=dumb` is not supported. Use the CLI commands instead.
- **Strange characters or broken borders:** try Settings › Appearance › Borders: ascii, or run with `TUI_MC_ASCII=1`.
- **Downloads fail:** check the network and free disk space; `tui-mc doctor` and the task history (TUI Tasks, `H`) explain failures.
- **Reporting a problem:** see "Reporting bugs" in README.md. `tui-mc doctor report --output report.txt` writes a privacy-sanitized diagnostic report you can review and attach.

## Uninstall

**Removing the program never deletes your instances or worlds.**

1. **Remove the program:**

   - **If you used `install.sh`:**

     ```sh
     bash uninstall.sh --dry-run    # shows what would be removed
     bash uninstall.sh              # add --prefix DIR if you installed with one
     ```

     It removes only the `tui-mc` file the installer recorded, and only if it is unchanged since installation, then the installation record. It lists your launcher data and leaves it in place.
   - **If you copied it by hand:** `rm ~/.local/bin/tui-mc`, or delete the extracted folder.

2. **Optional: free space by deleting the download cache**. It is only re-downloadable files:

   ```sh
   rm -r ~/.cache/tui-mc-launcher
   ```

3. **Optional and destructive: delete your launcher data.** Only do this after copying anything you want to keep. **This permanently deletes every instance, world, screenshot, mod, configuration and downloaded runtime managed by TUI MC Launcher.**

   ```sh
   # Look first:
   ls ~/.local/share/tui-mc-launcher ~/.config/tui-mc-launcher
   # Then, only if you are sure:
   # rm -r ~/.local/share/tui-mc-launcher ~/.config/tui-mc-launcher ~/.local/state/tui-mc-launcher
   ```

   No account credentials are stored, because login is not available in this preview. If a later version stores them, they will be in your system keyring, and removing them will be documented then.

There is no installer script and no root-owned file to remove.
