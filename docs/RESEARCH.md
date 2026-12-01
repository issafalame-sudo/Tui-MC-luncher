# Phase 0 research and risk register

Historical dev.1 pre-install review. Current Phase 0 remediation and Phase 1 decisions/results supersede the implementation-state statements below: see `PHASE0-REVIEW.md`, `PHASE1-RESEARCH.md` and the current delivery report.

Inspected 2026-11-29. Links are primary sources; descriptions are limited to what was inspected. No upstream code is copied or vendored and no production network provider is implemented in this milestone.

## Reusable projects

| Source | Verified observations | Decision |
|---|---|---|
| [Prism Launcher](https://github.com/PrismLauncher/PrismLauncher), `launcher/minecraft/MinecraftInstance.cpp` | Active; GitHub license summary GPL-3.0; inspected source SPDX **GPL-3.0-only**, with separately attributed Apache work. C++/Qt engine separates Java checks, authentication/ownership, assets/libraries/natives and launch steps. | Architectural/format reference only. No Qt or copied GPL code added. Review file-level licenses for any future reuse. |
| [PortableMC](https://github.com/theorzr/portablemc), README | Active; Apache-2.0. Current upstream offers Rust core/CLI crates (not merely the older Python implementation), loaders, Java, downloads and Microsoft/offline support. | Strong reuse candidate. Detailed current Rust API and transitive dependency review is a Phase 1 prerequisite. Unrestricted offline behavior must never bypass this project's ownership gate. Do not reimplement its complex services without evaluating reuse. |
| [Ratatui](https://github.com/ratatui/ratatui) | Active; MIT. | Defer installation to TUI milestone; use a UI-only adapter, never embed domain logic. |

GitHub repository activity/license metadata was checked via each repository's API. A repository license summary does not establish every file's license or attest absence of vulnerabilities.

## APIs and restrictions

- [Microsoft device authorization protocol](https://learn.microsoft.com/en-us/entra/identity-platform/v2-oauth2-device-code): verified `/devicecode` and `/token` request shapes, public-client ID requirement, polling interval, pending/declined/expired behavior and refresh support. Documentation alone does **not** grant Minecraft/Xbox API permission. Authorized OAuth registration, Xbox/XSTS/Minecraft service eligibility, entitlements and profile contracts need explicit follow-up before implementation. No credentials or borrowed application ID added.
- [Mojang version manifest](https://piston-meta.mojang.com/mc/game/version_manifest_v2.json): live HTTPS response checked; index fields include `latest`, `versions`, version `id`, `type`, URL, timestamps and SHA-1. Followed the returned version URL, observing `arguments`, asset index, libraries, downloads, `mainClass`, `javaVersion` and logging metadata. Java requirements come from `javaVersion.majorVersion`, not a global hardcoded assumption. This is a first-party live metadata observation, **not** a game launch test or a promise of API stability. Client JAR was not downloaded or redistributed.
- [Modrinth API](https://docs.modrinth.com/api/): production `api.modrinth.com`, versioned API, required identifying User-Agent, rate-limit headers and hash-based file identity. Most reads do not require authentication. Observe headers rather than assuming a fixed quota. Implementation deferred.
- [CurseForge API](https://docs.curseforge.com/rest-api/): `api.curseforge.com`, `x-api-key`, third-party approval/key process and pagination restrictions. Provider/author download restrictions must be honored; no scraping or bypass. Implementation gated on authorized access.

## Direct dependency review

Latest stable versions, repository activity, license and MSRV were checked through the crates.io API before adding dependencies. Resolved transitive versions are in `Cargo.lock`; security and actual binary-size measurements belong in the validation report, not this pre-install review.

| Dependency | Version selected | License | Purpose / footprint decision |
|---|---|---|---|
| clap | 4.6.10 | MIT OR Apache-2.0 | Parsing/help/derive; default features disabled, no ANSI/color layer. |
| serde | 1.0.229 | MIT OR Apache-2.0 | Shared typed configuration and JSON models; derive enabled. |
| serde_json | 1.0.154 | MIT OR Apache-2.0 | CLI-only structured output; no duplicate model system. |
| toml | 1.2.3+spec-1.1.0 | MIT OR Apache-2.0 | Read/write configuration and small manifests. |
| thiserror | 2.0.21 | MIT OR Apache-2.0 | Typed, contextual core errors; no additional anyhow layer. |
| tempfile | 3.27.0 | MIT OR Apache-2.0 | Reuses maintained cross-platform no-clobber publication instead of inventing temporary filenames; also isolates tests. |
| tracing | 0.1.44 | MIT | CLI diagnostics only; no attributes/async features. |
| tracing-subscriber | 0.3.23 | MIT | Minimal stderr formatting; default features disabled, no ANSI/regex/env-filter/JSON subscriber. |

All declared MSRVs fit Rust 1.100. Keep std platform queries for the three system fields currently displayed; avoid pulling sysinfo solely for them. Tokio/Reqwest/Ratatui/Crossterm/keyring/SQLite/archive/NBT dependencies require separate reviews when used. Distribution licensing remains undecided; this workspace is private/non-publishable.

## Risks / mitigation gates

1. **OAuth approval and credential storage:** external access gate; design mocks and keyring abstraction, never fake login or insecure silent fallback.
2. **Complex launch formats and ancient versions:** inspect current PortableMC API and official metadata; test inheritance/rules/arguments/hashes/native extraction before claiming support.
3. **Untrusted archives and imported hooks:** no import/extraction yet. Add canonical/descriptor-relative confinement, symlink policy, zip-slip/zip-bomb/resource limits and transaction tests before imports; hooks stay inert without consent.
4. **Storage races/interruption:** immutable metadata is no-clobber; whole-instance creation can leave an incomplete directory. Refuse incomplete records, preserve data, add locking/recovery before mutable operations.
5. **Dependency/binary growth:** reviewed minimal features, centralized deps and measured release profiles; defer unused frameworks.
6. **Platform compatibility:** Fedora tested first. Other platforms have only preliminary path policies/CI definitions; do not call them supported yet.
7. **Privacy and debugging:** no telemetry or network in production milestone; never log config contents, parser excerpts or future tokens. Full export redaction still needs implementation before any sharing feature.
