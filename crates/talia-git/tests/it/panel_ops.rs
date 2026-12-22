//! The operations of the git panel cases, answered as `record.mjs` shows
//! upstream's answers.

use std::path::Path;

use serde_json::{Value, json};
use talia_git::{Error, GitDriver, LocalStatusOptions, RemoteStatusOptions};

use crate::support::{driver, env};

fn flag(input: &Value, key: &str, default: bool) -> bool {
    input["options"][key].as_bool().unwrap_or(default)
}

fn local_options(input: &Value) -> LocalStatusOptions {
    LocalStatusOptions {
        include_divergence: flag(input, "includeDivergence", true),
        include_numstat: flag(input, "includeNumstat", true),
        include_branch_changes: flag(input, "includeBranchChanges", false),
    }
}

/// The wire input of a step that runs in `cwd`.
fn decoded<T: serde::de::DeserializeOwned>(cwd: &Path, input: &Value) -> T {
    let mut input = input.clone();
    input["cwd"] = json!(cwd);
    serde_json::from_value(input).unwrap()
}

/// Only newer git makes a remote's HEAD on fetch.
fn without_remote_heads(refs: &str) -> String {
    refs.split_inclusive('\n')
        .filter(|line| {
            let name = line.trim_end().split(' ').nth(1).unwrap_or_default();
            !(name.starts_with("refs/remotes/") && name.ends_with("/HEAD"))
        })
        .collect()
}

/// `None` when `op` is not one of the panel's.
pub async fn answer(
    git: &GitDriver,
    cwd: &Path,
    op: &str,
    input: &Value,
) -> Option<Result<Value, Error>> {
    Some(match op {
        "statusDetailsLocal" => git
            .status_details_local(cwd, local_options(input))
            .await
            .map(|details| json!(details)),
        "statusDetails" => git
            .status_details(cwd, local_options(input))
            .await
            .map(|details| json!(details)),
        "statusDetailsRemote" => git
            .status_details_remote(
                cwd,
                RemoteStatusOptions {
                    refresh_upstream: flag(input, "refreshUpstream", true),
                    include_ahead_of_default: flag(input, "includeAheadOfDefault", true),
                    require_divergence: false,
                },
            )
            .await
            .map(|details| json!(details)),
        "listRefs" => git
            .list_refs(&decoded(cwd, input))
            .await
            .map(|refs| json!(refs)),
        "switchRef" => git
            .switch_ref(&decoded(cwd, input))
            .await
            .map(|switched| json!(switched)),
        "createRef" => git
            .create_ref(&decoded(cwd, input))
            .await
            .map(|created| json!(created)),
        "listLocalBranchNames" => git
            .list_local_branch_names(cwd)
            .await
            .map(|names| json!(names)),
        "refSnapshot" => git
            .ref_snapshot(cwd, None)
            .await
            .map(|found| json!(found.map(|refs| without_remote_heads(&refs)))),
        _ => return None,
    })
}

#[tokio::test]
async fn hooks_off_turns_off_the_configured_ones_too() {
    let dir = tempfile::tempdir().unwrap();
    let driver = driver(env(dir.path()));
    let repo = dir.path();
    let git = async |driver: &talia_git::GitDriver, args: &[&str]| {
        let mut invoke = talia_git::Invoke::new("test", repo, args.iter().copied());
        invoke.allow_non_zero_exit = true;
        driver.run(invoke).await.unwrap().stdout.trim().to_owned()
    };
    git(&driver, &["init", "-q"]).await;
    git(&driver, &["config", "hook.check.command", "true"]).await;
    git(
        &driver,
        &["config", "--add", "hook.check.event", "pre-push"],
    )
    .await;
    git(&driver, &["config", "hook.lint.command", "true"]).await;
    git(&driver, &["config", "hook.lint.event", "pre-commit"]).await;
    git(&driver, &["config", "hook.pre-push.enabled", "true"]).await;

    let hooks = driver.configured_hooks(repo).await.unwrap();
    let hooks: Vec<_> = hooks
        .iter()
        .map(|hook| (hook.name.as_str(), !hook.push_events.is_empty()))
        .collect();
    assert_eq!(hooks, [("check", true), ("lint", false)]);

    let off = driver.without_hooks_of(repo).await.unwrap();
    for name in ["check", "lint"] {
        let key = format!("hook.{name}.enabled");
        assert_eq!(git(&off, &["config", "--get", &key]).await, "false");
    }
    let path = git(&off, &["config", "--get", "core.hooksPath"]).await;
    assert_eq!(path, "/dev/null");
}
