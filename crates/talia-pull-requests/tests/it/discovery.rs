//! `server.discoverSourceControl` against what upstream's server answered with
//! the same scripted tools on its `PATH` (`record.sh discovery`).

use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_contracts_rpc::SourceControlDiscoveryResult;
use talia_pull_requests::Discovery;
use talia_pull_requests::github::HostSettings;

use crate::fake::{Answer, Fake};

struct Settings(Value);

impl HostSettings for Settings {
    fn github(&self) -> (Value, Value) {
        let github = self.0["sourceControlHosts"]["github"].clone();
        (github, self.0["secretProviders"].clone())
    }
}

fn tool(folder: &Path, name: &str, text: &str) -> anyhow::Result<()> {
    let file = folder.join(name);
    std::fs::write(&file, text)?;
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

/// The tools of `folder` and the system's, which hold none of them but git.
fn environment(folder: &Path, extra: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
    let mut path = folder.as_os_str().to_owned();
    path.push(":/usr/bin:/bin");
    let mut env = vec![
        ("PATH".into(), path),
        ("HOME".into(), folder.as_os_str().to_owned()),
    ];
    env.extend(extra.iter().map(|(k, v)| (k.into(), v.into())));
    env
}

#[tokio::test]
async fn the_tools_and_their_logins_are_listed_as_upstream_lists_them() -> anyhow::Result<()> {
    let recorded: Vec<Value> =
        serde_json::from_str(include_str!("../upstream/expected/discovery.json"))?;
    let fake = Fake::start().await?;
    for case in recorded {
        let name = case["name"].as_str().unwrap();
        let folder = tempfile::tempdir()?;
        for (tool_name, text) in case["tools"].as_object().unwrap() {
            tool(folder.path(), tool_name, text.as_str().unwrap())?;
        }
        let discovery = Discovery::new(
            fake.github(),
            Arc::new(Settings(case["settings"].clone())),
            environment(folder.path(), &[]),
            folder.path().to_owned(),
            Arc::new(fake.clock.clone()),
        );
        let ours = discovery.discover().await;
        serde_json::from_value::<SourceControlDiscoveryResult>(ours.clone())?;
        let theirs = case["answer"]
            .to_string()
            .replace("{cwd}", &folder.path().to_string_lossy());
        let theirs: Value = serde_json::from_str(&theirs)?;
        for list in ["versionControlSystems", "sourceControlProviders"] {
            let ours = ours[list].as_array().unwrap();
            let theirs = theirs[list].as_array().unwrap();
            assert_eq!(ours.len(), theirs.len(), "{name}: {list}");
            for (ours, theirs) in ours.iter().zip(theirs) {
                assert_eq!(ours, theirs, "{name}: {}", theirs["kind"]);
            }
        }
    }
    assert!(fake.server.seen().is_empty(), "nothing was asked of GitHub");
    Ok(())
}

#[tokio::test]
async fn a_token_in_the_environment_stands_before_the_gh_login() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let folder = tempfile::tempdir()?;
    let answers = [
        (
            Answer::ok(&json!({ "login": "octo" })),
            "authenticated",
            "Using GH_TOKEN from the server environment; it overrides the account chosen in Settings.",
        ),
        (
            Answer {
                status: 401,
                headers: Vec::new(),
                body: json!({ "message": "Bad credentials" }).to_string(),
            },
            "unauthenticated",
            "GitHub refused the token in GH_TOKEN. Replace it, or unset it to use `gh auth login`.",
        ),
        (
            Answer {
                status: 502,
                headers: Vec::new(),
                body: String::new(),
            },
            "unknown",
            "Could not check the token in GH_TOKEN: ",
        ),
    ];
    for (answer, status, detail) in answers {
        let discovery = Discovery::new(
            fake.github_with_env(environment(folder.path(), &[("GH_TOKEN", "test-token")])),
            Arc::new(Settings(Value::Null)),
            environment(folder.path(), &[("GH_TOKEN", "test-token")]),
            folder.path().to_owned(),
            Arc::new(fake.clock.clone()),
        );
        fake.server.queue(answer);
        let listed = discovery.discover().await;
        let github = &listed["sourceControlProviders"][0];
        assert_eq!(github["status"], "available");
        assert_eq!(github["auth"]["status"], status);
        let said = github["auth"]["detail"]["value"].as_str().unwrap();
        assert!(said.starts_with(detail), "{said}");
        let seen = fake.server.take_seen();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].path, "/user");
    }
    Ok(())
}
