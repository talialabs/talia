//! Ways a task folder's removal or rollback could take what nobody can get
//! back: links, what arrives while it waits, and who may run the project's
//! commands.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use serde_json::{Value, json};
use talia_app::Feature;
use talia_kernel::{WantedWorktree, WorktreeAttempt};
use talia_model::{ProjectId, ThreadId};
use talia_store::Query as _;

use crate::agent_folders::Agent;
use crate::fixture::{Server, add_thread};

pub(crate) const PROJECT: &str = "project:shop";

/// The command that takes the whole task folder.
pub(crate) const REMOVE_ALL: &str = "rm -rf \"$T3_WORKTREE_ROOT\"";

/// The first run of a command waits until the test says to go on.
pub(crate) const WAIT_ONCE: &str = "if rm \"$T3_PROJECT_ROOT/../block\" 2>/dev/null; then \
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

    pub async fn create(&self, branch: &str) -> Value {
        let payload = create(&self.project, branch);
        self.server.call("vcs.createWorktree", payload).await
    }

    /// Whether a command of the project was started.
    pub fn ran(&self) -> bool {
        Path::new(&self.server.root).join("ran").exists()
    }
}

pub(crate) fn create(project: &str, branch: &str) -> Value {
    json!({ "cwd": project, "refName": "main", "newRefName": branch, "path": null })
}

pub(crate) fn made_path(exit: &Value) -> Result<String> {
    let path = exit["value"]["worktree"]["path"].as_str();
    Ok(path
        .with_context(|| format!("no worktree: {exit}"))?
        .to_owned())
}

pub(crate) fn repository(server: &Server, folder: &str) -> Result<()> {
    server.sh(&format!(
        "git init -q {folder} && git -C {folder} commit -q --allow-empty -m first"
    ))
}

/// Writes and approves the project's commands. Each says that it ran.
pub(crate) async fn lay_out(
    server: &Server,
    project: &str,
    commands: &[(&str, &str)],
) -> Result<()> {
    lay_out_for(server, PROJECT, project, commands).await
}

/// [`lay_out`] for the project `id`, in the folder `project`.
pub(crate) async fn lay_out_for(
    server: &Server,
    id: &str,
    project: &str,
    commands: &[(&str, &str)],
) -> Result<()> {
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
    let payload = json!({ "projectId": id, "approvals": approvals });
    let exit = server
        .call("workspace.approveLayoutCommands", payload)
        .await;
    anyhow::ensure!(exit["_tag"] == "Success", "{exit}");
    Ok(())
}

/// The project folder is a repository itself, or `plain`.
pub(crate) async fn shop(plain: bool, commands: &[(&str, &str)]) -> Result<Shop> {
    shop_beside(plain, commands, &[]).await
}

