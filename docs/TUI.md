# TUI MC Launcher terminal UI (0.1.0-dev.11)

`tui-mc tui` opens an interactive, keyboard-first interface built on the same
core services as the CLI.
- Every operation calls `tui-mc-core` directly; the TUI never shells out to the
  CLI.
- Long work runs in the background: downloads, verification, installation,
  scans and searches.
- Nothing is launched: Minecraft login and gameplay stay disabled until
  Minecraft API approval.

## dev.12: launch settings, Java, storage, modpacks, organization

- **Launch settings:**
  - **Settings › Minecraft defaults:** the global launch settings.
  - **Instance settings (`,`):** the instance's overrides, its mod policy and world backups.
  - **Shared editor:** edits are staged and validated, then saved atomically; a value changed elsewhere is never overwritten.
- **Settings › Java:** default runtime, verification, official runtime install or repair.
- **Settings › Storage:** measured storage areas and a previewed, confirmed cleanup of the download cache (also `tui-mc cache`).
- **Overview:** `u` / `b` update or roll back a Modrinth modpack after a full preview.
- **Home:** sort, favorites, groups, icons and manual order.
- **Keys and details:** docs/TUI-NAVIGATION.md ("dev.12 keys").

## dev.11: Home, workspaces and the new navigation

`tui-mc tui` now opens on **Home**: a large title, your instances and **+ Create instance** last. Enter opens an instance's **workspace**; Escape returns Home.

The full navigation, keys, the Escape order, the creation screen, Settings and About are described in [TUI-NAVIGATION.md](TUI-NAVIGATION.md); the languages in [LOCALIZATION.md](LOCALIZATION.md). Real text captures: [TUI-CAPTURES-0.1.0-dev.11.md](TUI-CAPTURES-0.1.0-dev.11.md).

The screen sections below predate dev.11. Their keys still apply inside the workspace, with these differences:

| Before dev.11 | Now |
|---|---|
| 1 Instances | Home (list) and the workspace's 1 Overview (actions); `E` exports |
| 2 Mods & content | 2 Mods and 5 Resource packs (`t` still switches kind) |
| 5 Tasks | 9 Tasks (this instance; `a` shows every task); Home `t` shows every task |
| 6 Import Prism | creation screen › Import from Prism Launcher |
| 7 Accounts (F2) | Settings › Accounts |
| 8 Settings (F3) | global Settings (Home `s`, F3); instance options: `,` Instance settings |
| 9 Diagnostics (F4) | Settings › Advanced and diagnostics |
| Worlds & servers (`w`) | 6 Worlds and 7 Servers |
| 0 Selection | 0 Selection |
| Console (`l`) | 8 Console (and `l` on the Overview) |

## Building

| Build | Command | Contains |
|---|---|---|
| Default (CLI + TUI) | `cargo build --release` | `tui-mc tui` plus every CLI command |
| CLI only | `cargo build --release --no-default-features` | no Ratatui/Crossterm dependency; `tui-mc tui` does not exist |

The TUI is the Cargo feature `tui` of the `TUI MC Launcher` crate (on by default).
It enables `ratatui` 0.30.2 (MIT; crossterm 0.29 backend) and Tokio's
multi-thread runtime.

## Starting and leaving

```sh
tui-mc tui                     # uses the normal data directories
tui-mc --root /tmp/isolated tui # portable/test root
```

- **Refused** when stdin or stdout is not a terminal, or when `TERM=dumb`.
  It never starts by itself; scripts keep using the CLI and its JSON output.
- **Leaving:** `q` quits, and so does Ctrl-C. If tasks are running or shader
  edits are unsaved, it asks first; running tasks are cancelled.
- **Terminal restoration:** raw mode, the alternate screen, mouse capture and
  the cursor are restored on normal exit, errors, panics, Ctrl-C, SIGTERM and
  SIGHUP.
