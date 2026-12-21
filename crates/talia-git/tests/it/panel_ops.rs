//! The operations of the git panel cases, answered as `record.mjs` shows
//! upstream's answers.

use std::path::Path;

use serde_json::{Value, json};
use talia_git::{Error, GitDriver, LocalStatusOptions, RemoteStatusOptions};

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
        "listRefs" => {
            let mut input = input.clone();
            input["cwd"] = json!(cwd);
            let input = serde_json::from_value(input).unwrap();
            git.list_refs(&input).await.map(|refs| json!(refs))
        }
        "refSnapshot" => git
            .ref_snapshot(cwd, None)
            .await
            .map(|found| json!(found.map(|refs| without_remote_heads(&refs)))),
        _ => return None,
    })
}
