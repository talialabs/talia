//! What goes and what stays, compared with upstream's own cleanup of the same
//! folders (`tests/upstream/folders.mjs`).

use std::collections::BTreeMap;

use anyhow::{Context as _, Result};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::fixture::Server;
use crate::worktrees::schedule;

#[derive(Deserialize)]
struct Group {
    name: String,
    #[serde(default)]
    settings: serde_json::Map<String, Value>,
    #[serde(default)]
    rules: serde_json::Map<String, Value>,
    setup: Option<String>,
    /// Runs when all folders are there.
    late: Option<String>,
    threads: Vec<Thread>,
    /// More projects, by their folders.
    #[serde(default)]
    projects: Vec<String>,
    outcomes: BTreeMap<String, String>,
    left: Vec<String>,
}

#[derive(Deserialize)]
struct Thread {
    id: String,
    path: String,
    days: i64,
    branch: Option<String>,
    setup: String,
    #[serde(default)]
    deleted: bool,
    #[serde(default)]
    archived: bool,
    settled: Option<i64>,
    schedule: Option<bool>,
    parent: Option<String>,
    /// To the parent, if not `subagent`.
    relation: Option<String>,
    pr: Option<PullRequest>,
    /// The path is the folder of a task in the project and in `repo/api`.
    task: Option<Task>,
}

#[derive(Deserialize)]
struct Task {
    /// The project's part of it is no worktree.
    plain: bool,
}

/// The one of the thread's branch.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PullRequest {
    state: String,
    base_ref: String,
    /// The commit at its head, if not the branch's.
    head: Option<String>,
}

const HOLDS_KEPT: &str = "kept: Holds a repository that was kept";

/// Where talia keeps what upstream deletes, and why.
fn stricter(group: &str, thread: &str) -> Option<&'static str> {
    if group == "folders without a project, tracked changes keep" {
        // Nothing brings a file back that git never saw.
        return match thread.trim_start_matches("gone-") {
            "file" => Some("kept: Has local files (notes.md)"),
            "hidden" => Some("kept: Has local files (.env)"),
            "folder" => Some("kept: Has local files (out)"),
            _ => None,
        };
    }
    if group == "unused folders" && thread == "used-flat" {
        return Some("kept: Outside the managed worktree folder");
    }
    if group == "folders for worktrees that the settings name" {
        // In a folder that the user chose, only where a server makes them and with
        // a name as it gives.
        return match thread {
            "flat" | "deep" | "by-hand" => Some("kept: Outside the managed worktree folder"),
            _ => None,
        };
    }
    if group.starts_with("tasks, ") {
        let is_tracked = group.contains("tracked");
        return match thread.trim_start_matches("gone-") {
            // Whatever is only in the checkout.
            "new-in-api/api" | "new-in-project" | "plain-new-in-api/api" if is_tracked => {
                Some("kept: Has uncommitted changes (1 file)")
            }
            "new-in-api" if is_tracked => Some(HOLDS_KEPT),
            // The folder around it has no entry then.
            "plain-new-in-api" if is_tracked => Some(""),
            "cloned-in-api/api" if is_tracked => Some("kept: Has uncommitted changes (1 file)"),
            // Upstream asks nobody whether its commit is on a branch.
            "detached-api/api" => Some("kept: Repository or branch changed"),
            "detached-api" => Some(HOLDS_KEPT),
            // The thread would come back on its own branch.
            "switched-api" => Some(HOLDS_KEPT),
            "switched-api/api" | "switched-project" => Some("kept: Repository or branch changed"),
            _ => None,
        };
    }
    if group.starts_with("submodules, ") {
        return match thread {
            "half-done" | "deinit-half-done" => {
                Some("kept: Submodule has a merge or rebase that is not finished")
            }
            // An undo of the thread would pass over the submodule.
            "checkpoint" => {
                Some("kept: Submodule has undo snapshots of files that were not pushed")
            }
            // Its folder would be left without a repository.
            "with-worktree" => Some("kept: Submodule has worktrees of its own"),
            "deinit-file" | "never-filled-file" if group.contains("tracked") => {
                Some("kept: Submodule has local files")
            }
            _ => None,
        };
    }
    None
}

