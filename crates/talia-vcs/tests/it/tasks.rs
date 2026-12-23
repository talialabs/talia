//! Task folders: over the repositories of `upstream/tasks.json`, talia leaves
//! what upstream's `TaskFolders` left (`upstream/tasks.sh` records it).

use std::io::{BufRead as _, BufReader, Read as _};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow};
use regex::Regex;
use serde_json::{Map, Value, json};
use talia_kernel::MissingWorktree;
use talia_model::ProjectId;
use talia_store::Query as _;

use crate::fixture::Server;
use crate::restore::thread_at;

const PROJECT: &str = "project:task-folders";
const THREAD: &str = "thread:tasks";

struct Case {
    server: Server,
    prelude: String,
    project: String,
    tracked: Vec<String>,
    /// The folder and branch that the last `create` made.
    made: Option<(String, String)>,
}

fn tracked_json(root: &str, names: &[String]) -> Value {
    let folders = names.iter().map(|name| {
        let base = name.rsplit('/').next().unwrap_or(name);
        json!({ "path": format!("{root}/{name}"), "name": base })
    });
    folders.collect()
}

fn names(value: &Value) -> Vec<String> {
    let names = value.as_array().into_iter().flatten();
    names.filter_map(Value::as_str).map(str::to_owned).collect()
}

fn answer(exit: &Value) -> Value {
    if exit["_tag"] == "Success" {
        match &exit["value"] {
            Value::Null => json!({}),
            value => json!({ "answer": value }),
        }
    } else {
        let error = &exit["cause"][0]["error"];
        // What talia keeps back it says as a message of its own.
        let said = [&error["detail"], &error["message"]];
        match said.into_iter().find(|it| !it.is_null()) {
            Some(said) => json!({ "error": said }),
            None => json!({ "error": exit["cause"] }),
        }
    }
}

impl Case {
    fn sh(&self, line: &str) -> Result<String> {
        self.server.output(&format!("{}\n{line}", self.prelude))
    }

    fn made(&self) -> Result<&(String, String)> {
        self.made.as_ref().context("no worktree was made")
    }

    async fn folder_of(&self, path: &str) -> Value {
        let payload = json!({ "worktreePath": path });
        let exit = self.server.call("workspace.taskFolder", payload).await;
        exit["value"]["taskFolder"].clone()
    }

    async fn bind_thread(&self) -> Result<()> {
        let (path, branch) = self.made()?;
        let payload = json!({
            "title": THREAD, "projectId": PROJECT,
            "worktreePath": path, "branch": branch,
        });
        let made = self.server.store.write(move |tx| {
            tx.run(
                "INSERT OR REPLACE INTO orchestration_v2_projection_threads
                   (thread_id, project_id, title, default_provider, runtime_mode,
                    interaction_mode, created_at, updated_at, payload_json)
                 VALUES (?1, ?2, ?1, 'claudeAgent', 'full-access', 'default', 'x', 'x', ?3)",
                [THREAD, PROJECT, &payload.to_string()],
            )
        });
        made.await
            .map_err(|error: talia_store::Error| error.into())
            .map(drop)
    }

    async fn unbind_thread(&self) -> Result<()> {
        let done = self.server.store.write(move |tx| {
            tx.run(
                "DELETE FROM orchestration_v2_projection_threads WHERE thread_id = ?1",
                [THREAD],
            )
        });
        done.await
            .map_err(|error: talia_store::Error| error.into())
            .map(drop)
    }

    async fn track(&self) -> Result<()> {
        let tracked = tracked_json(&self.server.root, &self.tracked).to_string();
        let done = self.server.store.write(move |tx| {
            tx.run(
                "UPDATE projection_projects SET tracked_folders_json = ?2 WHERE project_id = ?1",
                [PROJECT, &tracked],
            )
        });
        done.await
            .map_err(|error: talia_store::Error| error.into())
            .map(drop)
    }

