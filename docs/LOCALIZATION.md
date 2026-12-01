# Localization (TUI)

## How it works

The TUI's own text lives in flat catalogs, one per language, compiled into the binary:
- `crates/cli/locales/<id>.toml` holds `key = "text"` entries.
- Keys are stable identifiers (`home.subtitle`, `settings.cat.language`, …).
- The code calls `i18n::t("key")`, `tf` (with `{name}` parameters) or `tn` (plural forms `<key>.one` and `<key>.other`, using each language's rule: French treats 0 and 1 as singular).

What happens at runtime:
- Only the **active** catalog is parsed, lazily, on first use. English is parsed only when a key is missing from the active catalog, and the tests forbid that for every shipped catalog.
- No framework or new dependency was added: the parser is the `toml` crate the project already uses.
- The active language is per UI thread, and switching it takes effect on the next frame, without a restart.

Choosing the language:
- **Explicit choice:** Settings › Language, saved atomically in `tui.toml` as `language = "fr"`.
- **No choice saved:** the system language (`LC_ALL`, `LC_MESSAGES`, `LANG`) is used when a catalog exists for it; otherwise English.
- **Unknown value in `tui.toml`:** English, with a warning.

## What is translated

**Since dev.12, the TUI's own text is in the catalogs (1,251 keys per language, up from 345 in dev.11).** This covers:
- Home, About, creation, Settings (every category), Instance settings, the Overview;
- workspace navigation and header, status-line key hints;
- dialogs and confirmations;
- the installation review and conflict reports;
- Browse, Mods/Resource packs, the Selection screen;
- worlds, servers and datapacks;
- the resource-pack order and the shader list and editor;
- the console and the Tasks screen with task states;
- notes and task results composed by the TUI;
- errors written by the TUI;
- the help overlay's action descriptions (`help.<action id>`; the keybinding template file stays English because it is a file to edit).

Messages composed in background tasks use the interface language: `spawn` passes it to the worker thread.

**Never translated:**
- project names, mod, pack and provider descriptions (always in their original language; nothing is sent to a translation service);
- shader option names and values read from shader packs, world and server names, MOTDs, raw game logs;
- CLI output, `--json` field names, error identifiers and exit codes, command lines shown in messages;
- files the launcher writes (`tui.toml` comments, the keybinding template, history exports).

**Task titles are localized since dev.13.** Each task carries a typed kind (`TaskKind`: search, plan, batch plan, batch install, apply, join, other) that the code uses instead of the title text. For those kinds the history stores a stable English operation name ("Search", "Plan", "Plan batch", "Install batch", "Apply", "Join") next to the localized title. Other tasks (installs, removals, world and server operations…) still derive the operation name from the title, so it is in the language the task ran in. Titles already stored in the history keep the language they were recorded in.

**Still English in this version, and not claimed as translated:**
- **Messages produced by the core engine** (`tui_mc_core` errors and plan notes, shared with the CLI). They appear inside TUI notes after a localized prefix.
- **History status labels in exported reports.**
- **Two startup errors** printed before the TUI starts (no interactive terminal, `TERM=dumb`): they are CLI errors.
- **Preference warnings** shown while `tui.toml` is first read: they use the system language, because the saved language is not known yet.

## Shipped languages and completeness

A catalog is shipped only when it has every English key with matching placeholders (checked by tests) **and** has been reviewed.

| Language | Id | Status | Keys |
|---|---|---|---|
| English | `en` | Reference catalog | 100 % |
| Français | `fr` | Complete for the catalog (every key), reviewed in this project | 100 % of keys |

Not shipped, because no reviewed translation exists:
- German (`de`), Spanish (`es`), Italian (`it`), Brazilian Portuguese (`pt-BR`), Polish (`pl`), Russian (`ru`);
- Simplified Chinese (`zh-CN`), Japanese (`ja`), Korean (`ko`), Arabic (`ar`).

Machine-made, unreviewed catalogs are not presented as translations. Adding a language means:
1. copy `en.toml`;
2. translate every value, keeping every `{placeholder}`;
3. add a `Locale` entry in `crates/cli/src/tui/i18n.rs`;
4. run the tests (completeness, placeholders and the source scan all apply).

### Arabic and right-to-left text

Ratatui and the terminal emulators TUI MC Launcher targets lay out cells left to right. They do not apply the Unicode bidirectional algorithm, and they do not reliably perform Arabic contextual shaping; how well this works depends on the terminal.

An Arabic catalog could not be shown correctly or verified, so none is shipped.

If one is added later, its text would be stored in logical order and displayed as the terminal renders it. That must be documented per terminal, never claimed as correct by default.

## Unicode width

- Widths are measured in display cells (`unicode-width` through Ratatui): wide CJK characters count two cells, and combining marks count zero.
- `draw::fit` truncates by cells and adds `…`.
- Lists keep one item per fixed number of rows, so mouse hit areas stay exact.

Tests cover:
- CJK and accented instance names on Home at 40, 60 and 120 columns (no line exceeds the width);
- French labels on 40×10, 60×16 and 80×24 terminals for Home, creation and Settings;
- `fit` on wide characters.

## Checks (`cargo test`)

- `every_exposed_catalog_is_valid_complete_and_has_matching_placeholders`: valid TOML, the same keys as English, identical `{placeholders}`, no empty values, no control characters.
- `every_key_used_by_the_tui_exists_in_english`: scans every `t("…")`, `tf("…")` and `tn("…")` in `crates/cli/src/tui` and fails on a key missing from `en.toml`.
- `lookup_falls_back_to_english_then_to_the_key_and_fills_parameters`: fallback, parameters and the French plural rule.
- `language_switches_immediately_and_survives_restarts`: real restarts through `start`; an unknown language value falls back with a warning.
- The real-PTY harness switches to French in Settings, restarts the binary, and checks Home in French with the other preferences intact.
