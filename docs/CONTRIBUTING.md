# Contributing

> **This is an experimental technical Pre-Alpha. Minecraft authentication and gameplay are not available in this release.**

Thank you for helping. The most useful contributions right now are **bug reports from testers**. Code contributions are welcome too; read "Licensing" first.

## Reporting bugs and ideas

- **Bugs:** use the **Bug report** issue template. Attach the reviewed output of `tui-mc doctor report` (TUI: `b` on Home). [TESTER-GUIDE.md](TESTER-GUIDE.md) lists what to test.
- **Ideas:** use the **Feature request** template. Check [FEATURES.md](FEATURES.md) first: many features are already planned.
- **Questions and general feedback:** use GitHub Discussions, if the maintainers have enabled them.
- **Security problems:** never in public; see [SECURITY.md](SECURITY.md).
- **Before posting:** remove tokens, passwords, personal paths and names.

**Out of scope:**
- requests to bypass Minecraft account ownership, play offline without a verified account, or bypass a provider's download rules;
- requests that use another application's OAuth client ID.

These will be closed.

## Licensing

The project is licensed under the [MIT License](../LICENSE). By submitting a contribution you agree that it is licensed under the same terms, and you confirm that you have the right to submit it.

**Code from other projects:**
- Do not copy code from projects under incompatible licenses.
- In particular, do not copy code from Prism Launcher (GPL-3.0). The import feature reads Prism Launcher's documented on-disk format and must stay independent of its code.

## Development setup

- **Required:** stable Rust 1.100 or newer, with rustfmt and clippy; Python 3.11 or newer for the scripts.
- **Optional tools:** `scripts/dev_tools.py install` puts cargo-audit, cargo-deny and gitleaks in a private directory (nothing system-wide). Coverage and release packaging also use cargo-llvm-cov 0.9.2, cargo-about 0.9.3 (`--features cli`) and cargo-cyclonedx 0.5.10 (`cargo install --locked`).

```sh
cargo build --locked
cargo test --workspace --all-features --locked
python3 scripts/validate.py            # the full gate (add --require-audits when the tools are installed)
python3 scripts/check_workflows.py     # GitHub Actions policy
```

**Rules for changes:**
- **Tests:** never use real accounts, credentials, worlds or existing Prism Launcher instances. Use temporary directories (`--root`), fixtures and mocks.
- **Text:** new user-visible text goes in both `crates/cli/locales/en.toml` and `fr.toml` (docs/LOCALIZATION.md).
- **CLI and TUI:** both call the same core functions (`crates/core`); do not duplicate business logic in the interface.

## Pull requests

- **Keep them small and focused**, and say how you tested them. Do not claim checks you did not run.
- **No fake implementations:** do not replace a working component with a stub, and do not describe unfinished work as finished.
- **Tests:** add tests for the successful path and for corrupt or malicious input, interruptions and network failures where they apply. Do not access personal accounts, credentials, worlds or existing Prism Launcher instances. Use temporary directories, fixtures, injected dependencies and bounded mocks.
- **Before opening a pull request:** run `python3 scripts/validate.py` (add `--require-audits` once cargo-audit, cargo-deny and gitleaks are installed), review your diff for security boundaries, and scan for secrets. If a check cannot run in your environment, say so in the pull request.
- **Dependencies:** a new one needs a review of its maintenance, license (the project accepts what `cargo deny check` allows), minimum Rust version, security and size, and a check that an existing dependency cannot do the job.
- **Not accepted:** root requirements, `unsafe` Rust without a documented justification, shell-interpolated arguments, telemetry, secrets in the repository, and executing scripts or hooks that come from imports, mods or modpacks.
- **Documentation:** update the relevant file in `docs/` (and `docs/CHANGELOG.md` for user-visible changes). All documentation except `README.md` lives in `docs/`, and `scripts/check_docs.py` checks the structure and the links.
