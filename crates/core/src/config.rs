use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{Error, Result, paths::AppPaths, storage};

pub const SCHEMA_VERSION: u32 = 1;

pub fn parse_launch_settings(text: &str) -> Result<crate::launch::LaunchSettings> {
    let settings: crate::launch::LaunchSettings = toml::from_str(text)
        .map_err(|_| Error::Unsupported("invalid launch settings TOML; contents not logged"))?;
    settings.validate()?;
    Ok(settings)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub launch: crate::launch::LaunchSettings,
    pub schema_version: u32,
    /// None inherits the data directory. Overrides must be absolute.
    pub instances_dir: Option<PathBuf>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            launch: crate::launch::LaunchSettings::default(),
            schema_version: SCHEMA_VERSION,
            instances_dir: None,
        }
    }
}

impl Config {
    pub fn validate(&self) -> Result<()> {
        self.launch.validate()?;
        if self.schema_version != SCHEMA_VERSION {
            return Err(Error::Invalid(format!(
                "unsupported configuration schema {}; supported: {SCHEMA_VERSION}; no automatic downgrade",
                self.schema_version
            )));
        }
        if self
            .instances_dir
            .as_ref()
            .is_some_and(|p| !p.is_absolute())
        {
            return Err(Error::Invalid(
                "instances_dir must be an absolute path".into(),
            ));
        }
        Ok(())
    }

    pub fn load(path: &Path) -> Result<Self> {
        let Some(text) = storage::read_document(path)? else {
            return Ok(Self::default());
        };
        let config: Self = toml::from_str(&text).map_err(|_| Error::Document {
            path: path.into(),
            reason: "malformed TOML, wrong types or unknown fields",
        })?;
        config.validate()?;
        Ok(config)
    }

    pub fn initialize(path: &Path) -> Result<Self> {
        let config = Self::default();
        let text = toml::to_string_pretty(&config)
            .map_err(|_| Error::Invalid("cannot serialize configuration".into()))?;
        storage::create_document(
            path,
            &format!(
                "# TUI MC Launcher configuration; schema 1. No credentials belong in this file.\n{text}"
            ),
        )?;
        Ok(config)
    }

    pub fn instances_path(&self, paths: &AppPaths) -> PathBuf {
        self.instances_dir
            .clone()
            .unwrap_or_else(|| paths.instances_dir())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_config_uses_defaults_without_writes() -> Result<()> {
        let dir = tempfile::tempdir().map_err(|e| Error::io("create test directory", "test", e))?;
        let path = dir.path().join("missing/config.toml");
        assert_eq!(Config::load(&path)?.schema_version, SCHEMA_VERSION);
        assert!(!path.exists());
        Ok(())
    }

    #[test]
    fn initialization_roundtrips_and_refuses_clobbering() -> Result<()> {
        let dir = tempfile::tempdir().map_err(|e| Error::io("create test directory", "test", e))?;
        let path = dir.path().join("config.toml");
        Config::initialize(&path)?;
        assert_eq!(Config::load(&path)?.schema_version, SCHEMA_VERSION);
        assert!(Config::initialize(&path).is_err());
        Ok(())
    }

    #[test]
    fn corrupt_unknown_and_future_config_is_preserved() -> Result<()> {
        let dir = tempfile::tempdir().map_err(|e| Error::io("create test directory", "test", e))?;
        let path = dir.path().join("config.toml");
        for text in [
            "",
            "# truncated file with no schema",
            "broken = [",
            "schema_version = 100",
            "unknown = 'private-value'",
            "instances_dir = 'relative'",
        ] {
            std::fs::write(&path, text).map_err(|e| Error::io("write test", &path, e))?;
            let error = Config::load(&path)
                .err()
                .ok_or_else(|| Error::Invalid("bad configuration unexpectedly accepted".into()))?;
            assert!(!error.to_string().contains("private-value"));
            assert_eq!(storage::read_document(&path)?.as_deref(), Some(text));
        }
        Ok(())
    }

    #[test]
    fn absolute_instance_override_is_loaded() -> Result<()> {
        let dir = tempfile::tempdir().map_err(|e| Error::io("create test directory", "test", e))?;
        let path = dir.path().join("config.toml");
        let override_path = dir.path().join("separate instances 世界");
        let config = Config {
            instances_dir: Some(override_path.clone()),
            ..Config::default()
        };
        let text = toml::to_string(&config).map_err(|_| Error::Invalid("serialize test".into()))?;
        storage::create_document(&path, &text)?;
        assert_eq!(Config::load(&path)?.instances_dir, Some(override_path));
        Ok(())
    }

    #[test]
    fn launch_inheritance_and_old_schema_one_compatibility()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("config.toml");
        std::fs::write(&path, "schema_version = 1\n")?;
        let mut config = Config::load(&path)?;
        config.launch.max_ram_mib = 4096;
        config
            .launch
            .environment
            .insert("SHARED".into(), "global".into());
        let settings = config
            .launch
            .overlay("width = 1280\n[environment]\nLOCAL = 'instance'\n")?;
        assert_eq!(settings.max_ram_mib, 4096);
        assert_eq!(settings.width, 1280);
        assert_eq!(settings.environment.len(), 2);
        assert!(settings.overlay("min_ram_mib = 8192").is_err());
        Ok(())
    }
}