    async fn step(&mut self, step: &Value) -> Result<Value> {
        let server = &self.server;
        if let Value::Object(create) = &step["create"] {
            let mut payload = create.clone();
            payload.insert("cwd".into(), self.project.clone().into());
            payload.insert("path".into(), Value::Null);
            let exit = server.call("vcs.createWorktree", payload.into()).await;
            let worktree = &exit["value"]["worktree"];
            if let (Some(path), Some(branch)) =
                (worktree["path"].as_str(), worktree["refName"].as_str())
            {
                self.made = Some((path.to_owned(), branch.to_owned()));
            }
            return Ok(answer(&exit));
        }
        if let Some(path) = step["add"].as_str() {
            self.bind_thread().await?;
            let payload = json!({
                "threadId": THREAD,
                "repositoryPath": format!("{}/{path}", self.server.root),
            });
            let method = "workspace.addTaskFolderRepository";
            return Ok(answer(&self.server.call(method, payload).await));
        }
        if let Some(which) = step["read"].as_str() {
            let path = match which {
                "project" => self.made()?.0.clone(),
                _ => self.project.clone(),
            };
            return Ok(json!({ "answer": self.folder_of(&path).await }));
        }
        if let Value::Object(remove) = &step["remove"] {
            // The recorder's thread is nobody's: talia refuses, as upstream
            // does, to remove a worktree that a thread works in.
            self.unbind_thread().await?;
            let server = &self.server;
            let made = self.made()?.0.clone();
            let folder = self.folder_of(&made).await;
            let path = match remove["path"].as_str() {
                Some("root") => folder["root"].as_str().context("a task folder")?.to_owned(),
                _ => made,
            };
            let payload = json!({ "cwd": self.project, "path": path, "force": remove["force"] });
            return Ok(answer(&server.call("vcs.removeWorktree", payload).await));
        }
        if step["undo"] == true {
            let (path, branch) = self.made()?;
            let mut thread = thread_at("project", Some(branch), path)?;
            thread.project_id = serde_json::from_value(PROJECT.into())?;
            let restores = &server.restores;
            let missing = restores.missing_for_undo(&thread, true).await;
            let missing = missing.context("this server made it")?;
            let made = restores.make_again_for_undo(&thread, missing, None).await;
            return Ok(match made {
                Ok(aside) => json!({ "answer": aside.map(|_| "set aside") }),
                Err(_) => json!({ "error": "failed" }),
            });
        }
        let declared = json!({ "projectId": PROJECT });
        if step["layoutCommands"] == true {
            let exit = server.call("workspace.layoutCommands", declared).await;
            return Ok(answer(&exit));
        }
        if step["approve"] == true {
            let exit = server.call("workspace.layoutCommands", declared).await;
            let commands = exit["value"]["commands"].as_array().context("commands")?;
            let approvals: Vec<Value> = commands
                .iter()
                .map(|it| json!({ "kind": it["kind"], "command": it["command"] }))
                .collect();
            let payload = json!({ "projectId": PROJECT, "approvals": approvals });
            let exit = server
                .call("workspace.approveLayoutCommands", payload)
                .await;
            return Ok(match answer(&exit) {
                done if done["answer"].is_object() => json!({ "answer": null }),
                refused => refused,
            });
        }
        if !step["track"].is_null() {
            self.tracked = names(&step["track"]);
            self.track().await?;
            return Ok(json!({ "answer": null }));
        }
        let line = step["sh"].as_str().context("a step this test knows")?;
        let worktree = self.made.as_ref().map_or("", |(path, _)| path);
        let line = line
            .replace("$WORKTREE", worktree)
            .replace("$ROOT", &self.server.root);
        Ok(json!({ "answer": self.sh(&line)? }))
    }

