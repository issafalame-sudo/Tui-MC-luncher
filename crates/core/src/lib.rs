//! UI-independent launcher services. Frontends own presentation, not business logic.

pub mod accounts;
pub mod archives;
pub mod auth;
pub mod cache_clean;
pub mod config;
pub mod console;
pub mod content;
pub mod crash;
pub mod datapacks;
pub mod diagnostics;
pub mod dns;
pub mod downloads;
pub mod error;
pub mod files;
#[doc(hidden)]
pub mod fuzzing;
pub mod game_files;
pub mod installation;
pub mod installer_plan;
pub mod instances;
pub mod java;
pub mod launch;
pub mod launch_edit;
pub mod loaders;
pub mod minecraft;
pub mod mod_metadata;
pub mod modrinth;
pub mod mrpack;
pub mod nbt;
pub mod oauth;
pub mod paths;
pub mod prism_export;
pub mod prism_import;
pub mod process;
pub mod progress;
pub mod properties;
pub mod quickplay;
pub mod report;
pub mod resourcepacks;
pub mod rules;
pub mod runtimes;
pub mod sandbox;
pub mod servers;
pub mod shader_settings;
pub mod shaders;
pub mod storage;
pub mod system;
pub mod vanilla;
pub mod versions;
pub mod worlds;
pub mod zlib;

pub use error::{Error, Result};

/// Persistent namespace (directory names under the platform locations).
/// Changing this does not migrate existing data: see `LEGACY_APP_ID`.
pub const APP_ID: &str = "tui-mc-launcher";
/// The namespace used before the project was named TUI MC Launcher
/// (development builds up to 0.1.0-dev.13). When none of the new
/// directories exist but legacy ones do, `AppPaths::discover` keeps using
/// the legacy directories so existing instances stay visible; nothing is
/// moved, copied or deleted automatically.
pub const LEGACY_APP_ID: &str = "prism-cli";
/// Public application name.
pub const APP_NAME: &str = "TUI MC Launcher";
