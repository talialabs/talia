//! A checkout in which a run works is not switched, and a worktree that is still
//! used is not removed.

use std::path::Path;
use std::sync::{Arc, Mutex};

use anyhow::Result;
use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{Feature, Registry};
use talia_kernel::{BaselineInput, Cause, CheckpointScopes, RootScopeInput};
use talia_model::CheckpointScope;
use talia_store::Query as _;

use crate::fixture::{Server, add_thread};
use crate::task_losses::let_the_others_wait;

async fn server() -> Result<Server> {
    let server = Server::new(json!({})).await?;
    server.sh(
        "git init -q repo; cd repo; git commit -q --allow-empty -m one; git branch other; \
               git branch third; git worktree add -q ../wt third; mkdir inside; \
               git init -q nested",
    )?;
    server.project("project", "repo", &json!([])).await?;
    server.project("inside", "repo/inside", &json!([])).await?;
    server.project("nested", "repo/nested", &json!([])).await?;
    Ok(server)
}

async fn switched(server: &Server) -> Value {
    switched_in(server, "repo").await
}

async fn switched_in(server: &Server, folder: &str) -> Value {
    let cwd = format!("{}/{folder}", server.root);
    let payload = json!({ "cwd": cwd, "refName": "other" });
    let exit = server.call("vcs.switchRef", payload).await;
    match exit["cause"][0]["error"]["detail"].as_str() {
        Some(detail) => detail.into(),
        None => exit["value"]["refName"].clone(),
    }
}

const BUSY: &str = "'Works' is still working in this checkout. Wait for it to finish, or use a \
                    worktree for a separate branch.";

#[tokio::test]
async fn a_run_in_the_project_folder_keeps_its_branch() -> Result<()> {
    let server = server().await?;
    server.thread("Works", "project", None, "running").await?;
    assert_eq!(switched(&server).await, BUSY);
    Ok(())
}

#[tokio::test]
async fn so_does_one_in_a_folder_inside() -> Result<()> {
    let server = server().await?;
    server.thread("Works", "inside", None, "waiting").await?;
    assert_eq!(switched(&server).await, BUSY);
    Ok(())
}

/// The project's record does not list it: that is read from the disk later.
#[tokio::test]
async fn a_run_in_the_project_keeps_the_branch_of_a_repository_just_cloned_into_it() -> Result<()> {
    let server = server().await?;
    server.sh(
        "ln -s repo alias; cd repo/nested; git commit -q --allow-empty -m one; git branch other",
    )?;
    server.thread("Works", "project", None, "running").await?;
    assert_eq!(switched_in(&server, "repo/nested").await, BUSY);
    assert_eq!(switched_in(&server, "alias/nested").await, BUSY);
    Ok(())
}

/// The thread's worktree is the project's folder, beside the other checkouts.
#[tokio::test]
async fn a_run_in_a_task_folder_keeps_the_branch_of_every_checkout_in_it() -> Result<()> {
    let server = server().await?;
    server.sh(
        "for each in tasks/one tasks/two; do mkdir -p $each/app; for part in app/web api; do \
         git init -q $each/$part; git -C $each/$part commit -q --allow-empty -m one; \
         git -C $each/$part branch other; done; done",
    )?;
    for task in ["one", "two"] {
        let root = format!("{}/tasks/{task}", server.root);
        let made = server.store.write(move |tx| {
            tx.run(
                "INSERT INTO task_folders (root, real_root, project_id, project_root, anchor,
                   project_path, project_is_worktree, created_at)
                 VALUES (?1, ?1, 'project', 'x', 'x', ?1 || '/app', 0, 'x')",
                [root],
            )
        });
        made.await.map_err(|error: talia_store::Error| error)?;
    }
    let worktree = format!("{}/tasks/one/app", server.root);
    let thread = server.thread("Works", "project", Some(&worktree), "running");
    thread.await?;
    assert_eq!(switched_in(&server, "tasks/one/api").await, BUSY);
    assert_eq!(switched_in(&server, "tasks/one/app/web").await, BUSY);
    assert_eq!(switched_in(&server, "tasks/two/api").await, "other");
    Ok(())
}

