//! The update command for made-up installations, against what upstream's own
//! code said (`tests/upstream/make-installs.mjs`).

use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_acp_registry::fetch::{Body, Fetch, FetchError};
use talia_maintenance::{Downloads, Maintenance, Program};
use talia_prims::ManualClock;

/// Nothing here asks the network.
pub struct NoNetwork;

#[async_trait]
impl Fetch for NoNetwork {
    async fn get(&self, _url: &str) -> Result<Box<dyn Body>, FetchError> {
        Err(FetchError::Network("no network in tests".to_owned()))
    }
}

/// A channel that names one release, or cannot be asked.
pub struct Channel(pub Option<&'static str>);

#[async_trait]
impl Downloads for Channel {
    async fn releases(&self, _: &str) -> (Option<String>, Option<String>) {
        (None, None)
    }

    async fn channel_release(&self, _: &str) -> Option<String> {
        self.0.map(str::to_owned)
    }

    async fn install(&self, _: &str, _told: &(dyn Fn(String) + Send + Sync)) -> Result<(), String> {
        Err("this channel installs nothing".to_owned())
    }
}

/// Answers these addresses.
pub struct Answers(pub &'static [(&'static str, &'static str)]);

struct Text(Option<Vec<u8>>);

#[async_trait]
impl Body for Text {
    async fn chunk(&mut self) -> Result<Option<Vec<u8>>, FetchError> {
        Ok(self.0.take())
    }
}

#[async_trait]
impl Fetch for Answers {
    async fn get(&self, url: &str) -> Result<Box<dyn Body>, FetchError> {
        if let Some((_, text)) = self.0.iter().find(|(address, _)| *address == url) {
            return Ok(Box::new(Text(Some((*text).into()))));
        }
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
    let fetch = Arc::new(Answers(&[
        (
            "https://api.meta.ai/muse-code/channels/muse-stable",
            r#"{"version":"1.4.4-R10"}"#,
        ),
        (
            "https://api.meta.ai/muse-code/channels/muse-canary",
            r#"{"version":"1.4.4-R10"}"#,
        ),
        ("https://releases.fx.sh/latest.txt", "v2.0.0\n"),
        (
            "https://registry.npmjs.org/%40earendil-works%2Fpi-coding-agent/latest",
            r#"{"version":"2.0.0"}"#,
        ),
    ]));
    let maintenance = Maintenance::new(fetch, Arc::new(ManualClock::at(0)));
    maintenance.downloads_from(Arc::new(Channel(Some("2.0.0"))));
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
        let mut path: Vec<String> = layout["path"]
            .as_array()
            .unwrap()
            .iter()
            .map(|folder| root.join(folder.as_str().unwrap()).display().to_string())
            .collect();
        // On a Mac `uname` says whether `fx upgrade` runs on it.
        if cfg!(target_os = "macos") && layout["driver"] == "fx" {
            path.push("/usr/bin".to_owned());
        }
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
            binary: match (layout["binary"].as_str(), driver) {
                (Some(file), _) => root.join(file).display().to_string(),
                (None, "claudeAgent") => "claude".to_owned(),
                (None, other) => other.to_owned(),
            },
            env: env.clone(),
            server: env,
            home,
            version: Some("1.0.0".to_owned()),
            downloaded: false,
        };
        let relative = |text: &str| text.replace(root_text, "ROOT");
        if driver == "antigravity" {
            let at = "1970-01-01T00:00:00.000Z";
            let advisory = maintenance.advise(&program, true, at).await;
            let found = maintenance.resolve(&program).await.unwrap();
            let lock = found.update().map(|update| update.lock_key.clone());
            let said = json!({"advisory": advisory, "lockKey": lock}).to_string();
            let said = relative(&said).replace(&root_text.to_lowercase(), "ROOT");
            let said: Value = serde_json::from_str(&said).unwrap();
            assert_eq!(said, expected[name], "{name}");
            continue;
        }
        if driver == "muse" {
            let installed = Program {
                version: Some("1.4.4-R2".to_owned()),
                ..program
            };
            let at = "1970-01-01T00:00:00.000Z";
            let note = maintenance.advise(&installed, true, at).await.to_string();
            let note: Value = serde_json::from_str(&relative(&note)).unwrap();
            assert_eq!(note, expected[name]["advisory"], "{name}");
            let found = maintenance.resolve(&installed).await.unwrap();
            let update = found.update().map_or(Value::Null, |update| {
                let variables = update.env.iter().filter_map(|(variable, value)| {
                    let (variable, value) = (variable.to_str()?, value.to_str()?);
                    let ours = variable.starts_with("MUSE_");
                    ours.then(|| (variable.to_owned(), Value::from(value)))
                });
                json!({
                    "executable": relative(&update.executable),
                    "args": update.args,
                    "lockKey": relative(&update.lock_key),
                    "variables": variables.collect::<serde_json::Map<_, _>>(),
                })
            });
            assert_eq!(update, expected[name]["update"], "{name}");
            continue;
        }
        if driver == "fx" || driver == "pi" {
            // The whole note, as it reads when the newest release is 2.0.0.
            let at = "1970-01-01T00:00:00.000Z";
            let said = maintenance.advise(&program, true, at).await.to_string();
            let said: Value = serde_json::from_str(&relative(&said)).unwrap();
            assert_eq!(said, expected[name], "{name}");
            continue;
        }
        let found = maintenance.resolve(&program).await;
        let advice = maintenance.advise(&program, true, "now").await;
        assert_eq!(
            advice["canInstallVersion"],
            !expected[name]["chosen"].is_null(),
            "{name}"
        );
        let said = found.map_or(Value::Null, |install| {
            let update = install.update().unwrap().clone();
            let chosen = talia_maintenance::targeted(&update, install.package, "1.5.0");
            let chosen = chosen.map(|chosen| {
                json!({
                    "command": relative(&chosen.command),
                    "args": chosen.args.iter().map(|arg| relative(arg)).collect::<Vec<_>>(),
                })
            });
            json!({
                "chosen": chosen,
                "command": relative(&update.command),
                "executable": relative(&update.executable),
                "args": update.args.iter().map(|arg| relative(arg)).collect::<Vec<_>>(),
                "lockKey": update.lock_key.replace(&root_text.to_lowercase(), "ROOT"),
            })
        });
        assert_eq!(said, expected[name], "{name}");
    }
}

/// Each package manager is given the package of the installed generation, and
/// mise's `opencode`, which follows releases into 2.x, is left to mise.
#[tokio::test]
async fn opencode_is_installed_from_the_package_of_its_generation() {
    let folder = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(folder.path()).unwrap();
    for program in ["tools/bun", "tools/pnpm"] {
        executable(&root.join(program), "#!/bin/sh\necho 10.4.0\n");
    }
    let maintenance = Maintenance::new(Arc::new(NoNetwork), Arc::new(ManualClock::at(0)));
    for (way, program, updated) in [
        ("bun", "home/.bun/bin/opencode", true),
        ("pnpm", "home/.local/share/pnpm/opencode", true),
        (
            "yarn",
            "home/.config/yarn/global/node_modules/.bin/opencode",
            true,
        ),
        (
            "mise",
            "home/.local/share/mise/installs/opencode/1.0.0/bin/opencode",
            false,
        ),
    ] {
        executable(&root.join(program), "#!/bin/sh\n# made up\n");
        let folder = root.join(program).parent().unwrap().to_owned();
        let path = format!("{}:{}", folder.display(), root.join("tools").display());
        let env: talia_claude_cli::options::Env = [
            ("PATH".into(), path.into()),
            ("HOME".into(), root.join("home").into()),
        ]
        .into_iter()
        .collect();
        for (version, package) in [("1.14.20", "opencode-ai"), ("2.0.20", "@opencode/cli")] {
            let found = maintenance
                .resolve(&Program {
                    driver: "opencode".to_owned(),
                    binary: "opencode".to_owned(),
                    env: env.clone(),
                    server: env.clone(),
                    home: root.join("home"),
                    version: Some(version.to_owned()),
                    downloaded: false,
                })
                .await;
            let args = found.and_then(|install| Some(install.update()?.args.clone()));
            assert_eq!(args.is_some(), updated, "{way}");
            if let Some(args) = args {
                let package = format!("{package}@latest");
                assert_eq!(args.last(), Some(&package), "{way}: {args:?}");
            }
        }
    }
}
