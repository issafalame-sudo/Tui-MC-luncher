## What and why

<!-- What the change does and the problem it solves. Link issues: "Fixes #123". -->

## How it was tested

<!-- Commands you ran and their results. Do not claim checks you did not run. -->

- [ ] `cargo fmt --all -- --check`
- [ ] `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings`
- [ ] `cargo test --workspace --all-features --locked`
- [ ] `cargo test --workspace --no-default-features --locked`
- [ ] TUI changes tried in a real terminal (and `python3 scripts/tui_pty.py target/release/tui-mc`)

## Checklist

- [ ] No tokens, credentials, personal paths or real user data in code, tests, fixtures or logs
- [ ] New user-visible text added to both `crates/cli/locales/en.toml` and `fr.toml`
- [ ] `FEATURES.md` / `docs/feature-status.json` updated if a feature's status changed (`python3 scripts/sync_features.py`)
- [ ] `CHANGELOG.md` updated for user-visible changes
- [ ] Destructive operations ask for confirmation and are documented
- [ ] New dependencies justified (license, maintenance, size) and accepted by `cargo deny check`
