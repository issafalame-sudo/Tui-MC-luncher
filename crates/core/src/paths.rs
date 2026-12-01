use std::{
    env,
    ffi::OsString,
    path::{Path, PathBuf},
};

use serde::Serialize;

use crate::{APP_ID, Error, LEGACY_APP_ID, Result};

#[derive(Debug, Clone, Serialize)]
pub struct AppPaths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub state_dir: PathBuf,
    /// The directories are the legacy `prism-cli` ones (kept because they
    /// exist and the new ones do not). Reported by `doctor`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub legacy: bool,
}

impl AppPaths {
    pub fn discover(root: Option<&Path>) -> Result<Self> {
        Self::from_environment(root, |key| env::var_os(key))
    }

    /// Environment is injected so tests never mutate process-global environment.
    pub fn from_environment(
        root: Option<&Path>,
        get: impl Fn(&str) -> Option<OsString>,
    ) -> Result<Self> {
        if let Some(root) = root {
            let root = if root.is_absolute() {
                root.to_owned()
            } else {
                env::current_dir()
                    .map_err(|e| Error::io("resolve current directory", root, e))?
                    .join(root)
            };
            return Ok(Self {
                config_dir: root.join("config"),
                data_dir: root.join("data"),
                cache_dir: root.join("cache"),
                state_dir: root.join("state"),
                legacy: false,
            });
        }
        let new = Self::platform(APP_ID, &get)?;
        if !new.config_dir.exists() && !new.data_dir.exists() {
            let old = Self::platform(LEGACY_APP_ID, &get)?;
            if old.config_dir.is_dir() || old.data_dir.is_dir() {
                return Ok(Self {
                    legacy: true,
                    ..old
                });
            }
        }
        Ok(new)
    }

    /// The platform locations for one namespace (no file system access).
    fn platform(id: &str, get: &impl Fn(&str) -> Option<OsString>) -> Result<Self> {
        #[cfg(target_os = "windows")]
        {
            let roaming = absolute(get, "APPDATA").ok_or_else(|| {
                Error::Invalid("APPDATA must be an absolute path; use --root".into())
            })?;
            let local = absolute(get, "LOCALAPPDATA").ok_or_else(|| {
                Error::Invalid("LOCALAPPDATA must be an absolute path; use --root".into())
            })?;
            Ok(Self {
                config_dir: roaming.join(id),
                data_dir: local.join(id).join("data"),
                cache_dir: local.join(id).join("cache"),
                state_dir: local.join(id).join("state"),
                legacy: false,
            })
        }
        #[cfg(target_os = "macos")]
        {
            let home = absolute(get, "HOME").ok_or_else(|| {
                Error::Invalid("HOME must be an absolute path; use --root".into())
            })?;
            let support = home.join("Library/Application Support").join(id);
            Ok(Self {
                config_dir: support.join("config"),
                data_dir: support.join("data"),
                cache_dir: home.join("Library/Caches").join(id),
                state_dir: support.join("state"),
                legacy: false,
            })
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            let home = absolute(get, "HOME");
            let base = |key, fallback| -> Result<PathBuf> {
                absolute(get, key)
                    .or_else(|| home.as_ref().map(|h| h.join(fallback)))
                    .map(|p| p.join(id))
                    .ok_or_else(|| {
                        Error::Invalid(format!("set absolute {key} or HOME, or use --root"))
                    })
            };
            Ok(Self {
                config_dir: base("XDG_CONFIG_HOME", ".config")?,
                data_dir: base("XDG_DATA_HOME", ".local/share")?,
                cache_dir: base("XDG_CACHE_HOME", ".cache")?,
                state_dir: base("XDG_STATE_HOME", ".local/state")?,
                legacy: false,
            })
        }
    }

    pub fn config_file(&self) -> PathBuf {
        self.config_dir.join("config.toml")
    }
    pub fn instances_dir(&self) -> PathBuf {
        self.data_dir.join("instances")
    }
}

fn absolute(get: &impl Fn(&str) -> Option<OsString>, key: &str) -> Option<PathBuf> {
    get(key).map(PathBuf::from).filter(|p| p.is_absolute())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_root_needs_no_environment() -> Result<()> {
        let temp =
            tempfile::tempdir().map_err(|e| Error::io("create test directory", "test", e))?;
        let paths = AppPaths::from_environment(Some(temp.path()), |_| None)?;
        assert_eq!(paths.config_file(), temp.path().join("config/config.toml"));
        assert!(!paths.config_dir.exists());
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn xdg_ignores_relative_paths() -> Result<()> {
        let paths = AppPaths::from_environment(None, |key| match key {
            "HOME" => Some("/home/test".into()),
            "XDG_CONFIG_HOME" => Some("relative".into()),
            "XDG_DATA_HOME" => Some("/srv/data".into()),
            _ => None,
        })?;
        assert_eq!(
            paths.config_dir,
            PathBuf::from("/home/test/.config/tui-mc-launcher")
        );
        assert_eq!(paths.data_dir, PathBuf::from("/srv/data/tui-mc-launcher"));
        assert!(!paths.legacy);
        Ok(())
    }

    /// Renaming must not hide existing data: legacy `prism-cli`
    /// directories are used (never moved) while the new ones do not exist,
    /// and the new ones win as soon as they exist.
    #[cfg(target_os = "linux")]
    #[test]
    fn legacy_directories_stay_in_use_until_new_ones_exist() -> Result<()> {
        let t = tempfile::tempdir().map_err(|e| Error::io("create test directory", "test", e))?;
        let home = t.path().to_owned();
        let env = |key: &str| (key == "HOME").then(|| home.clone().into_os_string());
        // Nothing yet: the new names.
        let p = AppPaths::from_environment(None, env)?;
        assert!(!p.legacy && p.data_dir.ends_with("tui-mc-launcher"));
        // A dev.12/dev.13 data directory exists: it stays in use, untouched.
        let legacy = home.join(".local/share/prism-cli/instances/old");
        std::fs::create_dir_all(&legacy).map_err(|e| Error::io("create", &legacy, e))?;
        let p = AppPaths::from_environment(None, env)?;
        assert!(p.legacy);
        assert_eq!(p.data_dir, home.join(".local/share/prism-cli"));
        assert_eq!(p.config_dir, home.join(".config/prism-cli"));
        assert!(legacy.is_dir());
        // The owner moved (or created) the new directory: it wins.
        let new = home.join(".config/tui-mc-launcher");
        std::fs::create_dir_all(&new).map_err(|e| Error::io("create", &new, e))?;
        let p = AppPaths::from_environment(None, env)?;
        assert!(!p.legacy && p.config_dir == new);
        assert!(legacy.is_dir(), "legacy data is never removed");
        Ok(())
    }

    #[test]
    fn missing_environment_is_actionable() {
        assert!(AppPaths::from_environment(None, |_| None).is_err());
    }
}