/// [`shop`] next to features of the test's own.
async fn shop_beside(
    plain: bool,
    commands: &[(&str, &str)],
    others: &[&dyn Feature],
) -> Result<Shop> {
    let server = Server::beside(json!({}), &[], others).await?;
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
pub(crate) async fn let_the_others_wait(server: &Server) -> Result<()> {
    let until = Instant::now() + Duration::from_secs(1);
    while Instant::now() < until {
        let nothing = server.store.read(|_| Ok::<_, talia_store::Error>(()));
        nothing.await?;
    }
    Ok(())
}

/// Returns when the command of [`WAIT_ONCE`] or a hook waits.
pub(crate) async fn started(server: &Server) -> Result<()> {
    let pipe = Path::new(&server.root).join("started");
    tokio::task::spawn_blocking(move || std::fs::read_to_string(pipe)).await??;
    Ok(())
}

pub(crate) async fn go_on(server: &Server) -> Result<()> {
    let pipe = Path::new(&server.root).join("go");
    tokio::task::spawn_blocking(move || std::fs::write(pipe, "go\n")).await??;
    Ok(())
}

pub(crate) fn pipes(server: &Server) -> Result<()> {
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

/// What stays with the command ends with it. This one has a session of its own.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_program_that_left_the_command_keeps_the_folder() -> Result<()> {
    // The command ends only once the program has left: before that it is ended too.
    let command = "cd \"$T3_WORKTREE_PROJECT_PATH\" && \
        export OUT=\"$T3_PROJECT_ROOT/..\" && mkfifo \"$OUT/left\" && \
        { setsid sh -c 'echo $$ > \"$OUT/pid\"; echo > \"$OUT/left\"; exec sleep 60' \
            </dev/null >/dev/null 2>&1 & read -r _ < \"$OUT/left\"; }";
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

/// The project's command cannot be told to leave a checkout that a person
/// locked, so it is not run.
#[tokio::test]
async fn the_remove_command_is_left_out_while_a_checkout_is_locked() -> Result<()> {
    let shop = shop(false, &[("remove", REMOVE_ALL)]).await?;
    let api = format!("{}/api", shop.made);
    shop.server.sh(&format!(
        "git -C shop/api worktree lock --reason mine {api}"
    ))?;

    let removed = shop.remove().await;
    assert_eq!(removed["_tag"], "Failure", "{removed}");
    let why = removed["cause"][0]["error"]["message"].as_str();
    let why = why.context("a sentence")?;
    assert!(
        why.contains("locked, so it stays. Lock reason: mine"),
        "{why}"
    );
    assert!(!why.contains("-f -f"), "{why}");
    assert!(
        why.ends_with("The project's remove command was not run."),
        "{why}"
    );
    assert!(!shop.ran());
    assert!(Path::new(&api).join(".git").is_file());
    Ok(())
}

/// A create command that locks what it makes keeps its teardown.
#[tokio::test]
async fn the_lock_of_the_projects_own_command_leaves_its_remove_command() -> Result<()> {
    let shop = shop(false, &[]).await?;
    let locked = CHECK_OUT.replace("worktree add", "worktree add --lock");
    let unlock = "for of in api .; do git -C \"$T3_PROJECT_ROOT/$of\" worktree remove -f -f \
        \"$T3_WORKTREE_PROJECT_PATH/$of\"; done";
    let commands = [("create", locked.as_str()), ("remove", unlock)];
    lay_out(&shop.server, &shop.project, &commands).await?;
    let second = made_path(&shop.create("second").await)?;

    let removed = shop.remove_path(&shop.project, &second).await;
    assert_eq!(removed["_tag"], "Success", "{removed}");
    let ran = std::fs::read_to_string(format!("{}/ran", shop.server.root))?;
    assert_eq!(ran, "create\nremove\n");
    assert!(!Path::new(&second).exists());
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
async fn a_repository_that_the_project_holds_as_a_gitlink_goes_with_its_folder() -> Result<()> {
    let server = Server::new(json!({})).await?;
    repository(&server, "shop")?;
    repository(&server, "shop/api")?;
    // Without `.gitmodules`: a repository that was added by mistake, or kept so.
    server.sh("git -C shop add api 2>/dev/null; git -C shop commit -qm api")?;
    server.project(PROJECT, "shop", &json!([])).await?;
    let project = format!("{}/shop", server.root);
    let made = server.call("vcs.createWorktree", create(&project, "task"));
    let made = made_path(&made.await)?;
    let api = Path::new(&made).join("api");
    assert!(api.join(".git").is_file());
    let remove = async || {
        let payload = json!({ "cwd": project, "path": made, "force": true });
        server.call("vcs.removeWorktree", payload).await
    };

    // A file of the user's own keeps the project's checkout; the repository's
    // goes, and its gitlink reads as deleted from then on.
    std::fs::write(format!("{made}/notes.md"), "mine")?;
    let removed = remove().await;
    assert_eq!(removed["_tag"], "Failure", "{removed}");
    assert!(!api.exists());

    // git says nothing of files where such a checkout was.
    std::fs::create_dir(&api)?;
    std::fs::write(api.join("plan.md"), "plan")?;
    std::fs::remove_file(format!("{made}/notes.md"))?;
    let removed = remove().await;
    assert_eq!(removed["_tag"], "Failure", "{removed}");
    assert!(api.join("plan.md").exists());

    std::fs::remove_dir_all(&api)?;
    let removed = remove().await;
    assert_eq!(removed["_tag"], "Success", "{removed}");
    assert!(!Path::new(&made).exists());
    Ok(())
}

/// Checks out each repository where the thread's branch belongs.
pub(crate) const CHECK_OUT: &str = "for of in . api; do \
    git -C \"$T3_PROJECT_ROOT/$of\" worktree add -q -b \"$T3_WORKTREE_BRANCH\" \
      \"$T3_WORKTREE_PROJECT_PATH/$of\" || exit 1; done";

fn launch(server: &Server, wanted: WantedWorktree) -> Result<Arc<dyn WorktreeAttempt>> {
    Ok(server.launches.begin(
        &ThreadId::new("thread:launch")?,
        &ProjectId::new(PROJECT)?,
        wanted,
    ))
}

fn wanted(branch: &str) -> WantedWorktree {
    WantedWorktree {
        base_ref: "main".to_owned(),
        branch: Some(branch.to_owned()),
        ..WantedWorktree::default()
    }
}

#[tokio::test]
async fn a_folder_that_is_taken_back_gets_the_projects_remove_command() -> Result<()> {
    // A launch reads its thread before it runs a command of the project.
    let agent = Agent::default();
    let commands = [("create", "exit 1"), ("remove", "true")];
    let shop = shop_beside(false, &commands, &[&agent]).await?;
    let server = &shop.server;
    let ran = Path::new(&server.root).join("ran");

    // The create command failed: what it may have started is taken down.
    let made = shop.create("second").await;
    assert_eq!(made["_tag"], "Failure", "{made}");
    assert_eq!(std::fs::read_to_string(&ran)?, "create\nremove\n");

    // So is what a launch made and then gives up, also when the command
    // deletes the checkouts as files: their branches go all the same.
    std::fs::remove_file(&ran)?;
    let commands = [("create", CHECK_OUT), ("remove", REMOVE_ALL)];
    lay_out(server, &shop.project, &commands).await?;
    let attempt = launch(server, wanted("third"))?;
    let made = attempt.create().await;
    let made = made.map_err(|it| anyhow::anyhow!("{it}"))?;
    assert!(attempt.discard().await);
    assert!(!Path::new(&made.path).exists());
    assert_eq!(std::fs::read_to_string(&ran)?, "create\nremove\n");
    for repository in ["shop", "shop/api"] {
        let left = server.output(&format!("git -C {repository} branch --list third"))?;
        assert_eq!(left, "", "{repository}");
    }
    Ok(())
}

#[tokio::test]
async fn an_agent_that_lost_full_access_while_its_launch_waited_starts_nothing() -> Result<()> {
    let command = format!("{WAIT_ONCE}; {CHECK_OUT}");
    let agent = Agent::default();
    let server = &Server::beside(json!({}), &[], &[&agent]).await?;
    repository(server, "shop")?;
    repository(server, "shop/api")?;
    server.project(PROJECT, "shop", &json!([])).await?;
    let project = format!("{}/shop", server.root);
    lay_out(server, &project, &[("create", &command)]).await?;
    pipes(server)?;
    let asked = WantedWorktree {
        asked_by: Some(ThreadId::new("thread:asker")?),
        ..wanted("second")
    };
    let attempt = launch(server, asked)?;

    let meanwhile = async {
        started(server).await?;
        let release = async {
            let_the_others_wait(server).await?;
            agent.demoted.store(true, Ordering::Relaxed);
            go_on(server).await
        };
        let (made, released) = tokio::join!(attempt.create(), release);
        released?;
        anyhow::Ok(made)
    };
    let first = server.call("vcs.createWorktree", create(&project, "first"));
    let (first, second) = tokio::join!(first, meanwhile);
    assert_eq!(first["_tag"], "Success", "{first}");
    let refused = second?.err().context("the command ran")?.to_string();
    assert!(refused.contains("Full access"), "{refused}");
    let ran = std::fs::read_to_string(Path::new(&server.root).join("ran"))?;
    assert_eq!(ran, "create\n");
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

/// The undo can make every checkout of the task folder again. That a commit
/// waits too is tested with the leases.
#[tokio::test]
async fn a_switch_and_a_pull_beside_the_thread_wait_for_an_undo() -> Result<()> {
    let shop = shop(false, &[]).await?;
    let (server, api) = (&shop.server, format!("{}/api", shop.made));
    server.sh("git -C shop/api branch other")?;
    for (branch, restores_files) in [("other", true), ("task", false)] {
        let undo = server.leases.undo(&shop.made, restores_files).await;
        let payload = json!({ "cwd": api, "refName": branch });
        let mut switch = std::pin::pin!(server.call("vcs.switchRef", payload));
        let mut pull = std::pin::pin!(server.call("vcs.pull", json!({ "cwd": api })));
        tokio::select! {
            biased;
            early = switch.as_mut() => panic!("{early}"),
            early = pull.as_mut() => panic!("{early}"),
            waited = let_the_others_wait(server) => waited?,
        }
        drop(undo);
        let (switched, _pulled) = tokio::join!(switch, pull);
        assert_eq!(switched["_tag"], "Success", "{switched}");
        assert_eq!(
            server.output(&format!("git -C {api} branch --show-current"))?,
            format!("{branch}\n")
        );
    }
    Ok(())
}

/// The undo puts one back that somebody checked out in the folder since, too.
#[tokio::test]
async fn a_switch_in_a_later_checkout_waits_for_an_undo() -> Result<()> {
    let shop = shop(false, &[]).await?;
    let (server, late) = (&shop.server, format!("{}/web", shop.made));
    repository(server, "shop/web")?;
    server.sh(&format!(
        "git -C shop/web branch other; git -C shop/web worktree add -q -b task '{late}'"
    ))?;
    let undo = server.leases.undo(&shop.made, true).await;
    let payload = json!({ "cwd": late, "refName": "other" });
    let mut switch = std::pin::pin!(server.call("vcs.switchRef", payload));
    tokio::select! {
        biased;
        early = switch.as_mut() => panic!("{early}"),
        waited = let_the_others_wait(server) => waited?,
    }
    drop(undo);
    let switched = switch.await;
    assert_eq!(switched["_tag"], "Success", "{switched}");
    Ok(())
}

/// A command that waits until the test says to go on.
const WAIT: &str = "echo > \"$T3_PROJECT_ROOT/../started\"; \
    read line < \"$T3_PROJECT_ROOT/../go\"";

/// A launch whose folder the project's command made, with `remove` to take it
/// down.
async fn laid_out(
    agent: &Agent,
    remove: &str,
) -> Result<(Server, Arc<dyn WorktreeAttempt>, String)> {
    let server = Server::beside(json!({}), &[], &[agent]).await?;
    repository(&server, "shop")?;
    repository(&server, "shop/api")?;
    server.project(PROJECT, "shop", &json!([])).await?;
    let project = format!("{}/shop", server.root);
    lay_out(
        &server,
        &project,
        &[("create", CHECK_OUT), ("remove", remove)],
    )
    .await?;
    pipes(&server)?;
    let attempt = launch(&server, wanted("third"))?;
    let made = attempt.create().await;
    let made = made.map_err(|it| anyhow::anyhow!("{it}"))?;
    Ok((server, attempt, made.path))
}

#[tokio::test]
async fn a_thread_that_comes_while_the_remove_command_runs_keeps_the_folder() -> Result<()> {
    let (server, attempt, made) = laid_out(&Agent::default(), WAIT).await?;
    let meanwhile = async {
        started(&server).await?;
        add_thread(&server.store, "thread:other", PROJECT, Some(&made), "idle").await?;
        go_on(&server).await
    };
    let (removed, released) = tokio::join!(attempt.discard(), meanwhile);
    released?;
    assert!(!removed);
    assert!(Path::new(&made).join("api/.git").is_file());
    Ok(())
}

#[tokio::test]
async fn a_thread_that_comes_while_the_remove_command_waits_leaves_it_out() -> Result<()> {
    let command = format!("{WAIT_ONCE}; {CHECK_OUT}");
    let agent = Agent::default();
    let server = &Server::beside(json!({}), &[], &[&agent]).await?;
    repository(server, "shop")?;
    repository(server, "shop/api")?;
    server.project(PROJECT, "shop", &json!([])).await?;
    let project = format!("{}/shop", server.root);
    lay_out(
        server,
        &project,
        &[("create", &command), ("remove", "true")],
    )
    .await?;
    let attempt = launch(server, wanted("third"))?;
    let made = attempt.create().await;
    let made = made.map_err(|it| anyhow::anyhow!("{it}"))?.path;
    // From here on a creation holds the turn until it is let go.
    pipes(server)?;

    let meanwhile = async {
        started(server).await?;
        let join = async {
            let_the_others_wait(server).await?;
            add_thread(&server.store, "thread:other", PROJECT, Some(&made), "idle").await?;
            go_on(server).await
        };
        let (removed, joined) = tokio::join!(attempt.discard(), join);
        joined?;
        anyhow::Ok(removed)
    };
    let holder = server.call("vcs.createWorktree", create(&project, "second"));
    let (second, removed) = tokio::join!(holder, meanwhile);
    assert_eq!(second["_tag"], "Success", "{second}");
    assert!(!removed?);
    let ran = std::fs::read_to_string(Path::new(&server.root).join("ran"))?;
    assert_eq!(ran, "create\ncreate\n");
    assert!(Path::new(&made).join("api/.git").is_file());
    Ok(())
}

#[tokio::test]
async fn a_stop_leaves_a_folder_that_is_being_taken_down() -> Result<()> {
    let (server, attempt, made) = laid_out(&Agent::default(), WAIT).await?;
    let stop = async {
        started(&server).await?;
        for (_, hook) in &server.app.stop {
            anyhow::ensure!(hook().await.is_ok(), "a stop hook failed");
        }
        anyhow::Ok(())
    };
    // The command never ends by itself.
    let both = async { tokio::join!(attempt.discard(), stop) };
    let (removed, stopped) = tokio::time::timeout(Duration::from_secs(20), both).await?;
    stopped?;
    assert!(!removed);
    assert!(Path::new(&made).join("api/.git").is_file());
    let payload = json!({ "worktreePath": made });
    let recorded = server.call("workspace.taskFolder", payload).await;
    let repositories = recorded["value"]["taskFolder"]["repositories"].to_string();
    assert!(repositories.contains("/api"), "{recorded}");
    Ok(())
}

#[tokio::test]
async fn a_thread_without_a_row_starts_none_of_the_projects_commands() -> Result<()> {
    let agent = Agent::default();
    agent.missing.store(true, Ordering::Relaxed);
    let server = Server::beside(json!({}), &[], &[&agent]).await?;
    repository(&server, "shop")?;
    repository(&server, "shop/api")?;
    server.project(PROJECT, "shop", &json!([])).await?;
    let project = format!("{}/shop", server.root);
    lay_out(&server, &project, &[("create", CHECK_OUT)]).await?;
    let made = launch(&server, wanted("second"))?.create().await;
    let refused = made.err().context("the command ran")?.to_string();
    assert!(refused.contains("not permitted"), "{refused}");
    assert!(!Path::new(&server.root).join("ran").exists());
    Ok(())
}

#[tokio::test]
async fn the_users_own_worktree_that_is_away_stays_registered() -> Result<()> {
    let shop = shop(false, &[]).await?;
    let (server, made) = (&shop.server, &shop.made);
    server.sh(&format!(
        "git -C shop/api worktree add -q -b own ../../mine; mv mine away; rm -rf '{made}/api'"
    ))?;
    let removed = shop.remove().await;
    assert_eq!(removed["_tag"], "Success", "{removed}");
    let listed = server.output("git -C shop/api worktree list --porcelain")?;
    assert!(listed.contains("/mine\n"), "{listed}");
    assert!(!listed.contains(&format!("{made}/api")), "{listed}");
    Ok(())
}

#[tokio::test]
async fn what_is_staged_of_a_repository_held_as_a_gitlink_keeps_the_checkout() -> Result<()> {
    let server = Server::new(json!({})).await?;
    repository(&server, "shop")?;
    repository(&server, "shop/api")?;
    server.sh("git -C shop add api 2>/dev/null; git -C shop commit -qm api")?;
    server.project(PROJECT, "shop", &json!([])).await?;
    let project = format!("{}/shop", server.root);
    let made = server.call("vcs.createWorktree", create(&project, "task"));
    let made = made_path(&made.await)?;
    server.sh(&format!(
        "git -C '{made}/api' commit -q --allow-empty -m more; git -C '{made}' add api"
    ))?;

    let payload = json!({ "cwd": project, "path": made, "force": true });
    let removed = server.call("vcs.removeWorktree", payload).await;
    assert_eq!(removed["_tag"], "Failure", "{removed}");
    let staged = server.output(&format!("git -C '{made}' diff --cached --name-only"))?;
    assert_eq!(staged, "api\n");
    Ok(())
}

/// The hook that fails a checkout; git keeps the worktree and the branch.
fn failing_checkout(server: &Server, repository: &str, first: &str) -> Result<()> {
    server.sh(&format!(
        "printf '#!/bin/sh\\n{first}\\nexit 1\\n' > {repository}/.git/hooks/post-checkout; \
         chmod +x {repository}/.git/hooks/post-checkout"
    ))
}

fn branches(server: &Server, repository: &str) -> Result<String> {
    server.output(&format!("git -C {repository} branch --list task"))
}

/// A task folder of the plain folder `shop` that has `api` and not `web`, and
/// a thread on it.
async fn folder_without_web() -> Result<Server> {
    let server = Server::new(json!({ "newWorktreesStartFromOrigin": true })).await?;
    server.sh("mkdir shop")?;
    repository(&server, "shop/api")?;
    repository(&server, "shop/web")?;
    server.project(PROJECT, "shop", &json!([])).await?;
    let asked = WantedWorktree {
        repositories: Some(vec![format!("{}/shop/api", server.root)]),
        ..wanted("task")
    };
    let made = launch(&server, asked)?.create().await;
    let made = made.map_err(|it| anyhow::anyhow!("{it}"))?.path;
    add_thread(&server.store, "thread:add", PROJECT, Some(&made), "idle").await?;
    let branch = server.store.write(|tx| {
        tx.run(
            "UPDATE orchestration_v2_projection_threads
             SET payload_json = json_set(payload_json, '$.branch', 'task')
             WHERE thread_id = 'thread:add'",
            [],
        )
    });
    branch.await.map_err(|error: talia_store::Error| error)?;
    Ok(server)
}

async fn add_web(server: &Server) -> Value {
    let web = format!("{}/shop/web", server.root);
    let payload = json!({ "threadId": "thread:add", "repositoryPath": web });
    server
        .call("workspace.addTaskFolderRepository", payload)
        .await
}

#[tokio::test]
async fn a_repository_that_cannot_be_added_keeps_a_branch_made_meanwhile() -> Result<()> {
    let server = folder_without_web().await?;
    // The fetch of the start takes long enough for somebody to take the name.
    server.sh(
        "git init -q --bare web.git && git -C shop/web remote add origin \"$PWD/web.git\" && \
         git -C shop/web push -q -u origin HEAD",
    )?;
    server.sh(&format!(
        "printf '#!/bin/sh\\ncd {root}/shop/web\\n\
         git branch task $(git commit-tree -p HEAD -m theirs \"HEAD^{{tree}}\")\\nexit 1\\n' \
           > meanwhile; chmod +x meanwhile; \
         git -C shop/web config remote.origin.uploadpack '{root}/meanwhile'",
        root = server.root
    ))?;

    let added = add_web(&server).await;

    assert_eq!(added["_tag"], "Failure", "{added}");
    let last = server.output("git -C shop/web log -1 --format=%s task")?;
    assert_eq!(last.trim(), "theirs", "{added}");
    Ok(())
}

#[tokio::test]
async fn a_repository_that_cannot_be_added_leaves_only_a_branch_with_work() -> Result<()> {
    let server = folder_without_web().await?;
    failing_checkout(&server, "shop/web", "true")?;
    let added = add_web(&server).await;
    assert_eq!(added["_tag"], "Failure", "{added}");
    assert_eq!(branches(&server, "shop/web")?, "");

    failing_checkout(
        &server,
        "shop/web",
        "git commit -q --allow-empty -m only-here",
    )?;
    let added = add_web(&server).await;
    assert_eq!(added["_tag"], "Failure", "{added}");
    let last = server.output("git -C shop/web log -1 --format=%s task")?;
    assert_eq!(last.trim(), "only-here");
    Ok(())
}

#[tokio::test]
async fn a_folder_another_repository_fails_leaves_no_empty_branch_behind() -> Result<()> {
    let server = Server::new(json!({})).await?;
    server.sh("mkdir shop")?;
    // Found inside the project, so each would be left out; the two of `lib`
    // were added. The one inside is checked out after all the others.
    repository(&server, "shop/web")?;
    repository(&server, "lib")?;
    repository(&server, "lib/inner")?;
    let added = json!([
        { "path": format!("{}/lib", server.root), "name": "lib" },
        { "path": format!("{}/lib/inner", server.root), "name": "inner" },
    ]);
    server.project(PROJECT, "shop", &added).await?;
    failing_checkout(&server, "shop/web", "true")?;
    failing_checkout(&server, "lib/inner", "true")?;

    let made = launch(&server, wanted("task"))?.create().await;

    assert!(made.is_err());
    for repository in ["shop/web", "lib", "lib/inner"] {
        assert_eq!(branches(&server, repository)?, "", "{repository}");
    }
    Ok(())
}

/// The hook that commits on the new branch and then ends as `code` says.
fn committing_checkout(server: &Server, repository: &str, code: u8) -> Result<()> {
    let commit = format!("git commit -q --allow-empty -m only-here\\nexit {code}");
    failing_checkout(server, repository, &commit)
}

#[tokio::test]
async fn a_folder_that_is_given_up_keeps_what_a_hook_has_committed() -> Result<()> {
    let server = Server::new(json!({})).await?;
    repository(&server, "shop")?;
    repository(&server, "shop/web")?;
    repository(&server, "shop/own")?;
    repository(&server, "lib")?;
    let lib = json!([{ "path": format!("{}/lib", server.root), "name": "lib" }]);
    server.project(PROJECT, "shop", &lib).await?;
    // The project folder's and `web`'s checkouts work, `own` is found and
    // fails, `lib` was added and fails the folder.
    committing_checkout(&server, "shop", 0)?;
    committing_checkout(&server, "shop/web", 0)?;
    committing_checkout(&server, "shop/own", 1)?;
    committing_checkout(&server, "lib", 1)?;

    let made = launch(&server, wanted("task"))?.create().await;

    assert!(made.is_err());
    for repository in ["shop", "shop/web", "shop/own", "lib"] {
        let subject = format!("git -C {repository} log -1 --format=%s task");
        assert_eq!(server.output(&subject)?, "only-here\n", "{repository}");
    }
    Ok(())
}

#[tokio::test]
async fn an_error_before_git_makes_the_branch_leaves_the_one_made_meanwhile() -> Result<()> {
    let server = Server::new(json!({})).await?;
    server.sh("mkdir shop")?;
    repository(&server, "lib")?;
    // The checkout fails on its pattern file, before git is asked for a
    // branch; the fetch of the start gives somebody the time to take the name.
    server.sh(
        "echo '{\"worktreeSparsePatternsPath\":\"missing\"}' > lib/t3.json && \
         git -C lib add t3.json && git -C lib commit -q -m sparse && \
         git init -q --bare lib.git && git -C lib remote add origin \"$PWD/lib.git\" && \
         git -C lib push -q -u origin HEAD",
    )?;
    server.sh(&format!(
        "printf '#!/bin/sh\\ncd {root}/lib\\n\
         git branch task $(git commit-tree -p HEAD -m theirs \"HEAD^{{tree}}\")\\n\
         exec git-upload-pack \"$@\"\\n' > meanwhile; chmod +x meanwhile; \
         git -C lib config remote.origin.uploadpack '{root}/meanwhile'",
        root = server.root
    ))?;
    let lib = json!([{ "path": format!("{}/lib", server.root), "name": "lib" }]);
    server.project(PROJECT, "shop", &lib).await?;
    let asked = WantedWorktree {
        start_from_origin: true,
        ..wanted("task")
    };

    let made = launch(&server, asked)?.create().await;

    let refused = made.err().context("the folder was made")?.to_string();
    let last = server.output("git -C lib log -1 --format=%s task")?;
    assert_eq!(last, "theirs\n", "{refused}");
    Ok(())
}

#[tokio::test]
async fn a_launch_that_is_stopped_leaves_no_branch_in_a_found_repository() -> Result<()> {
    let server = Server::new(json!({})).await?;
    server.sh("mkdir shop; mkfifo started go")?;
    repository(&server, "shop/web")?;
    repository(&server, "shop/lib")?;
    server.project(PROJECT, "shop", &json!([])).await?;
    failing_checkout(&server, "shop/web", "true")?;
    // `lib` is still being checked out when the launch is stopped.
    let waits = format!("echo > {0}/started; read go < {0}/go", server.root);
    failing_checkout(&server, "shop/lib", &waits)?;
    let attempt = launch(&server, wanted("task"))?;

    let stop = async {
        started(&server).await?;
        let_the_others_wait(&server).await?;
        attempt.cancel();
        anyhow::Ok(())
    };
    let (made, stopped) = tokio::join!(attempt.create(), stop);
    stopped?;

    assert!(made.is_err());
    assert_eq!(branches(&server, "shop/web")?, "");
    assert_eq!(branches(&server, "shop/lib")?, "");
    Ok(())
}