/// In the project's folder and in a repository inside it, which the turn can
/// change as well.
#[tokio::test]
async fn a_switch_waits_for_a_turn_that_starts_and_then_sees_its_run() -> Result<()> {
    let server = server().await?;
    server.sh(
        "for each in repo/nested free; do git init -q $each; cd $each; \
         git commit -q --allow-empty -m one; git branch -f other; cd \"$OLDPWD\"; done",
    )?;
    let project = serde_json::from_str("\"project\"")?;
    let turn = { server.leases.start_turn(&project, None).await }
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    let mut switches = std::pin::pin!(async {
        tokio::join!(switched(&server), switched_in(&server, "repo/nested"))
    });
    // The same work, twice, where no turn starts.
    let free = async {
        for _ in 0..2 {
            assert_eq!(switched_in(&server, "free").await, "other");
        }
    };
    tokio::select! {
        biased;
        early = switches.as_mut() => panic!("{early:?}"),
        () = free => {}
    }
    assert_eq!(
        server.output("git -C repo branch --show-current")?,
        "main\n"
    );
    let nested = server.output("git -C repo/nested branch --show-current")?;
    assert_eq!(nested, "main\n");
    server.thread("Works", "project", None, "running").await?;
    drop(turn);
    assert_eq!(switches.await, (BUSY.into(), BUSY.into()));
    Ok(())
}

/// The turn can change the branch of all of it.
#[tokio::test]
async fn a_switch_waits_for_a_turn_that_starts_in_a_folder_of_its_checkout() -> Result<()> {
    let server = server().await?;
    server.sh("mkdir repo/sub")?;
    let project = serde_json::from_str("\"project\"")?;
    let sub = format!("{}/repo/sub", server.root);
    let turn = { server.leases.start_turn(&project, Some(&sub)).await }
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    let mut switch = std::pin::pin!(switched(&server));
    tokio::select! {
        biased;
        early = switch.as_mut() => panic!("{early}"),
        waited = let_the_others_wait(&server) => waited?,
    }
    drop(turn);
    assert_eq!(switch.await, "other");
    Ok(())
}

#[tokio::test]
async fn others_do_not_matter() -> Result<()> {
    let server = server().await?;
    let worktree = format!("{}/wt", server.root);
    server.thread("Rests", "project", None, "completed").await?;
    server.thread("Waits", "project", None, "queued").await?;
    server
        .thread("Elsewhere", "project", Some(&worktree), "running")
        .await?;
    server
        .thread("Own repository", "nested", None, "running")
        .await?;
    assert_eq!(switched(&server).await, "other");
    Ok(())
}

#[tokio::test]
async fn a_worktree_that_another_server_uses_is_not_removed() -> Result<()> {
    let server = Server::new(json!({})).await?;
    server.sh(
        "git init -q repo; cd repo; git commit -q --allow-empty -m one; \
               git worktree add -q ../shared; git worktree add -q ../own",
    )?;
    let remove = async |name: &str| {
        let payload = json!({
            "cwd": format!("{}/repo", server.root),
            "path": format!("{}/{name}", server.root),
            "force": true,
        });
        server.call("vcs.removeWorktree", payload).await
    };
    let refused = remove("shared").await;
    // The app shows the message, and only the start of a long one.
    assert_eq!(
        refused["cause"][0]["error"],
        json!({
            "_tag": "EnvironmentAuthorizationError",
            "message": "The worktree is also used by the server that this data was imported \
                        from. Remove it there.",
            "requiredScope": "source-control:write",
        })
    );
    let there = |name: &str| std::path::Path::new(&server.root).join(name).exists();
    assert!(there("shared"));
    assert_eq!(remove("own").await["_tag"], "Success");
    assert!(!there("own"));
    Ok(())
}

