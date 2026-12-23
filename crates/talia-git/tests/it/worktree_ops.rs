//! The operations of the worktree cases, answered as `record.mjs` shows
//! upstream's answers.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use talia_git::{
    BranchNaming, Error, GitDriver, NewWorktree, RemoveWorktree, SubmoduleMode, WorktreeSettings,
    flatten_temporary_worktree_branch_name, format_generated_branch_name,
    is_temporary_worktree_branch, local_branch_name_from_remote_ref,
    resolve_auto_feature_branch_name, sanitize_branch_fragment, sanitize_feature_branch_name,
    temporary_worktree_branch_name,
};

/// What a case has made so far: `$WT0` names the first worktree's folder, and
/// the hashes in folder names depend on where the case runs.
pub struct Made {
    root: PathBuf,
    folders: Vec<String>,
    hashes: Vec<String>,
}

impl Made {
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_owned(),
            folders: Vec::new(),
            hashes: Vec::new(),
        }
    }

    pub fn expand(&self, value: &mut Value) {
        match value {
            Value::String(text) => *text = self.expand_text(text),
            Value::Object(map) => map.values_mut().for_each(|v| self.expand(v)),
            _ => {}
        }
    }

    pub fn expand_text(&self, text: &str) -> String {
        let mut text = text.to_owned();
        for (index, folder) in self.folders.iter().enumerate() {
            text = text.replace(&format!("$WT{index}"), folder);
        }
        text.replace("$ROOT", &self.root.to_string_lossy())
    }

    /// Replaces where the case ran in an answer.
    pub fn normalize(&self, answer: &str) -> String {
        let mut text = answer.replace(&*self.root.to_string_lossy(), "$ROOT");
        for hash in &self.hashes {
            text = text.replace(&format!("-{hash}"), "-<hash>");
        }
        text
    }

    /// The hash upstream puts in the folder name of `branch`.
    fn expect_hash(&mut self, branch: &str) {
        let identity = format!("{}\0{branch}", self.root.join("repo/.git").display());
        let digest = Sha256::digest(identity.as_bytes());
        self.hashes
            .push(digest.iter().take(8).map(|b| format!("{b:02x}")).collect());
    }
}

fn names(input: &Value) -> Vec<&str> {
    input["names"]
        .as_array()
        .unwrap()
        .iter()
        .map(|name| name.as_str().unwrap())
        .collect()
}

fn naming(input: &Value) -> Value {
    let names = names(input);
    let existing: Vec<String> = [
        "feature/update",
        "Feature/Fix-The-Login-Bug",
        "feature/x",
        "fix/the-login/bug/more",
    ]
    .map(str::to_owned)
    .into();
    let each = |f: &dyn Fn(&str) -> Value| Value::Array(names.iter().map(|n| f(n)).collect());
    json!({
        "sanitized": each(&|n| json!(sanitize_branch_fragment(n))),
        "semantic": each(&|n| json!(format_generated_branch_name(n, BranchNaming::Semantic))),
        "prefixed": each(&|n| json!(format_generated_branch_name(
            "Fix it",
            BranchNaming::Static { prefix: n }
        ))),
        "custom": each(&|n| json!(format_generated_branch_name(n, BranchNaming::Custom))),
        "feature": each(&|n| json!(sanitize_feature_branch_name(n))),
        "autoFeature": each(&|n| json!(resolve_auto_feature_branch_name(&existing, Some(n)))),
        "localFromRemote": each(&|n| json!(local_branch_name_from_remote_ref(n, None))),
        "localFromOrigin": each(&|n| json!(local_branch_name_from_remote_ref(n, Some("origin")))),
        "temporary": each(&|n| json!(is_temporary_worktree_branch(n))),
        "flattened": each(&|n| json!(flatten_temporary_worktree_branch_name(n))),
        "built": each(&|n| json!(temporary_worktree_branch_name(n))),
    })
}

/// `None` when `op` is not a worktree operation.
pub async fn answer(
    git: &GitDriver,
    made: &mut Made,
    cwd: &Path,
    op: &str,
    input: &Value,
) -> Option<Result<Value, Error>> {
    const OPERATIONS: [&str; 10] = [
        "createWorktree",
        "removeWorktree",
        "pruneWorktrees",
        "deleteLocalBranch",
        "renameBranch",
        "listWorktreePaths",
        "resolveWorktreeBaseRemote",
        "fetchWorktreeBaseCommit",
        "resolveRemoteTrackingCommit",
        "naming",
    ];
    if !OPERATIONS.contains(&op) {
        return None;
    }
    Some(run(git, made, cwd, op, input).await)
}

async fn run(
    git: &GitDriver,
    made: &mut Made,
    cwd: &Path,
    op: &str,
    input: &Value,
) -> Result<Value, Error> {
    let text = |key: &str| input.get(key).and_then(Value::as_str).map(str::to_owned);
    let target = |key: &str| text(key).unwrap();
    let flag = |key: &str| input[key] == true;
    Ok(match op {
        "createWorktree" => {
            let request = NewWorktree {
                cwd: cwd.to_owned(),
                ref_name: target("refName"),
                new_ref_name: text("newRefName"),
                base_ref_name: text("baseRefName"),
                path: text("path"),
            };
            made.expect_hash(request.new_ref_name.as_deref().unwrap_or(&request.ref_name));
            let options = &input["options"];
            let settings = WorktreeSettings {
                default_directory: made.root.join("t3/worktrees"),
                directory: options["worktreesDirectory"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                home: made.root.join("home"),
                submodules: options["submodules"]
                    .as_str()
                    .and_then(SubmoduleMode::from_wire),
                refresh_index_before_returning: false,
                checkout_cache: None,
            };
            let worktree = git.create_worktree(&request, &settings, None).await?;
            made.folders.push(worktree.path.clone());
            json!({ "path": worktree.path, "refName": worktree.ref_name })
        }
        "removeWorktree" => {
            let request = RemoveWorktree {
                cwd: cwd.to_owned(),
                path: target("path").into(),
                force: flag("force"),
                allow_untracked: flag("allowUntracked"),
            };
            git.remove_worktree(&request).await?;
            Value::Null
        }
        "pruneWorktrees" => {
            git.prune_worktrees(cwd).await?;
            Value::Null
        }
        "deleteLocalBranch" => {
            git.delete_local_branch(cwd, &target("refName"), flag("force"))
                .await?;
            Value::Null
        }
        "renameBranch" => json!(
            git.rename_branch(
                cwd,
                &target("oldBranch"),
                &target("newBranch"),
                flag("exactName")
            )
            .await?
        ),
        "listWorktreePaths" => json!(git.list_worktree_paths(cwd).await?),
        "resolveWorktreeBaseRemote" => git
            .resolve_worktree_base_remote(cwd, &target("refName"))
            .await?
            .map_or(
                Value::Null,
                |found| json!({ "remote": found.remote, "branch": found.branch }),
            ),
        "fetchWorktreeBaseCommit" => git
            .fetch_worktree_base_commit(cwd, &target("refName"), None)
            .await?
            .map_or(Value::Null, |found| {
                json!({
                    "commitSha": found.commit_sha,
                    "remoteRefName": found.remote_ref_name,
                })
            }),
        "resolveRemoteTrackingCommit" => {
            let found = git
                .resolve_remote_tracking_commit(
                    cwd,
                    &target("refName"),
                    &target("fallbackRemoteName"),
                )
                .await?;
            json!({
                "commitSha": found.commit_sha,
                "remoteRefName": found.remote_ref_name,
            })
        }
        "naming" => naming(input),
        other => panic!("unknown op {other}"),
    })
}