/// Both keep it, and say it differently.
fn other_words<'a>(thread: &str, upstream: &'a str, talia: &str) -> &'a str {
    match (upstream, talia) {
        // Newer versions of git refuse a link in the place of a submodule.
        (_, "failed: Git command exited with a non-zero status.")
            if thread == "never-filled-link" =>
        {
            "failed: Git command exited with a non-zero status."
        }
        // The first of two reasons.
        ("kept: Contains a nested Git repository", "kept: Has local files (.git)") => {
            "kept: Has local files (.git)"
        }
        // Under "tracked files" upstream does not count the link itself.
        ("kept: Has uncommitted changes (1 file)", "kept: Has uncommitted changes (2 files)")
            if thread == "by-link" =>
        {
            "kept: Has uncommitted changes (2 files)"
        }
        ("kept: Not merged", "kept: Has uncommitted changes (1 file)") => {
            "kept: Has uncommitted changes (1 file)"
        }
        ("failed: git: Git command exited with a non-zero status. (not_a_repository)", _) => {
            "failed: Git command exited with a non-zero status."
        }
        // Git refuses to go through submodules when one is not declared.
        ("kept: Contains a nested Git repository", "kept: Submodules could not be inspected") => {
            "kept: Submodules could not be inspected"
        }
        (
            "kept: Fatal: cannot remove a locked working tree;\nuse 'remove -f -f' to override or unlock first",
            _,
        ) => "kept: Worktree is locked",
        // The first says which of git's reasons it was, too.
        (
            upstream,
            "failed: Git could not access the remote repository. Check the remote URL and repository permissions on the server.",
        ) if upstream.contains("(remote_unreachable)") => {
            "failed: Git could not access the remote repository. Check the remote URL and repository permissions on the server."
        }
        _ => upstream,
    }
}

/// Records `made` as the folder of a task in the project and in `repo/api`.
pub async fn task_folder(server: &Server, made: &str, plain: bool) -> Result<()> {
    let project = server.root.join("repo").to_string_lossy().into_owned();
    let api = json!([{
        "repositoryPath": format!("{project}/api"), "worktreePath": format!("{made}/api"),
        "name": "api",
    }]);
    let record = json!([made, project, !plain, api.to_string()]);
    let sql = "INSERT INTO task_folders (root, real_root, project_id, project_root, anchor,
           project_path, project_is_worktree, repositories_json, created_at)
         SELECT ?1 ->> 0, ?1 ->> 0, 'repo', ?1 ->> 1, ?1 ->> 1, ?1 ->> 0, ?1 ->> 2, ?1 ->> 3, 'x'";
    server.sql(sql, &record.to_string()).await
}