/// A repository whose `main` is pushed, and a worktree of a new branch.
const WITH_WORKTREE: &str = "git init -q --bare origin.git; git init -q repo; cd repo; \
     echo a > a; git add a; git commit -q -m one; git remote add origin ../origin.git; \
     git push -q -u origin main; git worktree add -q -b feature ../wt";

async fn with_worktree() -> Result<Server> {
    let server = Server::new(json!({})).await?;
    server.sh(WITH_WORKTREE)?;
    Ok(server)
}

/// What the app asks for after "Delete the worktree too?": it always forces.
/// The refusal, or nothing.
pub async fn removed(server: &Server, path: &str) -> Option<String> {
    let payload = json!({
        "cwd": format!("{}/repo", server.root),
        "path": format!("{}/{path}", server.root),
        "force": true,
    });
    let exit = server.call("vcs.removeWorktree", payload).await;
    let error = &exit["cause"][0]["error"];
    let said = error["message"].as_str().or(error["detail"].as_str());
    (exit["_tag"] != "Success").then(|| said.unwrap_or("no reason").to_owned())
}

/// The detail is upstream's, and so is that the reason is a text.
#[tokio::test]
async fn a_removal_that_fails_leaves_the_worktree_and_says_why() -> Result<()> {
    let server = with_worktree().await?;
    server.sh(
        "echo shut >> repo/.git/info/exclude; mkdir wt/shut; echo x > wt/shut/x; chmod 555 wt/shut",
    )?;
    let tree = format!("{}/wt", server.root);
    let payload = json!({ "cwd": format!("{}/repo", server.root), "path": tree, "force": true });
    let exit = server.call("vcs.removeWorktree", payload).await;
    server.sh("chmod 755 wt/shut")?;
    let error = &exit["cause"][0]["error"];
    let detail = format!("fatal: failed to delete '{tree}'");
    assert_eq!(error["detail"], json!(detail), "{exit}");
    let why = error["cause"].as_str().unwrap_or_default();
    assert!(why.contains("denied"), "{exit}");
    assert!(there(&server, "wt/a") && there(&server, "wt/.git") && there(&server, "wt/shut/x"));
    Ok(())
}

fn there(server: &Server, name: &str) -> bool {
    std::path::Path::new(&server.root).join(name).exists()
}

#[tokio::test]
async fn work_that_is_only_in_a_worktree_keeps_it() -> Result<()> {
    let reasons = [
        ("echo b > a", "changes that are not committed"),
        ("echo b > b", "changes that are not committed"),
        ("echo b > b; git add b", "changes that are not committed"),
        (
            "git checkout -q --detach; git commit -q --allow-empty -m 2",
            "1 commit that is on no branch",
        ),
        (
            "git checkout -q --detach; git commit -q --allow-empty -m 2; \
             git commit -q --allow-empty -m 3",
            "2 commits that are on no branch",
        ),
    ];
    for (work, reason) in reasons {
        let server = with_worktree().await?;
        server.sh(&format!("cd wt; {work}"))?;
        let refused = removed(&server, "wt").await.unwrap_or_default();
        assert!(refused.contains(reason), "{work}: {refused}");
        assert!(there(&server, "wt/a"), "{work}");
    }
    Ok(())
}

#[tokio::test]
async fn work_that_is_elsewhere_too_does_not() -> Result<()> {
    let kept_elsewhere = [
        "true",
        "git commit -q --allow-empty -m two; git push -q origin feature",
        "git commit -q --allow-empty -m two",
        "git checkout -q --detach; git commit -q --allow-empty -m two; git tag kept",
        "git checkout -q --detach; git commit -q --allow-empty -m two; git push -q origin HEAD:refs/heads/x",
        "echo out > .git-ignored; echo .git-ignored >> \"$(git rev-parse --git-common-dir)/info/exclude\"",
    ];
    for work in kept_elsewhere {
        let server = with_worktree().await?;
        server.sh(&format!("cd wt; {work}"))?;
        assert_eq!(removed(&server, "wt").await, None, "{work}");
        assert!(!there(&server, "wt"), "{work}");
        // What was committed stays in the repository.
        server.sh("cd repo; git rev-parse -q --verify feature > /dev/null")?;
    }
    Ok(())
}

