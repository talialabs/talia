//! "Add project" from GitLab, Forgejo, Bitbucket and Azure DevOps against what
//! upstream's server answered and asked with the same scripted tools on its
//! `PATH` (`record.sh lookup`).

use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_pull_requests::Repositories;
use talia_pull_requests::github::HostSettings;

use crate::branch::{git, git_driver};
use crate::fake::{Answer, Fake};

struct Settings(Value);

impl HostSettings for Settings {
    fn github(&self) -> (Value, Value) {
        (Value::Null, Value::Null)
    }

    fn bitbucket(&self) -> (Value, Value) {
        let bitbucket = self.0["sourceControlHosts"]["bitbucket"].clone();
        (bitbucket, Value::Null)
    }
}

/// What of a tool's log is compared: upstream asks `gt` for its accounts and
/// their SSH names more often than it needs to.
fn about<'a>(tool: &str, lines: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut kept: Vec<String> = lines
        .filter(|line| {
            let starts = |with: &[&str]| with.iter().any(|with| line.starts_with(with));
            match tool {
                "glab" => starts(&["api "]),
                "gt" => starts(&["api ", "config get default_host"]),
                "fj" => starts(&["version", "--host"]),
                _ => starts(&["repos ", "devops "]),
            }
        })
        // Upstream empties the token for a host that is named, set or not.
        .map(|line| line.replace("GITLAB_TOKEN=unset", "GITLAB_TOKEN="))
        .collect();
    kept.sort();
    kept.dedup();
    kept
}

fn asked(bin: &Path, tool: &str) -> Vec<String> {
    let log = std::fs::read_to_string(bin.join(format!("{tool}.asked"))).unwrap_or_default();
    about(tool, log.lines())
}

#[tokio::test]
async fn a_repository_is_looked_up_on_every_forge_as_upstream_does() -> anyhow::Result<()> {
    let recorded: Vec<Value> =
        serde_json::from_str(include_str!("../upstream/expected/lookup.json"))?;
    let fake = Fake::start().await?;
    for case in recorded {
        let name = case["name"].as_str().unwrap();
        let folder = tempfile::tempdir()?;
        let [home, bin, cwd] = ["home", "bin", "cwd"].map(|name| folder.path().join(name));
        for folder in [&home, &bin, &cwd] {
            std::fs::create_dir(folder)?;
        }
        git(&cwd, &["init", "-q"]);
        if let Some(remote) = case["remote"].as_str() {
            git(&cwd, &["remote", "add", "origin", remote]);
        }
        for (file, content) in case["files"].as_object().into_iter().flatten() {
            let file = home.join(file);
            std::fs::create_dir_all(file.parent().unwrap())?;
            std::fs::write(file, content.as_str().unwrap())?;
        }
        for (tool, text) in case["tools"].as_object().unwrap() {
            let file = bin.join(tool);
            std::fs::write(&file, text.as_str().unwrap())?;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755))?;
        }
        // The tools of the case and no others of this machine.
        let text = |path: &Path| path.to_string_lossy().into_owned();
        let mut env = HashMap::from([
            ("PATH".to_owned(), text(&bin)),
            ("HOME".to_owned(), text(&home)),
            (
                "T3CODE_BITBUCKET_API_BASE_URL".to_owned(),
                format!("{}/2.0", fake.base),
            ),
        ]);
        for (variable, value) in case["env"].as_object().into_iter().flatten() {
            env.insert(variable.clone(), value.as_str().unwrap().to_owned());
        }
        if let Some([status, body]) = case["api"].as_array().map(Vec::as_slice) {
            fake.server.drop_queued();
            fake.server.queue(Answer {
                status: u16::try_from(status.as_u64().unwrap())?,
                headers: Vec::new(),
                body: body.as_str().unwrap().to_owned(),
            });
        }
        let repositories = Repositories::new(
            git_driver(&home),
            fake.github(),
            home.clone(),
            cwd.clone(),
            None,
        )
        .with_hosts(env, Arc::new(Settings(case["settings"].clone())));

        let mut input = case["input"].clone();
        let answer = if case["method"] == "clone" {
            input["destinationPath"] = json!(text(&cwd.join("made")));
            repositories.clone_repository(&input).await
        } else {
            input["cwd"] = json!(text(&cwd));
            repositories.lookup(&input).await
        };
        let answer = match answer {
            Ok(done) => json!({ "ok": done }),
            Err(error) => json!({ "error": error }),
        };
        assert_eq!(answer, case["answer"], "{name}");
        for tool in ["glab", "gt", "fj", "az"] {
            let theirs = case["asked"][tool].as_array().into_iter().flatten();
            let theirs = about(tool, theirs.filter_map(Value::as_str));
            assert_eq!(asked(&bin, tool), theirs, "{name}: {tool}");
        }
        let sent: Vec<Value> = fake
            .server
            .take_seen()
            .iter()
            .map(|seen| {
                let path = seen.path.strip_prefix("/2.0").unwrap_or(&seen.path);
                let authorization = seen.header("authorization");
                json!({ "method": seen.method, "path": path, "authorization": authorization })
            })
            .collect();
        assert_eq!(json!(sent), case["sent"], "{name}");
    }
    Ok(())
}
