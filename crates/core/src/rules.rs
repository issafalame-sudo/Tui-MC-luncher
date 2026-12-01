use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuleContext {
    pub os: String,
    pub arch: String,
    pub version: Option<String>,
    pub features: BTreeMap<String, bool>,
}
impl RuleContext {
    pub fn host() -> Self {
        Self {
            os: if cfg!(target_os = "macos") {
                "osx".into()
            } else {
                std::env::consts::OS.into()
            },
            arch: std::env::consts::ARCH.into(),
            version: if cfg!(target_os = "linux") {
                std::fs::read_to_string("/proc/sys/kernel/osrelease")
                    .ok()
                    .map(|s| s.trim().to_owned())
            } else {
                None
            },
            features: BTreeMap::new(),
        }
    }
    pub fn allows(&self, rules: &[serde_json::Value]) -> Result<bool> {
        let mut allowed = rules.is_empty();
        for rule in rules {
            let rule = rule.as_object().ok_or(Error::Unsupported("invalid rule"))?;
            if rule
                .keys()
                .any(|k| !["action", "os", "features"].contains(&k.as_str()))
            {
                return Err(Error::Unsupported("unknown rule field"));
            }
            let action = match rule.get("action").and_then(|v| v.as_str()) {
                Some("allow") => true,
                Some("disallow") => false,
                _ => return Err(Error::Unsupported("invalid rule action")),
            };
            let mut matches = true;
            if let Some(os) = rule.get("os") {
                let os = os
                    .as_object()
                    .ok_or(Error::Unsupported("invalid OS rule"))?;
                if let Some(name) = os.get("name") {
                    matches &=
                        name.as_str().ok_or(Error::Unsupported("invalid OS name"))? == self.os;
                }
                if !matches {
                    continue;
                }
                if os
                    .keys()
                    .any(|k| !["name", "arch", "version", "versionRange"].contains(&k.as_str()))
                {
                    return Err(Error::Unsupported("unknown OS rule"));
                }
                if let Some(arch) = os.get("arch") {
                    let arch = arch
                        .as_str()
                        .ok_or(Error::Unsupported("invalid architecture rule"))?;
                    let host = match self.arch.as_str() {
                        "x86_64" => "amd64",
                        "aarch64" => "aarch64",
                        other => other,
                    };
                    matches &= arch == self.arch || pattern(arch, host)?;
                }
                if !matches {
                    continue;
                }
                if let Some(version) = os.get("version") {
                    matches &= pattern(
                        version
                            .as_str()
                            .ok_or(Error::Unsupported("invalid OS version rule"))?,
                        self.version
                            .as_deref()
                            .ok_or(Error::Unsupported("host OS version unavailable"))?,
                    )?;
                }
                if let Some(range) = os.get("versionRange") {
                    let range = range
                        .as_object()
                        .ok_or(Error::Unsupported("invalid OS version range"))?;
                    let version = numeric(
                        self.version
                            .as_deref()
                            .ok_or(Error::Unsupported("host OS version unavailable"))?,
                    )?;
                    if range.keys().any(|k| k != "min" && k != "max") {
                        return Err(Error::Unsupported("unknown OS version range field"));
                    }
                    if let Some(min) = range.get("min") {
                        matches &= version
                            >= numeric(
                                min.as_str()
                                    .ok_or(Error::Unsupported("invalid min version"))?,
                            )?;
                    }
                    if let Some(max) = range.get("max") {
                        matches &= version
                            < numeric(
                                max.as_str()
                                    .ok_or(Error::Unsupported("invalid max version"))?,
                            )?;
                    }
                }
            }
            if let Some(features) = rule.get("features") {
                for (name, value) in features
                    .as_object()
                    .ok_or(Error::Unsupported("invalid feature rule"))?
                {
                    matches &= self.features.get(name).copied().unwrap_or(false)
                        == value
                            .as_bool()
                            .ok_or(Error::Unsupported("invalid feature value"))?;
                }
            }
            if matches {
                allowed = action;
            }
        }
        Ok(allowed)
    }
}
fn numeric(text: &str) -> Result<[u32; 4]> {
    let mut result = [0; 4];
    let parts: Vec<_> = text.split('.').collect();
    if parts.len() > 4 {
        return Err(Error::Unsupported("invalid numeric OS version"));
    }
    for (i, p) in parts.iter().enumerate() {
        result[i] = p
            .parse()
            .map_err(|_| Error::Unsupported("invalid numeric OS version"))?;
    }
    Ok(result)
}
fn pattern(pattern: &str, text: &str) -> Result<bool> {
    if pattern.len() > 1024 || text.len() > 1024 {
        return Err(Error::Unsupported("rule pattern exceeds limit"));
    }
    regex::RegexBuilder::new(pattern)
        .size_limit(1024 * 1024)
        .dfa_size_limit(1024 * 1024)
        .build()
        .map(|r| r.is_match(text))
        .map_err(|_| Error::Unsupported("unsupported or invalid rule regex"))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn os_regex_features_order_and_ranges() -> Result<()> {
        let c = RuleContext {
            os: "windows".into(),
            arch: "x86_64".into(),
            version: Some("10.0.19045".into()),
            features: BTreeMap::from([("has_custom_resolution".into(), true)]),
        };
        assert!(c.allows(&[serde_json::json!({"action":"allow","os":{"name":"windows","arch":"amd64","version":"^10\\.","versionRange":{"min":"10.0.17134"}},"features":{"has_custom_resolution":true}})])?);
        assert!(!c.allows(&[
            serde_json::json!({"action":"allow"}),
            serde_json::json!({"action":"disallow","os":{"name":"windows"}})
        ])?);
        Ok(())
    }
}
