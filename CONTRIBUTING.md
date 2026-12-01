# Contributing

> **This is an experimental technical Pre-Alpha. Minecraft authentication and gameplay are not available in this release.**

Thank you for helping. The most useful contributions right now are **bug reports from testers**. Code contributions are welcome too; read "Licensing" first.

## Reporting bugs and ideas

- **Bugs:** use the **Bug report** issue template. Attach the reviewed output of `tui-mc doctor report` (TUI: `b` on Home). [docs/TESTER-GUIDE.md](docs/TESTER-GUIDE.md) lists what to test.
- **Ideas:** use the **Feature request** template. Check [FEATURES.md](FEATURES.md) and [ROADMAP.md](ROADMAP.md) first.
- **Questions and general feedback:** use GitHub Discussions, if the maintainers have enabled them.
- **Security problems:** never in public; see [SECURITY.md](SECURITY.md).
- **Before posting:** remove tokens, passwords, personal paths and names.

**Out of scope:**
- requests to bypass Minecraft account ownership, play offline without a verified account, or bypass a provider's download rules;
- requests that use another application's OAuth client ID.

These will be closed.

## Licensing

The project is licensed under the [MIT License](LICENSE). By submitting a contribution you agree that it is licensed under the same terms, and you confirm that you have the right to submit it.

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

## Project rules (maintainers)

Read the entire root `AGENTS.md` first; it is the authoritative specification. Inspect Git status, preserve user work and keep milestones small. Never replace a working component with a fake implementation or advertise a roadmap item as finished.

Use stable Rust 1.100+, Rustfmt and Clippy. Add tests for successful operations **and** corrupt/malicious input, permission/interruption/network failures as applicable. Do not access personal accounts, credentials, worlds or existing Prism instances in tests. Use temporary directories and fixtures, injected dependencies and bounded mocks. Real integration tests require consent and documented prerequisites.

Before delivery run `python3 scripts/validate.py --require-audits`, review the diff/security boundaries, scan for secrets, run the real release executable and record measured performance when relevant. Fix failures and repeat the complete applicable validation. If an environment gate prevents a check, explicitly record Not run/Blocked; never invent success.

Maintain `ROADMAP.md`, `docs/feature-status.json`, all relevant documentation and a versioned validation report. Regenerate `FEATURES.md` with `python3 scripts/sync_features.py`; the generator fails on stale evidence if the source specification changes. A `Tested` status requires actually executed corresponding tests and must describe their limits.

Dependency additions require maintenance/license/MSRV/security/size review and reuse assessment. Do not add root requirements, unsafe Rust, shell-interpolated arguments, telemetry, private secrets or executable imported hooks. A project distribution license and release workflow remain to be chosen; do not publish this private workspace as a stable product.