/// The usual end of a pull request: its commits are on no remote any more, and
/// `main` has them as another one. The branch still has them.
#[tokio::test]
async fn a_worktree_goes_after_its_branch_was_squashed_and_pruned() -> Result<()> {
    let server = with_worktree().await?;
    server.sh(
        "cd wt; echo b > b; git add b; git commit -q -m two; echo c > b; git commit -q -a -m three; \
         git push -q -u origin feature; cd ../repo; git merge -q --squash feature > /dev/null; \
         git commit -q -m squashed; git push -q origin main; \
         git push -q origin --delete feature; git fetch -q --prune; \
         test -z \"$(git branch -r --list origin/feature)\"; \
         test \"$(git rev-list --count feature --not --remotes main)\" = 2",
    )?;
    assert_eq!(removed(&server, "wt").await, None);
    assert!(!there(&server, "wt"));
    server.sh("cd repo; test \"$(git show feature:b)\" = c")?;
    Ok(())
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_worktree_in_which_a_program_runs_is_not_removed() -> Result<()> {
    let server = with_worktree().await?;
    server.sh("mkdir wt/empty")?;
    // As the agent of a server that this one knows nothing of.
    let mut program = std::process::Command::new("sleep")
        .arg("600")
        .current_dir(format!("{}/wt/empty", server.root))
        .spawn()?;
    let refused = removed(&server, "wt").await;
    program.kill()?;
    program.wait()?;
    let refused = refused.unwrap_or_default();
    let expected = format!(
        "`sleep` (process {}) still runs in the worktree",
        program.id()
    );
    assert!(refused.contains(&expected), "{refused}");
    assert!(there(&server, "wt/a"));
    assert_eq!(removed(&server, "wt").await, None);
    Ok(())
}

/// A stopped agent takes its time to end. A thread that came meanwhile counts.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_thread_that_comes_while_a_program_ends_keeps_it() -> Result<()> {
    let server = with_worktree().await?;
    let worktree = format!("{}/wt", server.root);
    let mut program = std::process::Command::new("sleep")
        .arg("600")
        .current_dir(&worktree)
        .spawn()?;
    let store = server.store.clone();
    let meanwhile = Box::pin(async move {
        let thread = add_thread(&store, "Late", "project", Some(&worktree), "running");
        thread.await.expect("a thread");
        program.kill().expect("killed");
        program.wait().expect("ended");
    });
    *server.meanwhile.lock().expect("lock") = Some(meanwhile);
    let refused = removed(&server, "wt").await;
    assert_eq!(
        refused.as_deref(),
        Some("The worktree is still used by a thread.")
    );
    assert!(there(&server, "wt/a"));
    Ok(())
}

/// A link that leads to the worktree of another server does not hide it, and
/// what links inside a worktree lead to stays.
#[tokio::test]
async fn links_are_not_followed() -> Result<()> {
    let server = with_worktree().await?;
    server.sh(
        "cd repo; git worktree add -q -b shared ../shared; ln -s shared ../alias; \
         mkdir ../precious; echo kept > ../precious/file; cd ../wt; ln -s ../precious link; \
         echo link >> \"$(git rev-parse --git-common-dir)/info/exclude\"",
    )?;
    let refused = removed(&server, "alias").await.unwrap_or_default();
    assert!(refused.contains("imported from"), "{refused}");
    assert!(there(&server, "shared/a"));
    assert_eq!(removed(&server, "wt").await, None);
    assert!(there(&server, "precious/file"));
    Ok(())
}