    /// Everything below `folder`, as the recorder names it.
    fn tree(&self, folder: &Path, into: &mut Map<String, Value>) -> Result<()> {
        if !folder.exists() {
            return Ok(());
        }
        let mut names: Vec<_> = std::fs::read_dir(folder)?
            .map(|entry| Ok(entry?.file_name()))
            .collect::<std::io::Result<_>>()?;
        names.sort();
        for name in names.into_iter().filter(|name| name != ".git") {
            let path = folder.join(name);
            let shown = path.to_string_lossy().into_owned();
            let found = std::fs::symlink_metadata(&path)?;
            if found.is_symlink() {
                let target = std::fs::read_link(&path)?;
                into.insert(shown, format!("-> {}", target.display()).into());
            } else if !found.is_dir() {
                into.insert(shown, "file".into());
            } else {
                let kind = if path.join(".git").is_file() {
                    let head = self.sh(&format!("git -C '{shown}' rev-parse --abbrev-ref HEAD"))?;
                    format!("worktree on {}", head.trim())
                } else {
                    "folder".to_owned()
                };
                into.insert(shown, kind.into());
                self.tree(&path, into)?;
            }
        }
        Ok(())
    }

    fn branches(&self) -> Result<Value> {
        let tracked = self.tracked.iter();
        let mut folders = vec![self.project.clone()];
        folders.extend(tracked.map(|name| format!("{}/{name}", self.server.root)));
        for entry in std::fs::read_dir(&self.project)? {
            folders.push(entry?.path().to_string_lossy().into_owned());
        }
        let mut all = Map::new();
        for folder in folders {
            if Path::new(&folder).join(".git").is_dir() {
                let listed = self.sh(&format!(
                    "git -C '{folder}' for-each-ref --format='%(refname:short)' refs/heads"
                ))?;
                let listed: Vec<_> = listed.lines().filter(|it| !it.is_empty()).collect();
                all.insert(folder, json!(listed));
            }
        }
        Ok(all.into())
    }

    /// The outcome of a step and what is on disk after it, with the folders of
    /// this run named as the recording names them.
    fn recorded_form(&self, mut outcome: Value) -> Result<Value> {
        let worktrees = format!("{}/worktrees", self.server.base);
        let mut tree = Map::new();
        self.tree(Path::new(&worktrees), &mut tree)?;
        outcome["tree"] = tree.into();
        outcome["branches"] = self.branches()?;
        let top = Path::new(&self.server.root);
        let top = top.file_name().context("a folder")?.to_string_lossy();
        let text = outcome
            .to_string()
            .replace(&format!("{worktrees}/{top}"), "{worktrees}/{top}")
            .replace(&worktrees, "{worktrees}")
            .replace(&self.server.root, "{root}");
        let hash = Regex::new("-[0-9a-f]{16}")?;
        Ok(serde_json::from_str(&hash.replace_all(&text, "-{hash}"))?)
    }
}

/// talia says why it keeps a checkout in its own words, and asks before it lets
/// Git refuse: only which checkout it kept has to agree.
fn comparable(mut step: Value) -> Value {
    if let Some(error) = step["error"].as_str()
        && error.starts_with("Kept ")
    {
        let kept = error.split_once(" (").map_or(error, |(kept, _)| kept);
        step["error"] = kept.into();
    }
    step
}

async fn plays(name: &str) -> Result<()> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/upstream");
    let read = |file: &str| -> Result<Value> {
        Ok(serde_json::from_str(&std::fs::read_to_string(
            folder.join(file),
        )?)?)
    };
    let script = read("tasks.json")?;
    let top = Regex::new(r"\{worktrees\}/talia-tasks-record-[A-Za-z0-9]{6}")?;
    let expected = read("tasks.expected.json")?;
    let expected = top
        .replace_all(&expected[name].to_string(), "{worktrees}/{top}")
        .into_owned();
    let expected: Vec<Value> = serde_json::from_str(&expected)?;
    let mut cases = script["cases"].as_array().context("cases")?.iter();
    let test = cases
        .find(|it| it["name"] == name)
        .context("no such case")?;

    let server = Server::new(json!({})).await?;
    let root = test["root"].as_str().context("a project folder")?;
    let mut case = Case {
        prelude: names(&script["repository"]).join("\n"),
        project: format!("{}/{root}", server.root),
        tracked: names(&test["tracked"]),
        made: None,
        server,
    };
    case.sh(&names(&test["setup"]).join("\n"))?;
    let tracked = tracked_json(&case.server.root, &case.tracked);
    case.server.project(PROJECT, root, &tracked).await?;

    let steps = test["steps"].as_array().context("steps")?;
    assert_eq!(steps.len(), expected.len(), "steps and recording");
    for (step, expected) in steps.iter().zip(expected) {
        let outcome = case.step(step).await?;
        let outcome = case.recorded_form(outcome)?;
        assert_eq!(comparable(outcome), comparable(expected), "{step}");
    }
    Ok(())
}

