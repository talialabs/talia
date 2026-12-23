//! Whose token an agent is handed, against the answers recorded by
//! `tests/upstream/agent_env.mjs`: the same made-up checkouts, settings and
//! logins, with a `gh` of our own.

use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_git::{GitDriver, GitSettings};
use talia_prims::{ManualClock, SeededRandom, UuidSource, Uuids};
use talia_pull_requests::AgentLogins;
use talia_pull_requests::github::{
    GhProcess, GitHub, GitHubConfig, HostSettings, decoded_settings,
};

use crate::fake::NOW;

/// `gh auth token` and `gh config get user` over the files beside it.
const GH: &str = r#"#!/bin/sh
here=$(dirname "$0")
case "$1 $2" in
  "auth token")
    login=$6
    [ -n "$login" ] || login=$(cat "$here/$4/active" 2>/dev/null)
    cat "$here/$4/accounts/$login" 2>/dev/null || exit 1 ;;
  "config get") cat "$here/$5/active" 2>/dev/null || exit 1 ;;
  *) exit 1 ;;
esac
"#;

struct Settings(Value);

impl HostSettings for Settings {
    fn github(&self) -> (Value, Value) {
        (decoded_settings(&self.0), Value::Null)
    }
}

fn git(cwd: &Path, args: &[&str]) {
    let done = std::process::Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(done.status.success(), "git {args:?}");
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap()
}

/// The token `case` hands out.
async fn handed(case: &Value) -> Option<String> {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    let bin = dir.path().join("bin");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    git(&repo, &["init", "--quiet"]);
    for remote in case["remotes"].as_array().unwrap() {
        git(
            &repo,
            &["remote", "add", text(&remote[0]), text(&remote[1])],
        );
    }
    for mark in case["marks"].as_array().unwrap() {
        let key = format!("remote.{}.gh-resolved", text(&mark[0]));
        git(&repo, &["config", &key, text(&mark[1])]);
    }
    for (host, state) in case["gh"].as_object().into_iter().flatten() {
        let accounts = bin.join(host).join("accounts");
        std::fs::create_dir_all(&accounts).unwrap();
        for (login, token) in state["accounts"].as_object().unwrap() {
            std::fs::write(accounts.join(login), format!("{}\n", text(token))).unwrap();
        }
        std::fs::write(bin.join(host).join("active"), text(&state["active"])).unwrap();
    }
    let program = bin.join("gh");
    // `null` stands for a machine without `gh`.
    if !case["gh"].is_null() {
        std::fs::write(&program, GH).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let mut env: Vec<(OsString, OsString)> = vec![
        ("PATH".into(), std::env::var_os("PATH").unwrap_or_default()),
        ("HOME".into(), dir.path().into()),
        (
            "DBUS_SESSION_BUS_ADDRESS".into(),
            "unix:path=/nowhere".into(),
        ),
    ];
    for (name, value) in case["env"].as_object().unwrap() {
        env.push((name.into(), text(value).into()));
    }
    let clock = Arc::new(ManualClock::at(NOW));
    let github = GitHub::new(GitHubConfig {
        gh: GhProcess {
            program: program.into(),
            env: env.clone(),
            cwd: dir.path().into(),
        },
        clock: clock.clone(),
        settings: Arc::new(Settings(case["settings"].clone())),
        endpoints: Arc::new(talia_pull_requests::github::api_endpoints),
    });
    let random = Arc::new(SeededRandom::from_number(1));
    let uuids: Arc<dyn UuidSource> = Arc::new(Uuids::new(random, clock.clone()));
    let git = GitDriver::new(GitSettings::new(env.into_iter().collect()), uuids).with_clock(clock);
    let token = AgentLogins::new(git, github).token_for(&repo).await;
    // The token is a secret to whatever prints it.
    assert!(!format!("{token:?}").contains("-token"));
    token.map(|token| token.reveal().to_owned())
}

#[tokio::test]
async fn the_token_handed_to_an_agent_is_the_one_upstream_hands() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../upstream/expected/agent_env.json")).unwrap();
    assert!(cases.len() > 20);
    let mut ours = Vec::new();
    let mut theirs = Vec::new();
    for case in &cases {
        ours.push(json!([case["name"], handed(case).await]));
        theirs.push(json!([case["name"], case["token"]]));
    }
    assert_eq!(ours, theirs);
}
