//! The update command for made-up installations, against what upstream's own
//! code said (`tests/upstream/make-installs.mjs`).

use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_acp_registry::fetch::{Body, Fetch, FetchError};
use talia_maintenance::{Maintenance, Program};
use talia_prims::ManualClock;

/// Nothing here asks the network.
pub struct NoNetwork;

#[async_trait]
impl Fetch for NoNetwork {
    async fn get(&self, _url: &str) -> Result<Box<dyn Body>, FetchError> {
        Err(FetchError::Network("no network in tests".to_owned()))
    }
}

pub fn executable(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[tokio::test]
async fn each_installation_is_updated_as_upstream_updates_it() {
    let layouts: Value = serde_json::from_str(include_str!("../upstream/layouts.json")).unwrap();
    let expected: Value =
        serde_json::from_str(include_str!("../upstream/expected-installs.json")).unwrap();
    let maintenance = Maintenance::new(Arc::new(NoNetwork), Arc::new(ManualClock::at(0)));
    for layout in layouts.as_array().unwrap() {
        let name = layout["name"].as_str().unwrap();
        let folder = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(folder.path()).unwrap();
        let root_text = root.to_str().unwrap();
        for (file, text) in layout["files"].as_object().unwrap() {
            let text = text.as_str().unwrap().replace("ROOT", root_text);
            executable(&root.join(file), &text);
        }
        for (link, target) in layout["links"].as_object().into_iter().flatten() {
            let link = root.join(link);
            std::fs::create_dir_all(link.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(root.join(target.as_str().unwrap()), link).unwrap();
        }
        let path: Vec<String> = layout["path"]
            .as_array()
            .unwrap()
            .iter()
            .map(|folder| root.join(folder.as_str().unwrap()).display().to_string())
            .collect();
        let home = root.join("home");
        let mut env: talia_claude_cli::options::Env = [
            ("PATH".into(), path.join(":").into()),
            ("HOME".into(), home.clone().into()),
        ]
        .into_iter()
        .collect();
        for (name, value) in layout["env"].as_object().into_iter().flatten() {
            let value = value.as_str().unwrap().replace("ROOT", root_text);
            env.insert(name.into(), value.into());
        }
        let driver = layout["driver"].as_str().unwrap();
        let program = Program {
            driver: driver.to_owned(),
            binary: match driver {
                "claudeAgent" => "claude".to_owned(),
                other => other.to_owned(),
            },
            env: env.clone(),
            server: env,
            home,
            version: Some("1.0.0".to_owned()),
        };
        let found = maintenance.resolve(&program).await;
        let relative = |text: &str| text.replace(root_text, "ROOT");
        let said = found.map_or(Value::Null, |install| {
            let update = install.update;
            json!({
                "command": relative(&update.command),
                "executable": relative(&update.executable),
                "args": update.args.iter().map(|arg| relative(arg)).collect::<Vec<_>>(),
                "lockKey": update.lock_key.replace(&root_text.to_lowercase(), "ROOT"),
            })
        });
        assert_eq!(said, expected[name], "{name}");
    }
}
