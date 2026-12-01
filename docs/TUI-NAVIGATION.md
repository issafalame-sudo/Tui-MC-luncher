# TUI navigation (0.1.0-dev.11)

`tui-mc tui` opens on **Home**. From there you can:
- open an instance's **workspace**;
- create an instance;
- open the global **Settings** or **About**;
- view every task.

The model is an explicit route (`tui/nav.rs`: `Route::{Home, Workspace, Create, Settings, About, Tasks}`) rather than scattered flags.

```
                 ┌──────────── s ───────────┐
                 │                          ▼
  Create ◀─ n / Enter on "+ Create" ─ HOME ─ a ─▶ About ─ Esc ─▶ (back)
     │ Esc ─────────▶ HOME ◀── Esc ─── Settings
     │ success                 │ Enter on an instance       ▲ F2/F3/F4
     ▼                         ▼                            │
  WORKSPACE ◀────────────── WORKSPACE (one instance) ───────┘
                               │ Esc (no dialog, field or nested view) → HOME
  HOME ─ t ─▶ Tasks (every instance) ─ Esc ─▶ HOME
```

## Home

Layout:
- the `TUI LAUNCHER` title, always on one horizontal line. Its style depends on the terminal:

  | Terminal | Title |
  |---|---|
  | ≥ 92 columns and ≥ 24 rows, Unicode | outlined block face, 6 rows (accent strokes, dim outline) |
  | ≥ 66 columns and ≥ 24 rows, or ASCII borders | plain block face, 5 rows (`#` in ASCII) |
  | otherwise | one line, `T U I   L A U N C H E R` (or `TUI LAUNCHER` below 25 columns) |

- the subtitle, letter-spaced and bold when it fits, plain otherwise;
- the **Your instances** card: a rounded panel (`+-|` with ASCII borders) with your real instances, read cheaply from local files (instance records, installation and verification records, launch history):
  - the filter replaces the card's title while it is used;
  - the card fits its entries and gets inner padding when space allows;
  - when everything fits, **+ Create instance** sits below a divider; otherwise the page position is shown in the lower border;
- the final entry, **+ Create instance**, which is always present, even with no instances.

On very short terminals the gaps, then the subtitle, give way so the card keeps at least three entry rows.

Each row shows:
- the name and status (`ready`, `not prepared`, `damaged`, `running`) with `[!]` for warnings;
- in Comfortable and Spacious densities, a second line with the Minecraft version, the loader and its version, and the first warning or the modpack.

| Key | Action |
|---|---|
| ↑↓ / PgUp PgDn / Home End | select |
| Enter | open the instance's workspace (never launches) or the creation screen |
| `n` | create an instance |
| `s` | global settings |
| `a` | About |
| `t` | every instance's tasks (also shown when tasks run: "● N tasks running [T] view") |
| `/` | filter by name, id, version or loader (typed keys are never shortcuts; Esc clears) |
| `b` | Report a bug: a privacy-sanitized diagnostic report to preview and export (`e` export to a new file · `p` add or remove Java runtimes · `n` add instance names after a confirmation · `o` open the issue tracker, only when the build configured a repository URL). Also in Settings › Advanced and diagnostics, and `r` on About. Nothing is sent |
| `?` / F1 | help |
| `q` | quit (asks first if work would be lost) |
| mouse | click selects; click on the selected row opens it; wheel scrolls |

## Workspace

The workspace belongs to one instance, fixed when it is entered (`App::current`). Its header shows:
- name, version, loader and status;
- tasks running here and elsewhere;
- that login is disabled.

| Key | Screen |
|---|---|
| `1` | Overview: details, content counts, memory, Java, verification, playtime, recent launches and this instance's tasks; actions `p v r R D E o x l L s` |
| `2` | Mods (content screen, mods) |
| `3` | Browse Modrinth |
| `4` | Shaders (packs, activation, settings editor) |
| `5` | Resource packs (content screen, resource packs; `o` pack order) |
| `6` | Worlds (backups, transfer, datapacks with `P`) |
| `7` | Servers |
| `8` | Console (latest or live log) |
| `9` | Tasks: this instance's (and instance-less) tasks; `a` toggles every task |
| `0` | Selection |
| `,` | Instance settings: memory `m`, mod policy `p` (inherit / own), restore inherited launch settings `R`, `o` folder |

What moved out of the workspace:
- **Instances list:** replaced by Home.
- **Accounts:** now Settings › Accounts (F2).
- **Settings:** now global Settings (F3); instance options are under `,`.
- **Diagnostics:** now Settings › Advanced (F4).
- **Import Prism:** now the creation screen's "Import from Prism Launcher".

The CLI import and the `tui-mc system info` / `doctor` commands are unchanged.

**Migration of custom keys:**
- Action ids are unchanged: Overview keeps `instances.*`.
- `settings.memory` is aliased to the new `instance.memory`, so an older `tui-keys.toml` keeps working.
- The new contexts are `home`, `instance`, `create`, `settings` and `about`.

## Content refresh

