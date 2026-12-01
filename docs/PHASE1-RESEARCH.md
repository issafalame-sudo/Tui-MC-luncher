# Phase 1 reuse, API and dependency review

Inspected 2026-11-29. No upstream launcher code was copied. This document distinguishes official documentation, first-party live metadata observations, and third-party implementation references. No first-party license is selected by these decisions.

## PortableMC evaluation before engine work

Reviewed PortableMC 5.0.6 at Git revision `6e86e46242a5ea1778747a291cc20b9bddfadbea`: workspace/core Cargo manifests, `lib.rs`, `http.rs`, `tokio.rs`, `download.rs`, complete `msa.rs`, and public installer/session APIs in `base/mod.rs` and `moj/mod.rs`.

License Apache-2.0; MSRV 1.88.0. Active and a useful reference, but its core has no granular feature flags: using one service imports loader/archive/OS/parser/auth functionality too. Public synchronous download/auth/install calls instantiate a Tokio runtime internally; documented nested-runtime calls can panic. Its internal singleton HTTP client cannot be supplied by this project's central network service and has no explicit connect/read/total timeout configuration in the inspected builder. Batch download concurrency is hardcoded to 40, with u32 aggregate sizes and no public resume/cancellation/bandwidth policy controls. Existing-cache verification is conditional rather than mandatory.

Its optional account database serializes refresh/access tokens to JSON and derives Debug on secret-bearing account/flow structures. Its installer defaults to offline hostname identities when authentication is absent; this project's ownership gate must not inherit that policy. Authentication uses a profile check rather than a separately exposed entitlement check and decodes a service JWT payload; Microsoft explicitly warns against depending on opaque service-token formats. These are integration-policy differences, **not** claims of a published vulnerability or a security audit of PortableMC.

**Decision:** do not embed the monolithic crate for this milestone. Implement small independent async HTTP/cache/version/Java services behind the existing core boundary, with the required timeout, integrity, recovery and ownership policies. Reconsider a narrowly wrapped adapter for complex legacy/loader processing later, after its policy/size/security implications are measured. Do not borrow another launcher's OAuth client ID or copy upstream source without a new file-level license review.

## Verified primary sources

- [Mojang version index](https://piston-meta.mojang.com/mc/game/version_manifest_v2.json): live HTTPS index inspected, then followed returned version metadata and asset-index URLs. Validated observed fields `latest`, version IDs/types/release timestamps/URLs/SHA-1, `javaVersion`, client/library descriptors, rules and assets. This is a **first-party live schema observation**, not an official versioned schema contract; strict bounds and explicit unsupported errors handle changes. No Minecraft version number is hardcoded as latest.
- [RFC 9110](https://www.rfc-editor.org/rfc/rfc9110.html), sections 14/15: byte Range, Content-Range, 200/206/416 behavior and Retry-After semantics reviewed. Require exact expected byte bounds before appending; if Range is ignored, restart from zero. Full expected size and SHA-1 must match before publication. Hash-bound resume does not assume an unchanged entity based on a weak validator. Integer Retry-After is honored; long or date-form limits stop retries rather than retrying prematurely.
- [Reqwest 0.13.5 client API](https://docs.rs/reqwest/0.13.5/reqwest/struct.ClientBuilder.html): reviewed current timeout, HTTPS-only, connection-pool, redirect and decompression controls. No TLS validation bypass. Redirects are refused, not followed to an unverified scheme/host.
- [Java SE 25 `java` command](https://docs.oracle.com/en/java/javase/25/docs/specs/man/java.html): `-XshowSettings:properties`, `-version`, properties and launcher environment-option behavior reviewed. Probe explicitly removes Java argument-injection environment variables, bounds stdout/stderr, times out and reaps its child; no shell-interpolated execution.
- Mojang Java runtime catalog at `https://piston-meta.mojang.com/v1/products/java-runtime/2ec0cc96c44e5a76b9c8b7c39df7210883d12871/all.json`: URL found in the inspected PortableMC implementation, then **verified against the first-party HTTPS response**, including the returned runtime manifest. Observed platform/component/version/manifest descriptors and file/directory/link/raw/lzma entries. This is research only: automatic runtime installation is **not implemented**. A safe runtime installer must handle verified executable files, link confinement, isolated transactional publication/recovery and platform validation before it is advertised.

## Authentication blocker, not a fake implementation

[Microsoft's current device grant documentation](https://learn.microsoft.com/en-us/entra/identity-platform/v2-oauth2-device-code) was reread: authorized public-client registration, polling/expiry/decline handling and refresh are documented. This alone does not verify Xbox Live/XSTS/Minecraft service contracts or grant Minecraft access. Searches located the official [Minecraft Java Game Service API review page](https://help.minecraft.net/hc/en-us/articles/16254801392141-Java-Edition-Game-Service-API-Review-or-Application-Process); direct retrieval and `https://aka.ms/AppRegInfo` timed out. Two older Microsoft Xbox documentation paths returned 404. Microsoft-hosted community Q&A corroborates registration issues but is **not** an authoritative API specification or approval.

No authorized application ID, account consent or accessible current complete official Minecraft authentication contract was supplied. Do not implement guessed endpoints, borrow IDs, store tokens in plaintext, decode service JWTs as a dependency, or fabricate successful accounts/entitlements. Authentication/account management and real owned-account Vanilla launch/log/lifecycle validation remain blocked on these prerequisites. Safe download/version/Java work proceeds independently; remaining non-auth Phase 1 work remains explicitly planned, not silently waived.

## New dependency review

Latest stable crates.io metadata, upstream repositories, licenses and MSRVs were checked before adding these dependencies. All fit Rust 1.100. Actual audit, dependency-tree and size results must come from validation, not this pre-install review.

| Dependency | Version | License / bounded use |
|---|---|---|
| rustix | 1.1.6 | MIT OR Apache-2.0 (also LLVM-exception alternative); safe Unix no-follow/file-system APIs, already transitive through tempfile. |
| tokio | 1.54.1 | MIT; current-thread runtime, network/fs/process/time/signal/sync/I/O/macros only; no multi-thread scheduler or always-running runtime. |
| reqwest | 0.13.5 | MIT OR Apache-2.0; defaults off, rustls-no-provider only; no HTTP2/HTTP3/compression/cookies/form/JSON convenience layers. |
| rustls | 0.23.46 | MIT OR Apache-2.0 OR ISC; defaults off, ring/std/TLS1.2, platform certificate verification through Reqwest. |
| sha1 | 0.11.0 | MIT OR Apache-2.0; defaults off; match available Mojang hashes only, never claim signature/security of mods. |

Serde JSON is reused in the core rather than adding another parser. No new archive, keyring, UUID, database, date, regex or system-information library was added. The CA-data dependency `webpki-root-certs` 1.0.12 uses CDLA-Permissive-2.0: its full license was reviewed, retained in `docs/licenses/`, and allowed only for that exact dependency version. This does **not** license first-party project code. Distribution remains blocked pending owner approval and complete notices packaging.

Dependency duplication review: on Linux, ring requires getrandom 0.2 while tempfile requires 0.4; incompatible major versions cannot safely be unified by an arbitrary override. Additional syn/windows-sys generations occur in platform-specific dependency graphs. Keep the warnings visible, with no advisory ignores or unrelated license exceptions.
