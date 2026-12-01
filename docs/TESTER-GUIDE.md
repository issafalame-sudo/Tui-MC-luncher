# Tester guide

> **This is an experimental technical Pre-Alpha. Minecraft authentication and gameplay are not available in this release.**

Thank you for testing. This guide explains what to try and how to report what you find. Testing takes 15 minutes to an hour, depending on how much you try.

## Before you start

1. **Install:** clone the repository and run `bash install.sh` (details and the archive method in [INSTALL.md](INSTALL.md)). The installer is worth testing too: try `--dry-run`, a custom `--prefix`, reinstalling, and `bash uninstall.sh`.
2. **Use a test root.** Everything then stays in one folder you can delete afterwards:
   ```sh
   tui-mc --root ~/tui-mc-test tui
   ```
3. **Know the temporary restriction.** This pre-alpha does **not** download Minecraft's game files (client, libraries, assets) until sign-in and ownership verification exist.
   - **Refused:** preparing, repairing, installing a mod loader, and creating loader modpacks. Each refusal explains why. **Please do not report these refusals as bugs**, but do report any that are unclear, or any path that still downloads game files.
   - **Still downloaded:** Java runtimes (around 100 MB) and Modrinth content.
4. **Known limits:** you cannot log in or play, CurseForge is unavailable, and only Linux x86_64 is supported. Please do not report these. The full list is in [KNOWN_ISSUES.md](KNOWN_ISSUES.md).

## What to test

Try whatever you would do with a launcher. These areas need testers most:

### 1. First run and navigation
- Start `tui-mc tui`. Is it clear what to do?
- Move around with the arrow keys, Enter, Escape and Tab. Press `?` on any screen for its keys.
- Resize the terminal, make it very small, and try another terminal emulator. Check that the interface redraws correctly.
- Switch the language (Settings › Language) and the border style (Settings › Appearance).

### 2. Instances
- **Create an instance** (`n` on Home): Vanilla, with "Prepare now" off; this is metadata only.
- **Check the restriction:** try choosing a loader, or turning "Prepare now" on. Creation must be refused with an explanation and must create nothing. In the instance's Overview, `p` (prepare) and `r` (repair) must be refused too.
- Rename, duplicate and delete one. Try group (`m`), favorite (`f`), sort (`o`) and icon (`i`).
- **Prism Launcher import** (Create › Prism Launcher import): if you use Prism Launcher, import an instance that uses no mod loader. Instances with a loader are refused in this pre-alpha. Your Prism instance is only read, never changed. **Make a backup anyway.**

### 3. Content
- **Browse Modrinth** (`3` in an instance): search mods, shader packs, resource packs and modpacks, and read their details.
- **Resource packs:** install one into your metadata-only instance; read the review screen first. Change the order, then remove it.
- **Mods, shader packs and modpacks:** these need a mod loader, so new instances can't get them in this pre-alpha. If you still have an instance prepared by an earlier development build, mod updates, removal and rollback, the shader settings editor and modpack update and rollback all still work there.

### 4. Worlds and servers
- **Worlds:** the game cannot run, so copy one in from another launcher to test listing, backup, restore and export, and datapacks.
- **Servers:** add, edit and ping a server.

### 5. Settings and storage
- Change memory, Java arguments or window size, both globally and for one instance.
- Settings › Java: detect your runtimes, or install an official one.
- Settings › Storage: measure, then preview a cache cleanup.

### 6. The command line
- Try the commands in `tui-mc --help`, with `--json`, `--dry-run` and wrong arguments.
- **Error messages:** are they understandable?
- **Exit codes:** `echo $?` should be 0 for success and non-zero for failure.

### 7. Interruptions
- Press Ctrl+C or close the terminal during a download (a Java runtime installation or a resource pack), then start again.
- **Resuming:** does the launcher recover cleanly? (Tasks, `t` on Home, shows interrupted work.)
- **Disconnects:** disconnect the network in the middle of an installation.

## What makes a good report

**The essentials:**
- **Steps:** the exact steps, starting from a fresh `--root` folder if you can.
- **What happened:** what you expected, and what happened instead. A screenshot of the terminal helps for display problems.
- **Your terminal:** its name and size, and your distribution.
- **The diagnostic report:** press `b` on Home, or run:
  ```sh
  tui-mc doctor report --output ~/tui-mc-report.txt
  ```

**Read the report before you share it.** It removes:
- home paths, user and host names;
- e-mail and IP addresses;
- tokens and URL credentials;
- instance names (add them with `n` in the TUI or `--instance-names` if they matter).

It cannot recognize every personal string. It only covers the launcher: Java runtimes are added only if you ask (`p` in the TUI, `--java`).

Open the issue with the **Bug report** template on the project's issue tracker and attach the report. **For security problems, follow [SECURITY.md](SECURITY.md) instead.**

## Cleaning up

Delete your test root (`rm -r ~/tui-mc-test`) and the program. If you used the launcher without `--root`, follow the uninstall steps in [docs/INSTALL.md](INSTALL.md).