#[tokio::test]
async fn the_threads_of_a_worktree_are_listed() -> Result<()> {
    let server = server().await?;
    server.sh("ln -s wt alias; mkdir wt/inside")?;
    let at = |name: &str| format!("{}/{name}", server.root);
    let worktrees = [
        ("Same", "wt"),
        ("Inside", "wt/inside"),
        ("By a link", "alias"),
        ("Archived", "wt"),
        ("Deleted", "wt"),
        ("Beside", "wt2"),
    ];
    for (id, folder) in worktrees {
        let folder = at(folder);
        let thread = server.thread(id, "project", Some(&folder), "completed");
        thread.await?;
    }
    server.thread("None", "project", None, "completed").await?;
    let marked = server.store.write(|tx| {
        use talia_store::Query as _;
        tx.run(
            "UPDATE orchestration_v2_projection_threads SET archived_at = 'x' WHERE thread_id = 'Archived'",
            [],
        )?;
        tx.run(
            "UPDATE orchestration_v2_projection_threads SET deleted_at = 'x' WHERE thread_id = 'Deleted'",
            [],
        )
    });
    marked
        .await
        .map_err(|error: talia_store::Error| anyhow::Error::from(error))?;
    let listed = async |folder: &str| {
        let payload = json!({ "worktreePath": at(folder) });
        let exit = server
            .call("orchestration.getWorktreeThreadIds", payload)
            .await;
        let ids = exit["value"]["threadIds"].as_array().cloned();
        let ids = ids.into_iter().flatten();
        let mut ids: Vec<String> = ids.map(|id| id.as_str().unwrap_or("").to_owned()).collect();
        ids.sort();
        ids
    };
    assert_eq!(
        listed("wt").await,
        ["Archived", "By a link", "Inside", "Same"]
    );
    assert_eq!(listed("alias").await, listed("wt").await);
    assert_eq!(listed("wt/inside").await, ["Inside"]);
    assert_eq!(listed("elsewhere").await, Vec::<String>::new());
    let refused = removed(&server, "wt").await;
    assert_eq!(
        refused.as_deref(),
        Some("The worktree is still used by a thread.")
    );
    Ok(())
}

/// What the server itself does in the background.
#[derive(Clone)]
struct OwnGit(Arc<Mutex<Option<std::process::Child>>>);

impl Feature for OwnGit {
    fn name(&self) -> &'static str {
        "own git"
    }

    fn register(&self, app: &mut Registry) {
        app.provides::<dyn CheckpointScopes>(Arc::new(self.clone()));
    }
}

#[async_trait]
impl CheckpointScopes for OwnGit {
    async fn prepare_root_run_scope(&self, _: RootScopeInput) -> Result<CheckpointScope, Cause> {
        unreachable!()
    }

    async fn capture_baseline(&self, _: BaselineInput) -> Result<(), Cause> {
        unreachable!()
    }

    async fn leave_folder(&self, folder: &Path) {
        assert!(folder.ends_with("wt"), "{}", folder.display());
        if let Some(mut program) = self.0.lock().expect("lock").take() {
            program.kill().expect("it runs");
            program.wait().expect("it ends");
        }
    }
}

#[tokio::test]
async fn what_the_server_does_in_a_worktree_for_checkpoints_does_not_keep_it() -> Result<()> {
    let own = OwnGit(Arc::default());
    let server = Server::beside(json!({}), &[], &[&own]).await?;
    server.sh(WITH_WORKTREE)?;
    let mut program = std::process::Command::new("sleep");
    let program = program
        .arg("600")
        .current_dir(format!("{}/wt", server.root))
        .spawn()?;
    *own.0.lock().expect("lock") = Some(program);
    assert_eq!(removed(&server, "wt").await, None);
    assert!(!there(&server, "wt"));
    assert!(own.0.lock().expect("lock").is_none());
    Ok(())
}
