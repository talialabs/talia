//! Ways a task folder's removal or rollback could take what nobody can get
//! back: links, what arrives while it waits, and who may run the project's
//! commands.

use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use serde_json::{Value, json};
use talia_kernel::WantedWorktree;
use talia_model::{ProjectId, ThreadId};
use talia_store::Query as _;

use crate::agent_folders::Agent;
use crate::fixture::{Server, add_thread};

const PROJECT: &str = "project:shop";

/// The command that takes the whole task folder.
pub(crate) const REMOVE_ALL: &str = "rm -rf \"$T3_WORKTREE_ROOT\"";

/// The first run of a command waits until the test says to go on.
const WAIT_ONCE: &str = "if rm \"$T3_PROJECT_ROOT/../block\" 2>/dev/null; then \
    echo > \"$T3_PROJECT_ROOT/../started\"; read line < \"$T3_PROJECT_ROOT/../go\"; fi";

/// A project in `$ROOT/shop` with a repository `api` inside, and a task folder
/// of it on the branch `task`.
pub(crate) struct Shop {
    pub server: Server,
    project: String,
    pub made: String,
}

impl Shop {
    pub async fn remove(&self) -> Value {
        self.remove_path(&self.project, &self.made).await
    }

    async fn remove_path(&self, cwd: &str, path: &str) -> Value {
        let payload = json!({ "cwd": cwd, "path": path, "force": true });
        self.server.call("vcs.removeWorktree", payload).await
    }

    async fn create(&self, branch: &str) -> Value {
        let payload = create(&self.project, branch);
        self.server.call("vcs.createWorktree", payload).await
    }

    /// Whether a command of the project was started.
    pub fn ran(&self) -> bool {
        Path::new(&self.server.root).join("ran").exists()
    }
}

fn create(project: &str, branch: &str) -> Value {
    json!({ "cwd": project, "refName": "main", "newRefName": branch, "path": null })
}

fn made_path(exit: &Value) -> Result<String> {
    let path = exit["value"]["worktree"]["path"].as_str();
    Ok(path
        .with_context(|| format!("no worktree: {exit}"))?
        .to_owned())
}

fn repository(server: &Server, folder: &str) -> Result<()> {
    server.sh(&format!(
        "git init -q {folder} && git -C {folder} commit -q --allow-empty -m first"
    ))
}

/// Writes and approves the project's commands. Each says that it ran.
async fn lay_out(server: &Server, project: &str, commands: &[(&str, &str)]) -> Result<()> {
    let mut layout = serde_json::Map::new();
    let mut approvals = Vec::new();
    for (kind, command) in commands {
        let command = format!("echo {kind} >> \"$T3_PROJECT_ROOT/../ran\"; {command}");
        layout.insert((*kind).to_owned(), command.clone().into());
        approvals.push(json!({ "kind": kind, "command": command }));
    }
    // A layout without `create` is none; one nobody approved never runs.
    layout.entry("create").or_insert_with(|| "exit 1".into());
    let file = json!({ "worktreeLayout": layout }).to_string();
    std::fs::write(format!("{project}/t3.json"), file)?;
    let payload = json!({ "projectId": PROJECT, "approvals": approvals });
    let exit = server
        .call("workspace.approveLayoutCommands", payload)
        .await;
    anyhow::ensure!(exit["_tag"] == "Success", "{exit}");
    Ok(())
}

/// The project folder is a repository itself, or `plain`.
pub(crate) async fn shop(plain: bool, commands: &[(&str, &str)]) -> Result<Shop> {
    let server = Server::new(json!({})).await?;
    if plain {
        server.sh("mkdir shop")?;
    } else {
        repository(&server, "shop")?;
    }
    repository(&server, "shop/api")?;
    server.project(PROJECT, "shop", &json!([])).await?;
    let project = format!("{}/shop", server.root);
    let made = server.call("vcs.createWorktree", create(&project, "task"));
    let made = made_path(&made.await)?;
    // Only from here: the first folder is made by git alone.
    if !commands.is_empty() {
        lay_out(&server, &project, commands).await?;
    }
    Ok(Shop {
        server,
        project,
        made,
    })
}

/// Lets the other calls go on until they wait. Nothing tells when one has
/// reached a lock, so this makes round trips of its own for a while. Too short
/// a while lets a broken server pass; it never fails a good one.
async fn let_the_others_wait(server: &Server) -> Result<()> {
    let until = Instant::now() + Duration::from_secs(1);
    while Instant::now() < until {
        let nothing = server.store.read(|_| Ok::<_, talia_store::Error>(()));
        nothing.await?;
    }
    Ok(())
}

