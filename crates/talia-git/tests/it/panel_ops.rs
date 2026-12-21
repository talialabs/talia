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
        _ => return None,
    })
}
