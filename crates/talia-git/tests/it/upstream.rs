//! talia-git against upstream's own driver: the cases of
//! `tests/upstream/cases.json`, run here and compared with what upstream
//! answered (`tests/upstream/expected`, written by `record.sh`).

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use talia_git::{
    Capture, CheckpointDiff, DiffFormat, Env, Error, GitDriver, PushHooks, Restore, checkpoint_ref,
    collapse_binary_format_patches, is_git_import, parse_numstat,
};

use crate::panel_ops;
use crate::support::{driver, env};
use crate::worktree_ops::{self, Made};

fn upstream_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/upstream")
}

fn read_json(path: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn lines(value: &Value) -> Vec<&str> {
    value
        .as_array()
        .map(|lines| lines.iter().map(|l| l.as_str().unwrap()).collect())
        .unwrap_or_default()
}

pub(crate) fn sh(env: &Env, cwd: &Path, script: &str) -> String {
    // The scripts are a Linux machine's: its `sh` is dash, and its `sed` and
    // `touch` are GNU's.
    let (shell, script) = if cfg!(target_os = "macos") {
        let script = script
            .replace("sed -i ", "sed -i '' ")
            .replace("touch -d @1700000000 ", "touch -d 2023-11-14T22:13:20Z ")
            .replace("touch -d '2001-01-01' ", "touch -d 2001-01-01T00:00:00Z ");
        ("/bin/dash", script)
    } else {
        ("sh", script.to_owned())
    };
    let output = Command::new(shell)
        .args(["-c", &script])
        .current_dir(cwd)
        .env_clear()
        .envs(env)
        .output()
        .unwrap();
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// GNU's `sha256sum` writes a name that holds a backslash otherwise than a
/// Mac's does, so a snapshot's line of that file is left out there.
fn without_escaped_sum(answer: &mut Value) {
    if let Some(said) = answer["ok"].as_str() {
        let kept = said.lines().filter(|line| !line.contains("  ./back\\"));
        answer["ok"] = Value::from(kept.collect::<Vec<_>>().join("\n"));
    }
}

fn text(input: &Value, key: &str) -> Option<String> {
    input.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn list(input: &Value, key: &str) -> Vec<String> {
    input
        .get(key)
        .map(|v| lines(v).into_iter().map(str::to_owned).collect())
        .unwrap_or_default()
}

fn sha256(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The lines the digest of the push hooks is taken over, found by putting
/// together what was found and checked against the digest itself, as
/// `record.mjs` does for upstream's; `None` when nothing put together that way
/// gives it.
fn hook_parts(found: &PushHooks) -> Option<Vec<String>> {
    fn find(
        digest: &str,
        parts: Vec<String>,
        commands: &[(String, String)],
    ) -> Option<Vec<String>> {
        let Some(((name, command), rest)) = commands.split_first() else {
            return (sha256(parts.join("\n").as_bytes()) == digest).then_some(parts);
        };
        let events = [
            "pre-push",
            "reference-transaction",
            "pre-push,reference-transaction",
        ];
        events.iter().find_map(|at| {
            let mut parts = parts.clone();
            parts.push(format!("hook\0{name}\0{command}\0{at}"));
            find(digest, parts, rest)
        })
    }
    let files = found.files.iter();
    let files = files.map(|file| format!("{file}\0{}", sha256(&std::fs::read(file).unwrap())));
    find(&found.digest, files.collect(), &found.commands)
}

fn diff_of(cwd: &Path, input: &Value) -> CheckpointDiff {
    CheckpointDiff {
        cwd: cwd.to_owned(),
        from_ref: text(input, "fromCheckpointRef").unwrap(),
        to_ref: text(input, "toCheckpointRef").unwrap(),
        fallback_from_to_head: input["fallbackFromToHead"] == true,
        ignore_whitespace: input["ignoreWhitespace"] == true,
        format: if input["format"] == "numstat" {
            DiffFormat::Numstat
        } else {
            DiffFormat::Patch
        },
        max_output_bytes: input["maxOutputBytes"]
            .as_u64()
            .map(|n| usize::try_from(n).unwrap()),
        file_paths: input.get("filePaths").map(|_| list(input, "filePaths")),
        exclude_paths: list(input, "excludePaths"),
        range: None,
    }
}

async fn answer(
    git: &GitDriver,
    env: &Env,
    cwd: &Path,
    op: &str,
    input: &Value,
) -> Result<Value, Error> {
    let target = |key: &str| text(input, key).unwrap();
    Ok(match op {
        "snapshot" | "worktreeSnapshot" => {
            let name = if op == "snapshot" {
                "snapshot.sh"
            } else {
                "worktree-snapshot.sh"
            };
            let script = std::fs::read_to_string(upstream_dir().join(name)).unwrap();
            json!(sh(env, cwd, &script))
        }
        "detectRepository" => match git.detect_repository(cwd).await? {
            None => Value::Null,
            Some(found) => json!({
                "rootPath": found.root_path,
                "metadataPath": found.metadata_path,
            }),
        },
        "pushHooks" => match git.push_hooks(cwd).await? {
            None => Value::Null,
            Some(found) => json!({
                "files": found.files,
                "commands": found.commands.iter()
                    .map(|(name, command)| json!({ "name": name, "command": command }))
                    .collect::<Vec<_>>(),
                "parts": hook_parts(&found),
            }),
        },
        "initRepository" => {
            git.init_repository(cwd).await?;
            Value::Null
        }
        "listWorkspaceFiles" => {
            let files = git.list_workspace_files(cwd).await?;
            json!({ "paths": files.paths, "truncated": files.truncated })
        }
        "listRemotes" => Value::Array(
            git.list_remotes(cwd)
                .await?
                .into_iter()
                .map(|r| {
                    json!({
                        "name": r.name,
                        "url": r.url,
                        "pushUrl": r.push_url,
                        "isPrimary": r.is_primary,
                    })
                })
                .collect(),
        ),
        "filterIgnoredPaths" => json!(git.filter_ignored_paths(cwd, &list(input, "paths")).await?),
        "prepareCheckpoint" => {
            git.prepare_checkpoint(cwd).await;
            Value::Null
        }
        "captureCheckpoint" => {
            let capture = Capture {
                cwd: cwd.to_owned(),
                checkpoint_ref: target("checkpointRef"),
                previous_checkpoint_ref: text(input, "previousCheckpointRef"),
                turn_start_ref: text(input, "turnStartRef"),
                exclude_paths: list(input, "excludePaths"),
            };
            match git.capture_checkpoint(&capture).await? {
                None => Value::Null,
                Some(range) => json!({
                    "from": range.from,
                    "to": range.to,
                    "fromCapturedAt": range.from_captured_at,
                    "startHead": range.start_head,
                    "endHead": range.end_head,
                    "unchanged": range.unchanged,
                }),
            }
        }
        "restoreCheckpoint" => json!(
            git.restore_checkpoint(&Restore {
                cwd: cwd.to_owned(),
                checkpoint_ref: target("checkpointRef"),
                fallback_to_head: input["fallbackToHead"] == true,
                exclude_paths: list(input, "excludePaths"),
                ..Restore::default()
            })
            .await?
            .is_some()
        ),
        "diffCheckpoints" => json!(git.diff_checkpoints(&diff_of(cwd, input)).await?),
        "patch" => json!(collapse_binary_format_patches(
            &git.diff_checkpoints(&diff_of(cwd, input)).await?
        )),
        "captureHeadCheckpoint" => {
            git.capture_head_checkpoint(cwd, &target("checkpointRef"), &target("head"), None)
                .await?;
            Value::Null
        }
        "hasCheckpointRef" => {
            json!(
                git.has_checkpoint_ref(cwd, &target("checkpointRef"))
                    .await?
            )
        }
        "copyCheckpointRef" => json!(
            git.copy_checkpoint_ref(
                cwd,
                &target("fromCheckpointRef"),
                &target("toCheckpointRef")
            )
            .await?
        ),
        "deleteCheckpointRefs" => {
            git.delete_checkpoint_refs(cwd, &list(input, "checkpointRefs"))
                .await?;
            Value::Null
        }
        "resolveCleanHead" => json!(git.resolve_clean_head(cwd).await?),
        "listAuthoredPaths" => {
            let paths = git
                .list_authored_paths(
                    cwd,
                    &target("fromCheckpointRef"),
                    &target("toCheckpointRef"),
                    None,
                )
                .await?;
            json!(paths.map(|paths| {
                let mut paths: Vec<String> = paths.into_iter().collect();
                paths.sort_by_key(|p| p.encode_utf16().collect::<Vec<_>>());
                paths
            }))
        }
        "turnFiles" => {
            let mut diff = diff_of(cwd, input);
            diff.format = DiffFormat::Numstat;
            let numstat = git.diff_checkpoints(&diff).await?;
            let authored = git
                .list_authored_paths(cwd, &diff.from_ref, &diff.to_ref, None)
                .await?;
            Value::Array(
                parse_numstat(&numstat)
                    .into_iter()
                    .filter(|file| !is_git_import(file, authored.as_ref()))
                    .map(|file| {
                        let mut value = json!({
                            "path": file.path,
                            "additions": file.additions,
                            "deletions": file.deletions,
                        });
                        if let Some(previous) = file.previous_path {
                            value["previousPath"] = json!(previous);
                        }
                        value
                    })
                    .collect(),
            )
        }
        "checkpointRef" => json!(checkpoint_ref(
            &target("scopeId"),
            input["ordinalWithinScope"].as_u64().unwrap()
        )),
        other => panic!("unknown op {other}"),
    })
}

async fn run_case(name: &str) {
    let cases = read_json(&upstream_dir().join("cases.json"));
    let case = cases["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["name"] == name)
        .unwrap();
    let expected = read_json(&upstream_dir().join(format!("expected/{name}.json")));

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    std::fs::create_dir(root.join("home")).unwrap();
    std::fs::create_dir(root.join("repo")).unwrap();
    std::fs::write(
        root.join("home/.gitconfig"),
        lines(&cases["gitconfig"]).join("\n") + "\n",
    )
    .unwrap();
    let env = env(&root.join("home"));
    let shell = |made: &Made, cwd: &Path, script: &Value| {
        let script = made.expand_text(&lines(script).join("\n"));
        sh(&env, cwd, &format!("set -e\n{script}"))
    };
    let mut made = Made::new(&root);
    if !lines(&case["setup"]).is_empty() {
        shell(&made, &root.join("repo"), &case["setup"]);
    }

    let git = driver(env.clone());
    let default_cwd = case["cwd"].as_str().unwrap_or("repo");
    let mut answers = expected.as_array().unwrap().iter();
    for (number, step) in case["steps"].as_array().unwrap().iter().enumerate() {
        let cwd = root.join(step["cwd"].as_str().unwrap_or(default_cwd));
        if step.get("sh").is_some() {
            shell(&made, &cwd, &step["sh"]);
            continue;
        }
        let op = step["op"].as_str().unwrap();
        let mut input = step["input"].clone();
        if let Some(map) = input.as_object_mut() {
            for value in map.values_mut() {
                if value == "$HEAD" {
                    *value = json!(sh(&env, &cwd, "git rev-parse HEAD").trim());
                }
            }
        }
        made.expand(&mut input);
        let answered = if let Some(answered) = panel_ops::answer(&git, &cwd, op, &input).await {
            answered
        } else if let Some(answered) = worktree_ops::answer(&git, &mut made, &cwd, op, &input).await
        {
            answered
        } else {
            answer(&git, &env, &cwd, op, &input).await
        };
        let actual = match answered {
            Ok(value) => json!({ "op": op, "ok": value }),
            Err(error) => json!({
                "op": op,
                "error": { "tag": error.tag(), "message": error.to_string() },
            }),
        };
        let mut actual: Value = serde_json::from_str(&made.normalize(&actual.to_string())).unwrap();
        let mut expected = answers.next().unwrap().clone();
        if cfg!(target_os = "macos") {
            without_escaped_sum(&mut actual);
            without_escaped_sum(&mut expected);
        }
        let expected = &expected;
        // Compared line by line, so a failure shows where two outputs part.
        if let (Some(ours), Some(theirs)) = (actual["ok"].as_str(), expected["ok"].as_str()) {
            assert_eq!(
                ours.lines().collect::<Vec<_>>(),
                theirs.lines().collect::<Vec<_>>(),
                "{name}, step {number} ({op})"
            );
        }
        assert_eq!(&actual, expected, "{name}, step {number} ({op})");
    }
}

macro_rules! cases {
    ($($name:ident),* $(,)?) => {
        const NAMES: &[&str] = &[$(stringify!($name)),*];
        $(
            #[tokio::test]
            async fn $name() {
                run_case(stringify!($name)).await;
            }
        )*
    };
}

cases!(
    clean,
    dirty,
    untracked_and_ignored,
    no_commits,
    detached_head,
    prepared_draft,
    renames,
    non_ascii_names,
    large_and_binary,
    merge_in_progress,
    submodule,
    branch_switch,
    turn_start_ref,
    pulled_commits,
    merged_during_turn,
    subdirectory,
    ignored_workspace,
    nested_and_unborn_repos,
    flagged_entries,
    sparse_checkout,
    crlf_and_symlinks,
    linked_worktree,
    restore_recreates,
    index_locked,
    not_a_repository,
    bare_and_remotes,
    worktree_new_branch,
    worktree_folder_names,
    worktree_settings,
    worktree_subfolder,
    worktree_hooks,
    worktree_sparse,
    worktree_remote,
    worktree_remove,
    worktree_annexed,
    worktree_force_remove,
    worktree_submodules,
    worktree_branches,
    worktree_no_repository,
    branch_names,
    status_tracked,
    status_new_branch,
    status_gone_upstream,
    status_local_upstream,
    status_no_remote,
    status_first_remote,
    status_remote_head,
    status_unborn,
    status_unborn_tracking,
    status_marker_branch,
    status_untracked_hidden,
    status_conflict,
    status_subdirectory,
    status_index_locked,
    status_no_repository,
    status_missing_folder,
    status_totals,
    status_totals_configured_base,
    status_totals_unrelated,
    status_totals_unborn,
    status_totals_many_roots,
    status_totals_subdirectory,
    list_refs,
    list_refs_first_remote,
    list_refs_origin_without_head,
    list_refs_unborn,
    list_refs_bare,
    list_refs_no_repository,
    list_refs_missing_folder,
    switch_ref,
    create_ref,
    push_hook_files,
    push_hook_configuration,
);

#[test]
fn every_case_has_a_test() {
    let cases = read_json(&upstream_dir().join("cases.json"));
    let names: Vec<&str> = cases["cases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|case| case["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, NAMES);
}