#[tokio::test]
async fn a_plain_folder_with_two_repositories() -> Result<()> {
    plays("a plain folder with two repositories in it").await
}

#[tokio::test]
async fn a_repository_added_beside_the_project() -> Result<()> {
    plays("a repository with one added beside it, and another added later").await
}

#[tokio::test]
async fn a_name_that_one_repository_has() -> Result<()> {
    plays("a name that one repository has").await
}

#[tokio::test]
async fn a_name_the_project_folder_has() -> Result<()> {
    plays("a name the project folder has").await
}

#[tokio::test]
async fn a_failing_hook_takes_everything_back() -> Result<()> {
    plays("a failing hook takes everything back").await
}

#[tokio::test]
async fn a_layout_command_of_the_project() -> Result<()> {
    plays("a layout command of the project").await
}

#[tokio::test]
async fn an_agent_is_given_the_worktrees_never_the_checkouts() -> Result<()> {
    let server = Server::new(json!({})).await?;
    for line in ["shop", "lib"] {
        server.sh(&format!(
            "git init -q {line} && git -C {line} commit -q --allow-empty -m first"
        ))?;
    }
    let tracked = tracked_json(&server.root, &["lib".to_owned()]);
    server.project(PROJECT, "shop", &tracked).await?;
    let folders = &server.folders;
    let project = ProjectId::new(PROJECT)?;
    let checkout = format!("{}/lib", server.root);
    let own = folders.for_thread(&project, None).await;
    let own = own.map_err(|error| anyhow!("{error}"))?;
    assert_eq!(own.folders[0].path, checkout);
    assert!(own.extra_roots.contains(&checkout));

    let create = json!({
        "cwd": format!("{}/shop", server.root),
        "refName": "main", "newRefName": "feature", "path": null,
    });
    let made = server.call("vcs.createWorktree", create).await;
    let made = made["value"]["worktree"]["path"].as_str().context("made")?;
    let inside = folders.for_thread(&project, Some(made)).await;
    let inside = inside.map_err(|error| anyhow!("{error}"))?;
    let lib = inside.folders.iter().find(|it| it.name == "lib");
    let lib = &lib.context("a worktree of lib")?.path;
    assert!(lib.starts_with(&format!("{}/worktrees/", server.base)));
    assert!(inside.extra_roots.contains(lib));
    assert!(!inside.extra_roots.contains(&checkout));
    Ok(())
}

#[tokio::test]
async fn what_somebody_put_beside_the_worktrees_stays() -> Result<()> {
    let server = Server::new(json!({})).await?;
    for name in ["api", "web"] {
        server.sh(&format!(
            "git init -q shop/{name} && git -C shop/{name} commit -q --allow-empty -m first"
        ))?;
    }
    server.project(PROJECT, "shop", &json!([])).await?;
    let project = format!("{}/shop", server.root);
    let create = json!({ "cwd": project, "refName": "main", "newRefName": "task", "path": null });
    let made = server.call("vcs.createWorktree", create).await;
    let made = made["value"]["worktree"]["path"].as_str().context("made")?;
    server.sh(&format!("printf mine > '{made}/notes.txt'"))?;

    let remove = json!({ "cwd": project, "path": made, "force": true });
    let kept = server.call("vcs.removeWorktree", remove).await;
    let said = kept["cause"][0]["error"]["message"]
        .as_str()
        .context("kept")?;
    assert!(said.starts_with(&format!("Kept {made} (")), "{said}");
    assert_eq!(
        std::fs::read_to_string(format!("{made}/notes.txt"))?,
        "mine"
    );
    assert!(
        !Path::new(&format!("{made}/api")).exists(),
        "the clean worktree goes"
    );
    Ok(())
}