- **Minimum size:** 40×10. Below that, a "too small" message is shown.
  - The sidebar collapses below 80 columns.
  - The detail panel stacks underneath below 100 columns, and disappears when
    the terminal is short.

## Appearance and accessibility

- **Themes:** `dark` (default), `light`, `high-contrast` and `mono`.
  - Change the theme on the Settings screen (`t`); it is saved in
    `<config>/tui.toml`.
  - `NO_COLOR` forces `mono` (bold, reverse and underline only) for that
    session only; the saved theme is unchanged.
  - Only the 16 ANSI colors are used, and the terminal's own background is
    kept.
- **No special fonts:** no Nerd Fonts or icons are needed.
  - `a` on Settings switches between Unicode and ASCII borders and markers.
    The choice is saved.
  - `TUI_MC_ASCII=1` (or `TERM=linux`/`vt100`) forces ASCII for that
    session without changing the saved choice.
- **Saved preferences (`<config>/tui.toml`):**
  ```toml
  theme = "dark"          # dark | light | high-contrast | mono
  borders = "unicode"     # unicode | ascii
  density = "comfortable" # compact | comfortable | spacious
  ```
  - **Saving:** all three are saved together, atomically, on every change in
    Settings. Keys this version doesn't know are kept. A failed save is
    reported, and the change then lasts only for that session.
  - **A missing `borders` key** (files written by earlier dev.9 builds) means
    `unicode`.
  - **An invalid file** gives the defaults and a warning at startup. The next
    change keeps the old file as `tui.toml.invalid-backup`.
  - **Keybindings** are separate (`tui-keys.toml`).
  - **Not saved:** everything else in the TUI is session state, such as the
    screen, focus, selections, filters, search queries, task list, console
    position and staged shader edits. Selections are lost when the TUI
    closes, and staged shader edits must be applied to be kept.
- **Status is always written as text**, never conveyed by color alone:
  `[ready]`, `[not prepared]`, `[damaged]`, `[running]`, `[unmanaged]`,
  `[pinned]`, `* staged`, `(read-only)`, `[warning]`, `[error]`.
- **Unicode:** text and input are display-width aware (CJK characters count as
  two cells). Pasted text is accepted (bracketed paste). Control characters
  are never inserted.
- **Safe display:** pack-provided text (shader names, translations,
  descriptions) has Minecraft `§` formatting codes and control characters
  removed, so no terminal escape sequence from a pack reaches the screen.
- **No idle CPU:** the interface redraws only after input, a task result, or
  progress (at most every 100 ms while a task runs). There are no animations.

## Global keys

| Key | Action |
|---|---|
| `1`–`9` | Screens: Instances, Mods & content, Browse Modrinth, Shaders, Tasks, Import Prism, Accounts, Settings, Diagnostics |
| `Tab` / `Shift-Tab` | Move focus: menu → list → details |
| `↑ ↓` or `j k` | Move |
| `PgUp PgDn`, `Home End` (`g G`) | Page and jump |
| `Enter` | Open / select |
| `Esc` | Close a dialog, stop typing, go back |
| `?` or `F1` | Shortcut help |
| `F5` or `Ctrl-R` | Refresh the current screen |
| `q`, `Ctrl-C` | Quit (asks first if work would be lost) |
| Mouse | Click menu entries and rows; the wheel scrolls |

While a text field is active (search, dialogs), every printable key is typed
into it, so `q`, `?` and the digits never trigger shortcuts.

## Screens and workflows

### 1 Instances

The list shows name, Minecraft version, loader and status. The details panel
shows:
- loader version and installation state;
- last verification (with damaged count) and playtime / launch count;
- running state and account status;
- warnings (unreadable records set aside, incomplete imports).

