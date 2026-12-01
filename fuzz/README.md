# Fuzz harnesses

Ten libFuzzer targets for parsers that read untrusted input. Each one calls
`tui_mc_core::fuzzing::run(<target>, data)`; the target list and seed inputs
are in `crates/core/src/fuzzing.rs`.

| Target | Input |
|---|---|
| `nbt` | NBT (level.dat, servers.dat) |
| `mrpack_archive` | a whole `.mrpack` archive (zip structure, paths, sizes) |
| `mrpack_index` | `modrinth.index.json` inside a valid zip |
| `mod_jar` | `fabric.mod.json` and `META-INF/mods.toml` inside a valid jar |
| `shader_properties` | `shaders.properties` and shader setting text |
| `prism_cfg` | Prism Launcher `instance.cfg` |
| `settings_toml` | launcher `config.toml` and launch settings |
| `pack_metadata` | `pack.mcmeta`, `version.json` and server status JSON |
| `provider_json` | Modrinth project/version JSON and Minecraft version metadata |
| `crash_log` | crash reports and logs |

Requirements (not installed by the project): a nightly Rust toolchain and
`cargo-fuzz` 0.13 (`rustup toolchain install nightly`,
`cargo install cargo-fuzz`). Then, from the repository root:

```sh
cargo +nightly fuzz run nbt -- -max_total_time=60
```

Without nightly, the same targets run under a bounded, non-coverage-guided
mutation campaign on the stable toolchain:

```sh
PRISM_FUZZ_SECONDS=30 cargo test --release -p tui-mc-core --lib \
  fuzzing::tests::campaign_all_targets -- --ignored --nocapture
```

Panicking inputs are written to `target/fuzz-findings/<target>/`.