async fn compare(group: &Group) -> Result<()> {
    let mut storage = json!({ "worktreeAfterDays": 7, "worktreeOnDelete": true });
    for (name, value) in &group.rules {
        storage[name] = value.clone();
    }
    let mut settings = json!({ "storageCleanup": storage });
    for (name, value) in &group.settings {
        settings[name] = value.clone();
    }
    let server = Server::new(settings).await?;
    let real = |text: &str| {
        text.replace("$ROOT", &server.root.to_string_lossy())
            .replace("$BASE", &server.base.to_string_lossy())
            .replace("$HOME", &server.home.to_string_lossy())
    };
    server.sh(&real(group.setup.as_deref().unwrap_or(":")))?;
    for thread in &group.threads {
        server.sh(&real(&thread.setup))?;
    }
    // GNU's `touch` reads words for a time, a Mac's does not.
    let late = real(group.late.as_deref().unwrap_or(":")).replace(
        "touch -d '2 days ago'",
        "touch -t $(date -v-2d +%Y%m%d%H%M 2>/dev/null || date -d '2 days ago' +%Y%m%d%H%M)",
    );
    server.sh(&late)?;
    for thread in &group.threads {
        if let (Some(pr), Some(branch)) = (&thread.pr, &thread.branch) {
            let head = pr.head.as_ref().unwrap_or(branch);
            let sha = server.output(&format!("git -C repo rev-parse {head}"))?;
            let known = json!({ "state": pr.state, "baseRef": pr.base_ref, "headSha": sha });
            let mut forge = server.forge.0.lock().expect("lock");
            forge.insert(branch.clone(), known);
        }
    }
    for (index, folder) in group.projects.iter().enumerate() {
        let sql = "INSERT INTO projection_projects (project_id, title, workspace_root,
               scripts_json, tracked_folders_json, created_at, updated_at)
             SELECT ?1 ->> 0, ?1 ->> 0, ?1 ->> 1, '[]', '[]', 'x', 'x'";
        let project = json!([format!("more-{index}"), real(folder)]);
        server.sql(sql, &project.to_string()).await?;
    }
    let by_id: BTreeMap<_, _> = group.threads.iter().map(|it| (&it.id, it)).collect();
    for thread in &group.threads {
        let mut own = json!({ "worktreePath": real(&thread.path), "branch": thread.branch });
        if let Some(parent) = &thread.parent {
            let mut root = parent;
            while let Some(next) = &by_id[root].parent {
                root = next;
            }
            let relation = thread.relation.as_deref().unwrap_or("subagent");
            own["lineage"] = json!({
                "parentThreadId": parent, "relationshipToParent": relation, "rootThreadId": root,
            });
        }
        if let Some(days) = thread.settled {
            own["settledAt"] = json!(server.iso(days));
            own["settledOverride"] = json!("settled");
        }
        if thread.archived {
            own["archivedAt"] = json!(server.iso(thread.days));
        }
        server.thread(&thread.id, thread.days, own).await?;
        if thread.deleted {
            server.delete(&thread.id).await?;
        }
        if let Some(Task { plain }) = thread.task {
            task_folder(&server, &real(&thread.path), plain).await?;
        }
        if let Some(is_enabled) = thread.schedule {
            schedule(&server, &thread.id, is_enabled).await?;
        }
    }
    let branches = "git -C repo for-each-ref refs/heads";
    let had = server.output(branches)?;
    let outcomes = server.outcomes().await?;
    assert_eq!(server.output(branches)?, had, "{}", group.name);
    let mut compared: Vec<(String, String)> = Vec::new();
    let mut differ = Vec::new();
    for thread in &group.threads {
        compared.push((thread.id.clone(), real(&thread.path)));
        if thread.task.is_some() {
            compared.push((
                format!("{}/api", thread.id),
                format!("{}/api", real(&thread.path)),
            ));
        }
    }
    for (id, path) in &compared {
        let ours = outcomes.get(id).map(String::as_str);
        let theirs = group.outcomes.get(id).map(String::as_str);
        let expected = stricter(&group.name, id)
            .or_else(|| Some(other_words(id, theirs?, ours.unwrap_or_default())))
            .filter(|it| !it.is_empty());
        if ours != expected {
            differ.push(format!("{id}: {ours:?}, not {expected:?}"));
        }
        let is_left = std::fs::symlink_metadata(path).is_ok();
        let stays = group.left.contains(id) || stricter(&group.name, id).is_some();
        if is_left != stays {
            differ.push(format!("{id}: is left {is_left}, not {stays}"));
        }
    }
    if group.name == "unused folders" {
        // Those of no thread too, all of them and nothing else.
        let theirs = group.outcomes.iter();
        let theirs: BTreeMap<_, _> = theirs.map(|(at, said)| (real(at), said.clone())).collect();
        let of_none = |it: BTreeMap<String, String>| -> BTreeMap<_, _> {
            it.into_iter()
                .filter(|(at, _)| at.starts_with('/'))
                .collect()
        };
        assert_eq!(of_none(outcomes.into_iter().collect()), of_none(theirs));
    }
    assert!(differ.is_empty(), "{}: {differ:#?}", group.name);
    server.sh("test -e repo/a")
}

/// The groups whose name starts so.
async fn compare_all(start: &str) -> Result<()> {
    let recorded = include_str!("../upstream/expected/folders.json");
    let groups: Vec<Group> = serde_json::from_str(recorded)?;
    let mut compared = 0;
    for group in groups.iter().filter(|it| it.name.starts_with(start)) {
        let outcome = compare(group).await;
        outcome.with_context(|| group.name.clone())?;
        compared += 1;
    }
    anyhow::ensure!(compared > 0, "no group {start}");
    Ok(())
}

#[tokio::test]
async fn folders_without_a_project() -> Result<()> {
    compare_all("folders without a project").await
}

#[tokio::test]
async fn folders_that_the_settings_name() -> Result<()> {
    compare_all("folders for worktrees").await
}

#[tokio::test]
async fn folders_that_no_thread_uses() -> Result<()> {
    compare_all("unused folders").await
}

#[tokio::test]
async fn commits_by_both_rules() -> Result<()> {
    compare_all("commits, both rules").await
}

#[tokio::test]
async fn commits_that_were_merged() -> Result<()> {
    compare_all("commits, merged").await
}

#[tokio::test]
async fn commits_that_change_nothing() -> Result<()> {
    compare_all("commits, unchanged").await
}

#[tokio::test]
async fn commits_without_a_remote_that_answers() -> Result<()> {
    compare_all("commits, with").await
}

#[tokio::test]
async fn submodules_with_nothing_of_their_own() -> Result<()> {
    compare_all("submodules, ").await
}

#[tokio::test]
async fn folders_of_tasks_in_several_repositories() -> Result<()> {
    compare_all("tasks, ").await
}