| Key | Action |
|---|---|
| `n` | New instance: identifier, Minecraft version, loader (Vanilla, Fabric, Quilt, Forge, NeoForge), optional loader version. The version is checked against the official index; the instance is created and prepared in the background. |
| `p` / `r` | Prepare / repair. This re-verifies every file and restores missing or damaged ones; the loader is kept. |
| `v` | Verify (read-only integrity check) |
| `R` | Rename the display name |
| `D` | Duplicate (game directory and settings; launcher state is not copied, so prepare the copy) |
| `x` / `Del` | Delete permanently. You must type the identifier to confirm. Refused while the game or another operation uses the instance. |
| `o` | Open the game folder (`xdg-open` with the path as a single argument; no shell) |
| `l` / `Enter` | Launch history and the tail of the last log |
| `L` | Launch: shows why it is disabled (approval pending; no offline mode) |
| `s` | Stop a running supervised game (with confirmation) |
| `m` | Go to the instance's mods |

### 2 Mods & content

Covers mods, shader-pack files and resource-pack files of the selected
instance (`t` switches between them).
- **Each row shows:** name, version, enabled state, managed or manually
  installed, pinned, dependency, `[missing]`/`[modified]`, and an available
  update.
- **Details panel:** required dependencies, reverse dependencies, duplicates,
  and why updates are held (for example "Sodium is held at
  0.5.12-beta.2: Iris 1.7.6 requires that exact version").

| Key | Action |
|---|---|
| `e` / `Space` | Enable or disable a managed mod |
| `u` | Plan an update of the selected entry. A preview is shown first. |
| `U` | Plan updates for everything not pinned. The preview lists pins, held entries and notes. |
| `C` | Check for updates (annotates the list without applying) |
| `b` | Roll back to the previously installed version (pinned afterwards) |
| `P` | Pin / unpin |
| `x` / `X` | Remove; `X` also removes automatically installed dependencies nothing else needs. Removal of a required dependency is refused here (the CLI's `--force` is not offered). |
| `i` | Import a local file (validated for its kind) |
| `I` | Identify unmanaged files: sends SHA-1 hashes only, after a confirmation, and adopts matches after a local SHA-512 check |
| `c` | Cycle this instance's release channel (release → beta → alpha) |

Manually installed files are never changed.

### 3 Browse Modrinth

- **Searching:** `/` and type. The search is sent 350 ms after the last key.
  A newer search cancels the older one, and only the newest result is shown.
- **Filters:** `t` cycles mods / modpacks / shaders / resource packs. `f`
  filters by the selected instance (its Minecraft version and loaders). `c`
  sets the release channel, `s` the sort order, and `n`/`p` change page
  (25 results).
- **Details:** `Enter` shows project information and up to 50 compatible
  versions; `Tab` focuses the version list.
- **Installing (`i`):** plans the install of the selected version (or the
  newest one in the channel) and shows the dependency plan, including exact
  pins and optional dependencies. Nothing happens until you confirm. Modpacks
  ask for a new instance identifier and use the transactional modpack
  pipeline.
- **Errors:** API errors, including rate limits, appear in the results panel.
  Change the query or page to retry.

### 4 Shaders

The pack list shows the active pack, which packs have custom settings, and
the detected shader loader with any confirmed problems (missing Iris or
Sodium, wrong platform).

| Key | Action |
|---|---|
| `Enter` | Open the settings editor |
| `a` | Activate the pack (Iris) |
| `e` / `d` | Turn shaders on / off (Iris) |

**Settings editor.** Settings are discovered from the pack itself by the core
engine; nothing is hard-coded for particular packs.
- **Layout:** the pack's own screens and sub-screens appear in its order, with
  breadcrumbs. Three virtual groups follow at the end of the main screen:
  hidden options (editable), informational entries (read-only) and internal
  macros (read-only).
- **Rows:** toggles show `[x] on` / `[ ] off`. Value options show the pack's
  value label, prefix and suffix.
- **Details panel:**
  - identifier, kind and class;
  - current, default and staged values;
  - the allowed values, with a slider position for numeric options;
  - the translated description, profile memberships and source location.

| Key | Action |
|---|---|
| `Enter` / `Space` | Open a sub-screen, or toggle a boolean |
| `→ ←` / `l h` / `+ -` | Step through the declared allowed values (wrapping). This discrete slider never leaves the pack's list. |
| `r` | Reset the selected setting |
| `R` | Stage defaults for every editable setting |
| `p` | Apply one of the pack's profiles (staged) |
| `/` | Search by display name or identifier. `Enter` jumps to the setting's screen. |
| `a` | Preview the validated change list and apply it |
| `d` | Discard staged changes |
| `E` / `I` | Export / import Iris-format option files. Imports are staged; unknown keys and invalid values are reported. |
| `Esc` | Back. Leaving the editor with unsaved changes asks first. |

How editing works:
- **Staging:** moving, previewing and stepping values never write files.
- **Applying** writes `shaderpacks/<pack>.txt` atomically through the core
  writer, under the instance lock. Only non-default values are written, and
  unknown entries are preserved.
- **External changes:** if the file changed outside TUI MC Launcher since the editor
  opened it, applying is refused; reload with `Ctrl-R`.
- **Read-only entries:** internal macros (for example Complementary's
  `FRAGMENT_SHADER`, include guards such as `INCLUDE_SKY`, capability defines
  such as Photon's `HAS_F16`) and single-value informational entries (for
  example `info0`) cannot be edited.

The editor does not validate in-game appearance.

### 5 Tasks

- **Background operations** run here: preparing, verifying, installing,
  updating, importing, scanning and searching.
- **List:** each task shows its state (`running`, `done`, `failed`,
  `cancelled`) and its percentage.
- **Enter:** full details of the selected task: the complete error, and for
  content tasks the problem category and what to do. This is the error
  history for the session (the last 40 tasks).
- **Details panel:**
  - phase, files done/total, verified bytes/total;
  - downloaded bytes and current speed, cache hits;
  - estimated remaining time and elapsed time;
  - the result message, with a progress gauge where byte progress exists.
- **Keys:** `c` cancels the selected running task, through the core
  cancellation token, so transactions roll back. `C` clears finished tasks.
  There is no pause/resume. At most 40 tasks are kept.
- **Conflicts:** operations on the same instance are serialized by the core
  instance lock; a conflicting operation reports "busy".

### 6 Import Prism

Lists Prism Launcher instances from the native and Flatpak locations.
- **`Enter`:** read-only preview of files, bytes, mods (and how many are
  Prism-managed), worlds, exclusions, skipped links, unsupported components
  and notes.
- **`i` / `S`:** import (`S` leaves out saves) into a new isolated instance.
  The loader is installed afterwards. Failures remove the new instance.
- **Never touched:** the original instance is never modified, and accounts,
  commands and Java paths are not imported.

### 7 Accounts

Shows stored account metadata (name, UUID, selected), never tokens. Login
stays disabled pending Minecraft API approval, and the screen explains this.

### 8 Settings

- **Theme and borders:** `t` changes the theme (saved); `a` toggles ASCII
  borders.
- **Launch settings:** the effective global and per-instance memory, JVM
  arguments and Java selection are shown. `m` sets the selected instance's
  maximum memory; it is validated by the launch-settings parser and written
  to `launch.toml`.
- **Installation policy:** `i` cycles the launcher-wide default
  (`content-policy.toml`). Instances can set their own with `c` on the Mods
  screen; a batch review can change it for that batch only (`p`).
- **Selections:** `s` keeps selection queues across restarts (on by
  default); `X` clears every queue after confirmation.
- **Task history:** `h` cycles retention (200 / 1000 / 50 / off).
- **Download concurrency** is fixed at 4 in this version.

### 9 Diagnostics

- **Shown:** OS, kernel, CPU model and counts, memory, session and desktop.
- **GPU:** vendor and model names come from the local PCI ID database
  (`/usr/share/hwdata/pci.ids`), with the driver and its version.
- **Also shown:** disks, sandbox support and zlib-ng status.
- **`p`:** runs a real bubblewrap probe and Java discovery. These start short
  processes, so they never run at startup.

## dev.8: batch selection, console, worlds and servers, keybindings

### Selecting and installing several projects (Browse Modrinth, then `0` Selection)
- **Space:** select or deselect the highlighted result (✓, `[x]` in ASCII). Nothing is downloaded.
- **`a`:** select every visible result that is compatible with the instance. It requires the instance filter (`f`) and skips installed projects.
- **Enter:** open details. In the details panel, Space selects the highlighted exact version.
- **Persistence:** selections belong to the selected instance and survive new searches, pages, filters, details and other screens. The menu shows the count, e.g. `Selection (3)`.
- **Selection screen (`0`):**
  - ↑↓ to move;
  - Enter to choose an exact version, or "newest in the channel";
  - `x` to remove an entry;
  - `C` to clear all, after confirmation.
- **Install selected:** Ctrl-Enter, or `i` (also on Browse). One plan covers the whole selection:
  - required dependencies resolved once;
  - exact pins and conflicts checked together;
  - installed projects skipped;
  - size and file count shown.
  It asks one confirmation, then runs one verified transaction per content kind. Unresolvable conflicts are explained and nothing changes. A failure keeps the selection; installed entries leave it after success. Browsing continues meanwhile.
- **When a batch fails**, a dialog shows:
  - the problem: release channel, Minecraft/loader incompatibility, dependency conflict, not found, timeout, connection failure, rate limit, unavailable version, provider error or invalid response;
  - the full error, naming the project and the selected project that requires it;
  - the instance's Minecraft version, loader and channel;
  - every selected project and version;
  - what to do, with the keys for it (`c` on Browse changes the channel, Enter then Space on a version picks an exact one, `x` on the Selection screen removes one).

  Nothing is bypassed: the same dependency checks run on the next attempt. The report stays in Tasks (Enter).
- **Ctrl-Enter needs the keyboard disambiguation protocol.** It is enabled automatically on kitty, WezTerm, foot and Ghostty; `TUI_MC_KEYBOARD=enhanced|legacy` overrides. Elsewhere use `i`.

### Console (Instances `l`)
- **Source:** the latest launch log. It is labelled **LIVE** only when the launcher's process record says the game runs; otherwise *Historical*. A `minecraft/logs/latest.log` not launched by TUI MC Launcher is always historical.
- **`f`:** follow or pause (4 Hz polling only while following). End resumes; ↑↓ and PgUp/PgDn scroll.
- **`/` and `l`:** search, and cycle the minimum level.
- **`e`:** export the filtered, redacted lines to `<instance>/log-exports/`.
- **`o`, `a`, `s`:** open the file, crash analysis (read-only, with certainty and line evidence), and stop (live only, confirmed).
- **Bounds:** 20,000 lines in memory; large files are opened from their last 4 MiB.

### Worlds & servers (Instances `w`)
- **Worlds:**
  - name, mode, version, last played (UTC) and size;
  - `b` back up, `r` restore the newest backup as a *new* world;
  - `D` duplicate, `R` rename the folder, `e` export a ZIP, `i` import a folder or ZIP, `o` open;
  - `x` delete: it backs up first and asks you to type the name.
  Everything is refused while the game runs, and nothing is overwritten.
- **Servers (`v` toggles):**
  - `n` add (`Name @ address`), `x` remove, `K`/`J` move;
  - `p` status: contacts only that server and reports its status reply, not whether you can join.

### Keybindings
- **File:** `<config>/tui-keys.toml`, with a `[keys]` table mapping an action id to one key or a list of keys:
  ```toml
  [keys]
  "browse.toggle" = "x"
  "browse.install_selected" = ["ctrl+enter", "f9"]
  ```
- **Help:** `?` lists every action with its effective keys; `/` searches by action, key, context or description.
- **Settings:** `w` writes a commented template (never replacing a file); `K` resets, keeping your file as `tui-keys.toml.reset-backup`.
- **Validation:** unknown actions, unparsable or reserved keys, and conflicts (same context, or shadowing a global key) make the whole file ignored, with a warning. The defaults then stay active.
- **Always active:** Esc, Ctrl-C, `?` and F1 can't be rebound. Text fields capture every key.

## dev.9: direct joining, density, pause/resume, pack order

### Direct joining (Instances `w` → Worlds & servers)
- **`j` on a world:** launches straight into it with Quick Play (`--quickPlaySingleplayer <folder>`), available from Minecraft 1.20 (23w14a) on, as declared by the version's own metadata.
- **`j` on a server:** joins it with Quick Play multiplayer, or with `--server/--port` on older clients that support those options.
- **Checks first:**
  - the instance is prepared and not running;
  - the world exists and is not open in Minecraft (`session.lock`);
  - the version supports the join.
  Then the real authentication check runs. While Minecraft API approval is pending it stops there and says so; nothing is launched and nothing is faked.
- **Keys:** `j` means Join on these two screens only (↓ still moves). Rebind it with `"worlds.join"` / `"servers.join"`.

### Display density (Settings `d`)
- **Densities:** Compact (1 row per item), Comfortable (2 rows: primary line and details; the default) and Spacious (3 rows, with a blank separator).
- **Behaviour:** the change is immediate and saved to `tui.toml` (`density = "comfortable"`), together with the theme and borders.
- **Short lists:** when fewer than three items (or all of a shorter list) fit, rows step down one at a time (3 → 2 → 1) only as far as needed. The saved density is unchanged and returns when the terminal is taller.
- **Navigation:** selections are kept; mouse clicks, the wheel, PageUp/PageDown and Home/End follow the row height; a "first–last of total" indicator appears when a list overflows.
- **Font:** the terminal font is never changed; rows are terminal rows.

### Tasks: pause and resume
- **Keys:** `p` pauses, `r` resumes, `c` cancels (also while paused).
- **States:** queued, downloading, verifying, pausing, paused, resuming, done, failed, cancelled.
- **Pausable work:** instance prepare/repair, applying content plans and batch installs. Other tasks say they cannot be paused.
- **Pausing:** stops at a safe point. Transactions roll back, verified partial downloads stay in the cache, nothing is published, and no lock or worker is held.
- **Resuming:** re-runs the same verified operation, continuing downloads with HTTP Range and If-Range, so a remote file that changed is downloaded again from the start.

### Resource-pack order (Mods & content → resource packs → `o`)
- **Layout:** the left list holds enabled packs, highest priority first (a pack overrides those below it), and the right list holds available ones.
- **Keys:**
  - `K`/`J` move a pack up or down, `T`/`B` move it to the top or bottom;
  - Space or `e` enables or disables it, `←→`/Tab switch lists;
  - `a` shows the new order with compatibility warnings and applies it after one confirmation;
  - `d` discards, Esc closes.
- **Writing:** a single atomic `options.txt` edit that keeps every other option, refused if the file changed meanwhile.

### Worlds: more keys
- `t`: copy to another instance (type `dest`, `dest as Name`, or `move dest`). A preview of warnings comes first, then one confirmation.
- `P`: list the world's datapacks (manage them with `tui-mc datapack …`).

## dev.10: installation policies, review, persistent state, datapacks

### Installation policies
- **Strict Release:** releases only. A project with only pre-releases is a
  blocking problem (unless you allow it once).
- **Prefer Release (default):** releases first; if a project has none, the
  least experimental compatible build (beta, then alpha) is proposed and
  needs your approval.
- **Beta / Allow All:** the newest build up to that channel.
- **Where it comes from:** this batch's choice (`p` in the review), else the
  instance's (`c` on Mods & content), else the launcher default (Settings
  `i`), else Prefer Release.
- **Browse `c`** only changes which versions are highlighted in project
  details; it never changes the installation policy.

### The installation review (`i` on Browse or Selection)
- **One dialog per selection:** a summary, every blocking problem, then each
  content kind's plan (versions, channels, dependencies with who needs them,
  optional and already installed content, notes, size).