/// Returns when the command of [`WAIT_ONCE`] or a hook waits.
async fn started(server: &Server) -> Result<()> {
    let pipe = Path::new(&server.root).join("started");
    tokio::task::spawn_blocking(move || std::fs::read_to_string(pipe)).await??;
    Ok(())
}

async fn go_on(server: &Server) -> Result<()> {
    let pipe = Path::new(&server.root).join("go");
    tokio::task::spawn_blocking(move || std::fs::write(pipe, "go\n")).await??;
    Ok(())
}

fn pipes(server: &Server) -> Result<()> {
    server.sh("mkfifo started go; touch block")
}

#[tokio::test]
async fn a_checkout_that_is_a_link_is_not_followed() -> Result<()> {
    let shop = shop(false, &[]).await?;
    let (server, made) = (&shop.server, &shop.made);
    // A checkout of the user's own takes the place of the thread's.
    server.sh(&format!(
        "rm -rf '{made}/api'; git -C shop/api worktree prune; \
         git -C shop/api worktree add -q -b own ../../mine; \
         echo secret.env >> shop/api/.git/info/exclude; echo work > mine/secret.env; \
         ln -s \"$PWD/mine\" '{made}/api'"
    ))?;
    let kept = Path::new(&server.root).join("mine/secret.env");

    let api = format!("{}/shop/api", server.root);
    let one = shop.remove_path(&api, &format!("{made}/api")).await;
    assert_eq!(one["_tag"], "Failure", "{one}");
    assert!(kept.exists());

    let all = shop.remove().await;
    assert_eq!(all["_tag"], "Failure", "{all}");
    assert!(kept.exists());
    Ok(())
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_thread_that_comes_while_programs_end_keeps_the_folder() -> Result<()> {
    let shop = shop(false, &[]).await?;
    let mut program = tokio::process::Command::new("sleep")
        .arg("60")
        .current_dir(&shop.made)
        .kill_on_drop(true)
        .spawn()?;
    let (store, made) = (shop.server.store.clone(), shop.made.clone());
    let meanwhile = async move {
        let added = add_thread(&store, "thread:late", PROJECT, Some(&made), "idle");
        added.await.expect("a thread");
        program.kill().await.expect("the program ends");
    };
    *shop.server.meanwhile.lock().expect("lock") = Some(Box::pin(meanwhile));

    let exit = shop.remove().await;
    assert_eq!(exit["_tag"], "Failure", "{exit}");
    assert!(Path::new(&shop.made).join("api/.git").exists());
    Ok(())
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_program_that_the_command_leaves_running_keeps_the_folder() -> Result<()> {
    let command = "cd \"$T3_WORKTREE_PROJECT_PATH\" && \
        { sleep 60 </dev/null >/dev/null 2>&1 & echo $! > \"$T3_PROJECT_ROOT/../pid\"; }";
    let shop = shop(false, &[("remove", command)]).await?;
    let exit = shop.remove().await;
    let there = Path::new(&shop.made).join("api/.git").exists();
    shop.server.sh("kill \"$(cat pid)\"")?;
    assert_eq!(exit["_tag"], "Failure", "{exit}");
    assert!(shop.ran() && there);
    Ok(())
}

#[tokio::test]
async fn a_removal_sees_the_repository_added_while_it_waited() -> Result<()> {
    let shop = shop(false, &[]).await?;
    let server = &shop.server;
    repository(server, "shop/web")?;
    server.sh("mkfifo started go; \
         printf '#!/bin/sh\\necho > \"%s/started\"\\nread line < \"%s/go\"\\necho work > work\\n' \
           \"$PWD\" \"$PWD\" > shop/web/.git/hooks/post-checkout; \
         chmod +x shop/web/.git/hooks/post-checkout")?;
    let payload = json!({
        "title": "t", "projectId": PROJECT, "worktreePath": shop.made, "branch": "task",
    });
    let bound = server.store.write(move |tx| {
        tx.run(
            "INSERT INTO orchestration_v2_projection_threads
               (thread_id, project_id, title, default_provider, runtime_mode,
                interaction_mode, created_at, updated_at, payload_json)
             VALUES ('thread:add', ?1, 't', 'claudeAgent', 'full-access', 'default', 'x', 'x', ?2)",
            [PROJECT, &payload.to_string()],
        )
    });
    bound.await?;

    let web = format!("{}/shop/web", server.root);
    let add = json!({ "threadId": "thread:add", "repositoryPath": web });
    let add = server.call("workspace.addTaskFolderRepository", add);
    let meanwhile = async {
        started(server).await?;
        let unbound = server
            .store
            .write(|tx| tx.run("DELETE FROM orchestration_v2_projection_threads", []));
        unbound.await?;
        let release = async {
            let_the_others_wait(server).await?;
            go_on(server).await
        };
        let (removed, released) = tokio::join!(shop.remove(), release);
        released?;
        anyhow::Ok(removed)
    };
    let (added, removed) = tokio::join!(add, meanwhile);
    let removed = removed?;
    assert_eq!(added["_tag"], "Success", "{added}");
    assert_eq!(removed["_tag"], "Failure", "{removed}");

    let checkout = format!("{}/web", shop.made);
    assert!(Path::new(&checkout).join("work").exists());
    let payload = json!({ "worktreePath": checkout });
    let recorded = server.call("workspace.taskFolder", payload).await;
    let repositories = recorded["value"]["taskFolder"]["repositories"].to_string();
    assert!(repositories.contains(&checkout), "{recorded}");
    Ok(())
}

#[tokio::test]
async fn a_launch_is_not_taken_back_under_another_thread() -> Result<()> {
    let server = Server::new(json!({})).await?;
    repository(&server, "shop/app")?;
    repository(&server, "shop/lib")?;
    let lib = json!([{ "path": format!("{}/shop/lib", server.root), "name": "lib" }]);
    server.project(PROJECT, "shop/app", &lib).await?;
    let wanted = WantedWorktree {
        base_ref: "main".to_owned(),
        branch: Some("task".to_owned()),
        ..WantedWorktree::default()
    };
    let attempt = server.launches.begin(
        &ThreadId::new("thread:launch")?,
        &ProjectId::new(PROJECT)?,
        wanted,
    );
    let made = attempt
        .create()
        .await
        .map_err(|it| anyhow::anyhow!("{it}"))?;
    let lib = Path::new(&made.path).with_file_name("lib");
    let lib = lib.to_string_lossy().into_owned();
    // Beside the project folder, inside the task folder.
    add_thread(&server.store, "thread:other", PROJECT, Some(&lib), "idle").await?;
    std::fs::write(format!("{lib}/work"), "work")?;

    assert!(!attempt.discard().await);
    assert!(Path::new(&lib).join("work").exists());
    Ok(())
}

#[tokio::test]
async fn a_found_repository_that_is_left_out_keeps_its_branch() -> Result<()> {
    let server = Server::new(json!({})).await?;
    repository(&server, "shop")?;
    repository(&server, "shop/web")?;
    server.sh(
        "printf '#!/bin/sh\\ngit commit -q --allow-empty -m only-here\\nexit 1\\n' \
           > shop/web/.git/hooks/post-checkout; chmod +x shop/web/.git/hooks/post-checkout",
    )?;
    server.project(PROJECT, "shop", &json!([])).await?;
    let wanted = WantedWorktree {
        base_ref: "main".to_owned(),
        branch: Some("task".to_owned()),
        discovered_optional: true,
        ..WantedWorktree::default()
    };
    let attempt = server.launches.begin(
        &ThreadId::new("thread:launch")?,
        &ProjectId::new(PROJECT)?,
        wanted,
    );
    attempt
        .create()
        .await
        .map_err(|it| anyhow::anyhow!("{it}"))?;
    let last = server.output("git -C shop/web log -1 --format=%s task")?;
    assert_eq!(last.trim(), "only-here");
    Ok(())
}

#[tokio::test]
async fn a_client_that_may_not_run_commands_starts_none() -> Result<()> {
    let shop = shop(false, &[("remove", REMOVE_ALL), ("create", "exit 1")]).await?;
    let server = &shop.server;
    let reads = ["orchestration:read"];
    let payload = create(&shop.project, "other");
    let made = server.call_as(&reads, "vcs.createWorktree", payload).await;
    assert_eq!(made["_tag"], "Failure", "{made}");
    assert!(!shop.ran());

    let payload = json!({ "cwd": shop.project, "path": shop.made, "force": true });
    let removed = server.call_as(&reads, "vcs.removeWorktree", payload).await;
    assert_eq!(removed["_tag"], "Success", "{removed}");
    assert!(!shop.ran());
    Ok(())
}

#[tokio::test]
async fn work_that_came_while_the_command_waited_for_its_turn_stays() -> Result<()> {
    let command = format!("{WAIT_ONCE}; {REMOVE_ALL}");
    let shop = shop(false, &[]).await?;
    let server = &shop.server;
    let second = made_path(&shop.create("second").await)?;
    lay_out(server, &shop.project, &[("remove", &command)]).await?;
    pipes(server)?;

    let meanwhile = async {
        started(server).await?;
        let release = async {
            let_the_others_wait(server).await?;
            std::fs::write(format!("{second}/plan.md"), "plan")?;
            go_on(server).await
        };
        let (removed, released) = tokio::join!(shop.remove_path(&shop.project, &second), release);
        released?;
        anyhow::Ok(removed)
    };
    let (first, removed) = tokio::join!(shop.remove(), meanwhile);
    let removed = removed?;
    assert_eq!(first["_tag"], "Success", "{first}");
    assert_eq!(removed["_tag"], "Failure", "{removed}");
    assert!(Path::new(&second).join("plan.md").exists());
    Ok(())
}

#[tokio::test]
async fn a_branch_made_while_the_command_waited_for_its_turn_stays() -> Result<()> {
    let command = format!(
        "{WAIT_ONCE}; for of in . api; do \
           git -C \"$T3_PROJECT_ROOT/$of\" worktree add -q -b \"$T3_WORKTREE_BRANCH\" \
             \"$T3_WORKTREE_PROJECT_PATH/$of\" || exit 1; done"
    );
    let shop = shop(false, &[]).await?;
    let server = &shop.server;
    lay_out(server, &shop.project, &[("create", &command)]).await?;
    pipes(server)?;

    let meanwhile = async {
        started(server).await?;
        let release = async {
            let_the_others_wait(server).await?;
            server.sh("cd shop/api; git branch second \
                 \"$(git commit-tree -m only-here -p HEAD 'HEAD^{tree}')\"")?;
            go_on(server).await
        };
        let (made, released) = tokio::join!(shop.create("second"), release);
        released?;
        anyhow::Ok(made)
    };
    let (first, second) = tokio::join!(shop.create("first"), meanwhile);
    let second = second?;
    assert_eq!(first["_tag"], "Success", "{first}");
    assert_eq!(second["_tag"], "Failure", "{second}");
    let last = server.output("git -C shop/api log -1 --format=%s second")?;
    assert_eq!(last.trim(), "only-here");
    Ok(())
}

#[tokio::test]
async fn a_launch_that_is_taken_back_keeps_the_users_branch_of_its_later_name() -> Result<()> {
    let agent = Agent::default();
    let server = Server::beside(json!({}), &[], &[&agent]).await?;
    repository(&server, "shop/app")?;
    repository(&server, "shop/lib")?;
    server.sh("git -C shop/lib branch mine")?;
    let lib = json!([{ "path": format!("{}/shop/lib", server.root), "name": "lib" }]);
    server.project(PROJECT, "shop/app", &lib).await?;
    // The project's command checks out its own folder and leaves `lib` out.
    let create = "git -C \"$T3_PROJECT_ROOT\" worktree add -q -b \"$T3_WORKTREE_BRANCH\" \
        \"$T3_WORKTREE_PROJECT_PATH\"";
    let app = format!("{}/shop/app", server.root);
    lay_out(&server, &app, &[("create", create)]).await?;
    let wanted = WantedWorktree {
        base_ref: "main".to_owned(),
        branch: Some("task".to_owned()),
        ..WantedWorktree::default()
    };
    let attempt = server.launches.begin(
        &ThreadId::new("thread:launch")?,
        &ProjectId::new(PROJECT)?,
        wanted,
    );
    let made = attempt
        .create()
        .await
        .map_err(|it| anyhow::anyhow!("{it}"))?;
    // Free in every checkout the folder has, so the thread's branch takes it.
    let renamed = server.launches.rename_branch(&made.path, "task", "mine");
    let renamed = renamed.await.map_err(|it| anyhow::anyhow!("{it}"))?;
    assert_eq!(renamed, "mine");
    attempt.branch_renamed(&renamed);

    assert!(attempt.discard().await);
    server.sh("git -C shop/lib rev-parse -q --verify mine >/dev/null")?;
    Ok(())
}

/// The turn can change every checkout of its task folder.
#[tokio::test]
async fn a_switch_beside_the_thread_waits_for_a_turn_that_starts() -> Result<()> {
    let shop = shop(false, &[]).await?;
    let (server, api) = (&shop.server, format!("{}/api", shop.made));
    server.sh("git -C shop/api branch other")?;
    let project: ProjectId = serde_json::from_value(json!(PROJECT))?;
    let turn = server.leases.start_turn(&project, Some(&shop.made)).await;
    let turn = turn.map_err(|error| anyhow::anyhow!("{error}"))?;
    let payload = json!({ "cwd": api, "refName": "other" });
    let mut switch = std::pin::pin!(server.call("vcs.switchRef", payload));
    tokio::select! {
        biased;
        early = switch.as_mut() => panic!("{early}"),
        waited = let_the_others_wait(server) => waited?,
    }
    drop(turn);
    let switched = switch.await;
    assert_eq!(switched["_tag"], "Success", "{switched}");
    assert_eq!(
        server.output(&format!("git -C {api} branch --show-current"))?,
        "other\n"
    );
    Ok(())
}
