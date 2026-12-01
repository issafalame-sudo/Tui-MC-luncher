use serde::Serialize;

use crate::{config::Config, instances::InstanceStore, paths::AppPaths};

#[derive(Debug, Serialize)]
pub struct Check {
    pub name: &'static str,
    pub passed: bool,
    pub detail: String,
}

/// Read-only local checks. Does not claim network, authentication or launch readiness.
pub fn doctor(paths: &AppPaths) -> Vec<Check> {
    match Config::load(&paths.config_file()) {
        Ok(config) => {
            let store = InstanceStore::new(config.instances_path(paths));
            let mut checks = vec![Check {
                name: "configuration",
                passed: true,
                detail: "schema valid (defaults when absent)".into(),
            }];
            checks.push(match store.list() {
                Ok(instances) => Check {
                    name: "instance_metadata",
                    passed: true,
                    detail: format!(
                        "{} local instance records; Minecraft installation not checked",
                        instances.len()
                    ),
                },
                Err(e) => Check {
                    name: "instance_metadata",
                    passed: false,
                    detail: e.to_string(),
                },
            });
            if paths.legacy {
                checks.push(Check {
                    name: "data_location",
                    passed: true,
                    detail: format!(
                        "using the directories of the project's former name ({}) because the new ones ({}) do not exist yet; nothing was moved. To adopt the new name, move each directory to the same place with the new name while the launcher is closed",
                        crate::LEGACY_APP_ID,
                        crate::APP_ID
                    ),
                });
            }
            checks
        }
        Err(e) => vec![Check {
            name: "configuration",
            passed: false,
            detail: e.to_string(),
        }],
    }
}