- **Keys:**
  - `y` / Enter installs when nothing blocks and every pre-release is
    approved;
  - Space approves the highlighted pre-release; `A` approves all shown and
    installs (one explicit action);
  - `e` on a release-channel restriction allows that project once (not
    remembered) and plans again;
  - `p` changes the policy for this batch and plans again;
  - `x` removes the highlighted selected project; `v` opens its versions;
  - `/` filters rows; Esc cancels (the selection is kept).
- **Approval is bound to the exact plan** (fingerprint). Anything that
  changes the plan needs a new approval.
- **Mouse:** a click highlights an entry, the wheel scrolls. Rows are two
  lines (entry and details) except in Compact density.

### Persistent selections
- **Saved in** `<data>/tui/selections.json` after every change (atomic,
  locked; another launcher's edits to other instances are merged).
- **On restart:** queues come back with their exact versions. Deleted
  instances' queues are dropped with a note. A background check marks
  entries that are no longer published, whose chosen version is unavailable
  or incompatible, or that were installed meanwhile (Selection screen: "!
  needs attention"). Nothing installs until you press `i`.
- **Off** (Settings `s`): selections last for the session only; the saved
  file is left untouched.

### Task history (Tasks `H`)
- **Records** each non-background task when it starts and ends: operation,
  instance, times, status, file and byte totals, and the sanitized error
  with its explanation.
- **Interrupted:** a task left running by a launcher that stopped is shown
  as interrupted, never as successful; nothing restarts by itself.
- **Keys:** `f` status filter, `i` this instance only, `/` search, Enter
  details, `E` export a sanitized report to `<data>/tui/`, `X` clear, `H`
  back.

### Datapacks (Worlds & servers → `P` on a world)
- **Lists** the world's packs (file or folder, description, format
  compatibility, state from `level.dat`: enabled, disabled, new, or no
  record yet) next to the world's name, version, mode and size.
- **Keys:** Space/`e` enable or disable · `x` remove (kept under
  `world-backups/datapacks-removed/`) · `i` import a ZIP or folder · `o`
  open the folder · `/` search Modrinth datapacks, Enter installs (verified)
  · `r` refresh · Esc close.
- **Safety:** `level.dat` is backed up before an edit, unknown NBT is kept,
  and nothing changes while the world is open in Minecraft (any launcher).
  "Enabled" means listed in `level.dat`, not validated in game.

## Architecture (for contributors)

- **Files:**
  - `crates/cli/src/tui/mod.rs`: app state, focus, dialogs, task registry,
    input handling, terminal lifecycle;
  - `draw.rs` and `draw/*.rs`: rendering only (shared layout and the list
    renderer in `draw.rs`; one file per screen group);
  - `review.rs`: the installation review (state, keys, rendering);
  - `datapacks_ui.rs`: the datapack screen;
  - `selection.rs`, `history.rs`, `persist.rs`: persistent selections and
    task history (atomic, locked, corrupt files kept aside);
  - `work.rs`: background operations that call core services;
  - `shader_editor.rs`: staged editor model;
  - `widgets.rs`: text input and list cursor;
  - `theme.rs`: themes.
- **Threads:**
  - The render thread owns the state and blocks on a bounded channel (256
    messages); there is no polling.
  - An input thread forwards Crossterm events.
  - A two-thread Tokio runtime runs the work and posts typed results.
- **State separation:** UI state, such as the staged shader edits, never
  becomes persistent data until an operation is confirmed. Selections and
  task history are persisted as UI state only (no credentials, no secrets).
- **Testing:**
  - Rendering and interaction tests use Ratatui's `TestBackend`
    (`crates/cli/src/tui/tests.rs`).
  - `scripts/tui_pty.py` drives the release binary in a real PTY: startup,
    latency, idle CPU and RSS, resizing, quit paths, terminal restoration
    after panics, and non-interactive refusal.