#[tokio::test]
async fn an_undo_where_the_project_lays_its_folder_out() -> Result<()> {
    plays("an undo where the project lays its folder out by a command").await
}

#[tokio::test]
async fn an_undo_after_an_ignored_dependency_was_replaced_by_its_own_clone() -> Result<()> {
    plays("an undo after an ignored dependency was replaced by its own clone").await
}

/// The undo holds the folder while the command runs, and a command that a
/// stopped undo started is ended with all it started.
#[tokio::test]
async fn a_stopped_undo_ends_the_projects_command() -> Result<()> {
    let server = Server::new(json!({})).await?;
    // What it starts holds the pipe open, and so does the shell.
    let command = "exec 3>\"$T3_PROJECT_ROOT/alive\"; sleep 60 & echo up >&3; wait";
    let file = json!({ "worktreeLayout": { "create": command } });
    server.sh("git init -q shop/api && git -C shop/api commit -q --allow-empty -m first")?;
    server.project(PROJECT, "shop", &json!([])).await?;
    let create = json!({
        "cwd": format!("{}/shop", server.root),
        "refName": "main", "newRefName": "task", "path": null,
    });
    let made = server.call("vcs.createWorktree", create).await;
    let made = made["value"]["worktree"]["path"].as_str().context("made")?;
    std::fs::write(format!("{}/shop/t3.json", server.root), file.to_string())?;
    let approve = json!({
        "projectId": PROJECT,
        "approvals": [{ "kind": "create", "command": command }],
    });
    let approved = server.call("workspace.approveLayoutCommands", approve);
    assert_eq!(approved.await["_tag"], "Success");
    server.sh(&format!("rm -rf '{made}' && mkfifo shop/alive"))?;

    let mut thread = thread_at("project", Some("task"), made)?;
    thread.project_id = ProjectId::new(PROJECT)?;
    let pipe = format!("{}/shop/alive", server.root);
    let (up, is_up) = tokio::sync::oneshot::channel();
    let read = tokio::task::spawn_blocking(move || -> std::io::Result<String> {
        let mut said = BufReader::new(std::fs::File::open(pipe)?);
        let mut line = String::new();
        said.read_line(&mut line)?;
        let _ = up.send(());
        // Ends when nobody holds the pipe.
        said.read_to_string(&mut line)?;
        Ok(line)
    });
    let lease = Arc::new(server.leases.undo(made, true).await);
    let missing = MissingWorktree::OfTask { is_own_gone: true };
    let undo = server
        .restores
        .make_again_for_undo(&thread, missing, Some(lease));
    tokio::select! {
        ended = undo => ended.map(drop).map_err(|error| anyhow!("{error}"))?,
        up = is_up => up?,
    }
    let said = tokio::time::timeout(Duration::from_secs(20), read).await;
    assert_eq!(said.context("the command still runs")???, "up\n");
    assert!(!Path::new(made).join("api").exists());
    Ok(())
}

