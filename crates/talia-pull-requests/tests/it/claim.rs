//! The forge and the web address of a repository whose remote does not say
//! them, against what upstream's server answered with the same scripted tools on
//! its `PATH` (`record.sh claim`).

use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_contracts::RepositoryIdentity;
use talia_pull_requests::Claims;
use talia_pull_requests::github::{Endpoints, GhProcess, GitHub, GitHubConfig, HostSettings};

use crate::fake::Fake;

struct Settings(Value);

impl HostSettings for Settings {
    fn github(&self) -> (Value, Value) {
        let github = self.0["sourceControlHosts"]["github"].clone();
        (github, Value::Null)
    }
}

#[tokio::test]
async fn a_host_is_claimed_by_the_login_that_upstream_takes_it_from() -> anyhow::Result<()> {
    let recorded: Vec<Value> =
        serde_json::from_str(include_str!("../upstream/expected/claim.json"))?;
    let fake = Fake::start().await?;
    for case in recorded {
        let name = case["name"].as_str().unwrap();
        let folder = tempfile::tempdir()?;
        for (tool, text) in case["tools"].as_object().unwrap() {
            let file = folder.path().join(tool);
            std::fs::write(&file, text.as_str().unwrap())?;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755))?;
        }
        // The tools of the case and no others of this machine.
        let environment: Vec<(OsString, OsString)> = vec![
            ("PATH".into(), folder.path().into()),
            ("HOME".into(), folder.path().into()),
        ];
        let base = fake.base.clone();
        let github = GitHub::new(GitHubConfig {
            gh: GhProcess {
                program: folder.path().join("gh").into(),
                env: environment.clone(),
                cwd: folder.path().to_owned(),
            },
            clock: Arc::new(fake.clock.clone()),
            settings: Arc::new(Settings(case["settings"].clone())),
            endpoints: Arc::new(move |_| Endpoints {
                rest: base.clone(),
                graphql: base.clone(),
            }),
        });
        let claims = Claims::new(environment, Arc::new(fake.clock.clone()), github);
        let remote = case["remote"].as_str().unwrap();
        let found = talia_vcs::recognize_remote(remote).expect("a remote with a host");
        let identity: RepositoryIdentity = serde_json::from_value(json!({
            "canonicalKey": "any",
            "locator": { "source": "git-remote", "remoteName": "origin", "remoteUrl": remote },
            "rootPath": folder.path(),
            "provider": found.kind,
        }))?;
        let refined = claims.refine(identity).await;
        let answer = json!({ "provider": refined.provider, "webUrl": refined.web_url });
        assert_eq!(answer, case["answer"], "{name}");
    }
    assert!(fake.server.seen().is_empty(), "nothing was asked of GitHub");
    Ok(())
}