Views always show the instance's records, re-read from disk:
- **After a change made in the TUI:** when a task that changes content ends, the affected instance's views are invalidated. This covers installs, batches, updates, rollback, removal, enable/disable, pinning, local imports and resource-pack order, and applies also when the task fails, is cancelled, or is paused after a committed part.
  - **Visible views** are re-read immediately: Mods/Resource packs, Shaders, Browse's Installed marks, Overview counters.
  - **Hidden views** are re-read when their screen opens.
  - **Other instances:** their views are rebuilt when their workspace opens.
  - **Selection screen:** a batch's committed projects leave it, including after a partial success.
- **F5** re-reads the current screen manually: for changes made outside the launcher, which are not watched (no polling).

## dev.12 keys

| Where | Keys |
|---|---|
| Home | `o` order (name, manual, version, loader, last played, play time, created) · `f` favorite · `m` group · `i` icon · `K`/`J` move (manual order) |
| Overview (modpack instances) | `u` modpack versions → preview → `y` applies · `b` rollback preview → `y` |
| Instance settings (`,`) and Settings › Minecraft defaults | ↑↓ row · Enter edit · Space toggle · `r` default / inherit · `a` apply · `d` discard · `R` restore every inherited value (instance) · `p` mod policy (instance) |
| Settings › Java | Enter on a runtime: use it as the default · automatic selection · verify · install or repair a runtime |
| Settings › Storage | measure and preview · Space selects categories · clean (asks first; refused while tasks run) |

Leaving Instance settings, Settings › Minecraft defaults or Settings with staged launch edits asks: `a` apply · `d` discard · Esc stay.

## Escape

Escape is handled in this order:
1. A dialog or the help overlay closes.
2. A text field stops capturing (Browse search, Home filter, editor search, history search).
3. A nested view returns to its parent:
   - shader editor sub-menus and the editor itself;
   - project details in Browse;
   - the task history back to Tasks;
   - overlays (console, datapacks, pack order, text views);
   - detail focus back to the list.
4. Unsaved staged changes (shader settings) ask **a apply / d discard / Esc stay**, and staying keeps them. A staged resource-pack order asks before it is discarded.
5. Otherwise the workspace returns to **Home**, with that instance highlighted.

Effects of leaving:
- Returning Home or switching instances never cancels or redirects tasks.
- Every task keeps its instance id. Results for an instance that is no longer shown are dropped from the views, and they reach the history and notes.
- Opening another instance drops the previous instance's views (they are re-read).
- Quitting keeps the existing safe shutdown: it asks first if work would be lost, cancels running work, and transactions roll back.

## Creation screen

Methods on the left, the form on the right:

| Method | What it does |
|---|---|
| Custom instance | name, identifier (follows the name until edited), version type (Releases / Snapshots / Old Beta / Old Alpha from the official manifest), version search, loader, loader versions (official metadata; Forge and NeoForge "recommended" only where published), prepare now |
| Modrinth modpack | search, pages, details with versions, choose a version, identifier, confirmation, verified installation |
| Import a local modpack | path to a `.mrpack`, which is read and validated first (preview), then an identifier and confirmation |
| Import from Prism Launcher | the read-only discovery, preview and import (with or without saves) that was previously a separate screen |
| CurseForge | shown as unavailable, with the reason (no approved API access) |

Behaviour:
- **Loading:** the manifest and loader lists load in the background, with loading, empty and error states; Ctrl-R retries.
- **Validation:** name, identifier syntax, duplicates, the version being in the manifest, and the loader list for the version.
- **Nothing is created** before the confirmation, which shows the target, preparation, Java selection and free disk space.
- **On success:** the new instance's workspace opens if you are still on Home or the creation screen.
- **On failure:** the form keeps its values.

## Settings (`s` from Home, F3 elsewhere)

| Category | Contents |
|---|---|
| General | startup screen (always Home), keep selections, history retention, language |
| Appearance | theme, borders, density (applied immediately; environment overrides never saved). Text size is the terminal's font: Appearance explains the running terminal's zoom (Konsole Ctrl++ / Ctrl+- / Ctrl+0 and its profile font, tmux, SSH, others) because no terminal offers a reliable way for a program to change it; there is no Text size setting |
| Language | English, Français (see LOCALIZATION.md) |
| Controls | every action with its keys, `/` search, Enter then a key to rebind (validated for conflicts and reserved keys before `tui-keys.toml` is written atomically), template, reset |
| Java | detected runtimes (after a probe) |
| Minecraft defaults | global launch settings from `config.toml` (read-only here) |
| Downloads | parallel connections of TUI tasks (2 / 4 / 6 / 8, shared by all tasks of the session) |
| Content | default installation policy, how exceptions work, metadata cache statistics (Enter clears) |
| Accounts | account metadata only; login disabled pending approval |
| Storage | data, configuration, instances, cache, Java and backup locations, free space; which data is disposable |
| Privacy and history | selections, clear selections, history retention, view, export (sanitized), clear |
| Advanced and diagnostics | the former Diagnostics screen (system, GPU, drivers, disks, sandbox, Java) and probe |
| About | opens About |

The single-letter shortcuts of earlier versions still work in Settings: `t a d i s h X K w`.

## About (`a` from Home, or Settings › About)

It shows:
- the title, project name, version, build commit and compiler, platform and features;
- the repository URL, if one was configured at build time. The project declares none yet and none is invented, so this reads "not configured";
- the disclaimers and credits;
- `l` for the direct dependencies' licenses;
- `r` to report a bug (the same report as Home `b`);
- `o` to open the repository after a confirmation, only when an https URL is configured.