/// A link paired below full access grants the server's tools, never a person's
/// command. Without it the checkouts come back plain.
#[tokio::test]
async fn a_restore_runs_the_projects_command_only_for_whom_it_may() -> Result<()> {
    let link = |access: &str| json!({ "sessionId": "s", "label": "l", "access": access });
    let ways = [
        (Value::Null, true),
        (link("full-access"), true),
        (link("approval-required"), false),
        (json!({ "sessionId": "s", "label": "l" }), false),
    ];
    for (origin, runs) in ways {
        for is_undo in [false, true] {
            let server = Server::new(json!({})).await?;
            let command = "echo ran >> log.txt";
            let file = json!({ "worktreeLayout": { "create": command } });
            server
                .sh("git init -q shop/api && git -C shop/api commit -q --allow-empty -m first")?;
            server.project(PROJECT, "shop", &json!([])).await?;
            let create = json!({
                "cwd": format!("{}/shop", server.root),
                "refName": "main", "newRefName": "task", "path": null,
            });
            let made = server.call("vcs.createWorktree", create).await;
            let made = made["value"]["worktree"]["path"].as_str().context("made")?;
            std::fs::write(format!("{}/shop/t3.json", server.root), file.to_string())?;
            let approve = json!({
                "projectId": PROJECT,
                "approvals": [{ "kind": "create", "command": command }],
            });
            let approved = server.call("workspace.approveLayoutCommands", approve);
            assert_eq!(approved.await["_tag"], "Success");
            server.sh(&format!("rm -rf '{made}'"))?;

            let mut thread = thread_at("project", Some("task"), made)?;
            thread.project_id = ProjectId::new(PROJECT)?;
            if !origin.is_null() {
                thread.link_origin = Some(Some(serde_json::from_value(origin.clone())?));
            }
            let restores = &server.restores;
            let restored = if is_undo {
                let missing = MissingWorktree::OfTask { is_own_gone: false };
                let made = restores.make_again_for_undo(&thread, missing, None).await;
                made.map(drop)
            } else {
                restores.restore(&thread).await
            };
            restored.map_err(|error| anyhow!("{error}"))?;
            assert!(Path::new(made).join("api/.git").exists());
            let log = Path::new(&server.root).join("shop/log.txt");
            assert_eq!(log.exists(), runs, "{origin} {is_undo}");
        }
    }
    Ok(())
}

/// Only then the files that an earlier attempt of the undo put back are gone.
#[tokio::test]
async fn an_undo_knows_whether_the_threads_own_checkout_is_gone() -> Result<()> {
    let server = Server::new(json!({})).await?;
    for name in ["shop", "lib"] {
        server.sh(&format!(
            "git init -q {name} && git -C {name} commit -q --allow-empty -m first"
        ))?;
    }
    let tracked = tracked_json(&server.root, &["lib".to_owned()]);
    server.project(PROJECT, "shop", &tracked).await?;
    let create = json!({
        "cwd": format!("{}/shop", server.root),
        "refName": "main", "newRefName": "feature", "path": null,
    });
    let made = server.call("vcs.createWorktree", create).await;
    let made = made["value"]["worktree"]["path"].as_str().context("made")?;
    let mut thread = thread_at("project", Some("feature"), made)?;
    thread.project_id = ProjectId::new(PROJECT)?;
    let ways = [
        ("true", false),
        ("rm -rf {made}/../lib", false),
        ("rm {made}/.git", true),
        ("rm -rf {made}", true),
    ];
    for (line, is_own_gone) in ways {
        server.sh(&line.replace("{made}", made))?;
        let missing = server.restores.missing_for_undo(&thread, true).await;
        let expected = MissingWorktree::OfTask { is_own_gone };
        assert_eq!(missing, Some(expected), "{line}");
    }
    server
        .restores
        .make_again_for_undo(&thread, MissingWorktree::OfTask { is_own_gone: true }, None)
        .await
        .map_err(|error| anyhow!("{error}"))?;
    let missing = server.restores.missing_for_undo(&thread, true).await;
    let there = MissingWorktree::OfTask { is_own_gone: false };
    assert_eq!(missing, Some(there));
    Ok(())
}

#[tokio::test]
async fn an_undo_in_a_plain_folder() -> Result<()> {
    plays("an undo in a plain folder that lost a repository, then everything").await
}

#[tokio::test]
async fn an_undo_beside_a_repository_that_is_gone() -> Result<()> {
    plays("an undo beside a repository that is gone, without its branch, or in whose place something else is").await
}
