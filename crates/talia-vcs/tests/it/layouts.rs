//! The project's layout command when a task folder is made again: for whom it
//! runs, how it is ended, and what is left then.

use std::io::{BufRead as _, BufReader, Read as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, ensure};
use serde_json::{Value, json};
use talia_kernel::MissingWorktree;
use talia_model::{ProjectId, Thread};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use crate::fixture::Server;
use crate::restore::thread_at;
use crate::undo::only_attempt;

const PROJECT: &str = "project:layouts";
/// `LAYOUT_COMMAND_TIMEOUT_MS`.
const TIME_LIMIT: Duration = Duration::from_secs(600);
const PATIENCE: Duration = Duration::from_secs(20);
/// Makes the checkout and tells of it in the project's folder.
const MAKES: &str = "echo \"$T3_WORKTREE_BRANCH\" >> log.txt; git -C api worktree prune; \
    git -C api worktree add -q \"$T3_WORKTREE_PROJECT_PATH/api\" \"$T3_WORKTREE_BRANCH\"";

/// A task folder of a plain project with the repository `api`, and its thread.
/// All repositories are in the project, so the folder is the whole of it.
struct Task {
    folder: PathBuf,
    thread: Thread,
}

impl Task {
    async fn new(server: &Server, branch: &str) -> Result<Self> {
        let create = json!({
            "cwd": format!("{}/shop", server.root),
            "refName": "main", "newRefName": branch, "path": null,
        });
        let made = server.call("vcs.createWorktree", create).await;
        let made = &made["value"]["worktree"]["path"];
        let folder = made.as_str().context("made")?;
        let mut thread = thread_at("project", Some(branch), folder)?;
        thread.project_id = ProjectId::new(PROJECT)?;
        Ok(Self {
            folder: folder.into(),
            thread,
        })
    }

    fn api(&self) -> PathBuf {
        self.folder.join("api")
    }

    /// Everything of it is gone.
    fn lose(&self) -> Result<()> {
        Ok(std::fs::remove_dir_all(&self.folder)?)
    }
}

async fn project(server: &Server) -> Result<()> {
    server.sh(
        "git init -q shop/api && cd shop/api && echo 'slow.txt filter=slow' > .gitattributes \
         && for name in a slow z; do echo $name > $name.txt; done \
         && git add . && git commit -q -m first",
    )?;
    server.project(PROJECT, "shop", &json!([])).await
}

/// Writes the command to the project's file, and somebody approves it.
async fn lay_out_by(server: &Server, command: &str) -> Result<()> {
    let file = json!({ "worktreeLayout": { "create": command } });
    std::fs::write(format!("{}/shop/t3.json", server.root), file.to_string())?;
    let approve = json!({
        "projectId": PROJECT,
        "approvals": [{ "kind": "create", "command": command }],
    });
    let approved = server.call("workspace.approveLayoutCommands", approve);
    ensure!(approved.await["_tag"] == "Success");
    Ok(())
}

/// Tells when something writes a line to the pipe `name`, and what came until
/// nobody holds it any more.
fn pipe(
    server: &Server,
    name: &str,
) -> Result<(oneshot::Receiver<()>, JoinHandle<Result<String>>)> {
    server.sh(&format!("mkfifo {name}"))?;
    let path = Path::new(&server.root).join(name);
    let (up, is_up) = oneshot::channel();
    let read = tokio::task::spawn_blocking(move || {
        let mut said = BufReader::new(std::fs::File::open(path)?);
        let mut line = String::new();
        said.read_line(&mut line)?;
        let _ = up.send(());
        said.read_to_string(&mut line)?;
        Ok(line)
    });
    Ok((is_up, read))
}

/// The next checkout of `slow.txt` stops in the middle. A `frozen` git does not
/// hear that it is to end, as one that waits for a disk.
fn checkout_hangs(server: &Server, repository: &str, is_frozen: bool) -> Result<()> {
    let freeze = "kill -STOP $(ps -o ppid= -p $PPID) $PPID";
    let freeze = if is_frozen { freeze } else { ":" };
    let root = &server.root;
    let script = format!(
        "if rm '{root}/once' 2>&-; then\n{freeze}\n\
         exec 3>'{root}/alive'; echo up >&3\nsleep 60\nfi\ncat\n"
    );
    std::fs::write(format!("{root}/smudge"), script)?;
    std::fs::write(format!("{root}/once"), "")?;
    server.sh(&format!(
        "git -C {repository} config filter.slow.smudge \"exec sh '{root}/smudge'\""
    ))
}

async fn restored(server: &Server, task: &Task) -> Result<()> {
    let restored = server.restores.restore(&task.thread).await;
    // With the causes: what stood in the way is one of them.
    restored.map_err(|error| {
        let causes =
            std::iter::successors(Some(&*error as &dyn std::error::Error), |it| it.source());
        anyhow!(
            causes
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(": ")
        )
    })
}

/// Every file is there, and git knows of no other checkout.
fn is_whole(server: &Server, task: &Task) -> Result<()> {
    let api = task.api();
    let changed = server.output(&format!("git -C '{}' status --porcelain", api.display()))?;
    ensure!(changed.is_empty(), "{changed}");
    ensure!(api.join("z.txt").is_file());
    let known = server.output("git -C shop/api worktree list")?;
    ensure!(known.lines().count() == 2, "{known}");
    ensure!(!known.contains("locked"), "{known}");
    Ok(())
}

/// A stop in the middle of a checkout. Nothing is left of it, also when git
/// could not clean up itself, and the next restore makes a whole one.
#[tokio::test]
async fn a_stop_leaves_no_half_checkout() -> Result<()> {
    for (before, is_frozen) in [
        ("", false),
        ("trap '' TERM; ", false),
        ("trap '' TERM; ", true),
    ] {
        let server = Server::new(json!({})).await?;
        project(&server).await?;
        let task = Task::new(&server, "task").await?;
        lay_out_by(&server, &format!("{before}{MAKES}; sleep 60")).await?;
        task.lose()?;
        let (is_up, read) = pipe(&server, "alive")?;
        checkout_hangs(&server, "shop/api", is_frozen)?;
        tokio::select! {
            ended = restored(&server, &task) => ended?,
            up = is_up => up?,
        }
        let said = tokio::time::timeout(PATIENCE, read).await;
        assert_eq!(said.context("the command still runs")???, "up\n");
        // The restore has the folder until it is through.
        let folder = task.folder.to_str().context("a path")?;
        drop(server.leases.undo(folder, true).await);
        assert!(!task.api().exists(), "{before}{is_frozen}");
        let known = server.output("git -C shop/api worktree list")?;
        assert_eq!(known.lines().count(), 1, "{before}{is_frozen}: {known}");

        lay_out_by(&server, MAKES).await?;
        restored(&server, &task).await?;
        is_whole(&server, &task)?;
        assert_eq!(server.output("cat shop/log.txt")?, "task\ntask\n");
    }
    Ok(())
}

/// The same when the command takes too long. Then the same restore goes on with
/// a plain checkout.
#[tokio::test]
async fn the_time_limit_leaves_no_half_checkout() -> Result<()> {
    for is_frozen in [false, true] {
        let (server, mut ticks) = Server::ticking(json!({}), TIME_LIMIT, &[]).await?;
        project(&server).await?;
        let task = Task::new(&server, "task").await?;
        let command = format!("trap '' TERM; {MAKES}; sleep 60");
        lay_out_by(&server, &command).await?;
        task.lose()?;
        let (is_up, read) = pipe(&server, "alive")?;
        checkout_hangs(&server, "shop/api", is_frozen)?;
        let limit = async {
            is_up.await?;
            ticks.asleep(1).await;
            // Comes back only if it sleeps again.
            ticks.tick().await;
            anyhow::Ok(())
        };
        tokio::select! {
            ended = restored(&server, &task) => ended?,
            ended = limit => return ended.and(Err(anyhow!("a second time limit"))),
        }
        assert_eq!(read.await??, "up\n");
        is_whole(&server, &task)?;
        assert_eq!(server.output("cat shop/log.txt")?, "task\n");
    }
    Ok(())
}

/// The command of a repository project that only checks the thread's folder out.
const ADDS: &str = "echo ran >> log.txt; git worktree prune; \
    git worktree add -q \"$T3_WORKTREE_PROJECT_PATH\" \"$T3_WORKTREE_BRANCH\"";

/// Every file of the repository is in the thread's folder, and git knows of no
/// other checkout.
fn is_whole_again(server: &Server, task: &Task) -> Result<()> {
    let folder = task.folder.display();
    let changed = server.output(&format!("git -C '{folder}' status --porcelain"))?;
    ensure!(changed.is_empty(), "{changed}");
    ensure!(task.folder.join("z.txt").is_file());
    let known = server.output("git -C shop worktree list")?;
    ensure!(known.lines().count() == 2, "{known}");
    ensure!(!known.contains("locked"), "{known}");
    Ok(())
}

/// In a repository project the folder that was made for the command is the
/// checkout itself.
#[tokio::test]
async fn a_stop_leaves_no_half_checkout_in_the_new_folder() -> Result<()> {
    for (before, is_frozen) in [("trap '' TERM; ", false), ("trap '' TERM; ", true)] {
        let server = Server::new(json!({})).await?;
        repository_project(&server).await?;
        let task = of_repository(&server, "task").await?;
        lay_out_by(&server, &format!("{before}{ADDS}; sleep 60")).await?;
        task.lose()?;
        let (is_up, read) = pipe(&server, "alive")?;
        checkout_hangs(&server, "shop", is_frozen)?;
        tokio::select! {
            ended = restored(&server, &task) => ended?,
            up = is_up => up?,
        }
        let said = tokio::time::timeout(PATIENCE, read).await;
        assert_eq!(said.context("the command still runs")???, "up\n");
        let folder = task.folder.to_str().context("a path")?;
        drop(server.leases.undo(folder, true).await);
        assert!(!task.folder.exists(), "{is_frozen}");
        let known = server.output("git -C shop worktree list")?;
        assert_eq!(known.lines().count(), 1, "{is_frozen}: {known}");

        lay_out_by(&server, ADDS).await?;
        restored(&server, &task).await?;
        is_whole_again(&server, &task)?;
        assert_eq!(runs(&server), "ran\nran\n");
    }
    Ok(())
}

#[tokio::test]
async fn the_time_limit_leaves_no_half_checkout_in_the_new_folder() -> Result<()> {
    for is_frozen in [false, true] {
        let (server, mut ticks) = Server::ticking(json!({}), TIME_LIMIT, &[]).await?;
        repository_project(&server).await?;
        let task = of_repository(&server, "task").await?;
        lay_out_by(&server, &format!("trap '' TERM; {ADDS}; sleep 60")).await?;
        task.lose()?;
        let (is_up, read) = pipe(&server, "alive")?;
        checkout_hangs(&server, "shop", is_frozen)?;
        let limit = async {
            is_up.await?;
            // The first was that of the command that made the task.
            ticks.asleep(2).await;
            // Comes back only if it sleeps again.
            ticks.tick().await;
            anyhow::Ok(())
        };
        tokio::select! {
            ended = restored(&server, &task) => ended?,
            ended = limit => return ended.and(Err(anyhow!("a second time limit"))),
        }
        assert_eq!(read.await??, "up\n");
        is_whole_again(&server, &task)?;
        assert_eq!(runs(&server), "ran\n");
    }
    Ok(())
}

/// A half checkout with a file that git did not put there stays as it is, and no
/// turn takes it for whole.
#[tokio::test]
async fn a_new_file_beside_a_half_checkout_keeps_it() -> Result<()> {
    let server = Server::new(json!({})).await?;
    repository_project(&server).await?;
    let task = of_repository(&server, "task").await?;
    // As a git that was killed leaves it: a locked record with no index.
    let halves = "git worktree lock \"$T3_WORKTREE_ROOT\"; \
        rm \"$T3_WORKTREE_ROOT/z.txt\" \
        \"$(git -C \"$T3_WORKTREE_ROOT\" rev-parse --git-dir)/index\"; \
        echo mine > \"$T3_WORKTREE_ROOT/docs/mine.txt\"; kill -9 $$";
    lay_out_by(&server, &format!("{ADDS}; {halves}")).await?;
    task.lose()?;
    let error = restored(&server, &task)
        .await
        .expect_err("it is no whole one");
    let said = error.to_string();
    assert!(
        said.contains("it holds docs/mine.txt, which git did not put there"),
        "{said}"
    );
    let error = restored(&server, &task)
        .await
        .expect_err("it is no whole one");
    let said = error.to_string();
    assert!(
        said.contains("git did not finish checking it out"),
        "{said}"
    );
    assert_eq!(runs(&server), "ran\n");
    for kept in ["docs/mine.txt", "docs/a", "slow.txt", ".git"] {
        assert!(task.folder.join(kept).is_file(), "{kept}");
    }
    Ok(())
}

/// A lock does not make a checkout a half one: the command's own, or that of a
/// git at work in a whole one.
#[tokio::test]
async fn a_whole_checkout_that_is_locked_stays_as_it_is() -> Result<()> {
    let server = Server::new(json!({})).await?;
    repository_project(&server).await?;
    let task = of_repository(&server, "task").await?;
    let command = format!(
        "{}; echo mine > \"$T3_WORKTREE_ROOT/z.txt\"; exit 255",
        ADDS.replace("worktree add -q", "worktree add -q --lock")
    );
    lay_out_by(&server, &command).await?;
    task.lose()?;
    // The second one finds it there.
    for turn in [1, 2] {
        restored(&server, &task).await?;
        let mine = std::fs::read_to_string(task.folder.join("z.txt"))?;
        assert_eq!(mine, "mine\n", "{turn}");
    }
    let known = server.output("git -C shop worktree list")?;
    assert!(known.contains("locked"), "{known}");
    assert_eq!(runs(&server), "ran\n");
    Ok(())
}

/// What the command leaves running goes with it, also after a good end.
#[tokio::test]
async fn nothing_goes_on_after_the_command() -> Result<()> {
    let server = Server::new(json!({})).await?;
    project(&server).await?;
    let task = Task::new(&server, "task").await?;
    let (is_up, read) = pipe(&server, "alive")?;
    let goes_on = "exec 3>\"$0/alive\"; echo up >&3; sleep 60";
    let command = format!(
        "sh -c '{goes_on}' '{0}' > /dev/null 2>&1 & {MAKES}; \
         until [ -e '{0}/seen' ]; do sleep 0.01; done",
        server.root
    );
    lay_out_by(&server, &command).await?;
    task.lose()?;
    let seen = format!("{}/seen", server.root);
    let (ended, up) = tokio::join!(restored(&server, &task), async {
        is_up.await?;
        std::fs::write(seen, "")?;
        anyhow::Ok(())
    });
    ended?;
    up?;
    let said = tokio::time::timeout(PATIENCE, read).await;
    assert_eq!(said.context("it still runs")???, "up\n");
    is_whole(&server, &task)
}

/// A command that begins with an empty folder would take the others' work.
#[tokio::test]
async fn the_command_does_not_run_beside_unsaved_work() -> Result<()> {
    let ways = [
        ("true", true),
        ("echo mine > \"$LIB/mine.txt\"", false),
        ("echo mine > \"$LIB/../mine.txt\"", false),
        // In doubt too.
        ("rm \"$LIB/.git\"", false),
    ];
    for (line, runs) in ways {
        let server = Server::new(json!({})).await?;
        project(&server).await?;
        server.sh("git init -q shop/lib && git -C shop/lib commit -q --allow-empty -m first")?;
        let task = Task::new(&server, "task").await?;
        let empties = "echo ran >> log.txt; rm -rf \"$T3_WORKTREE_ROOT\"/*; mkdir -p \"$T3_WORKTREE_PROJECT_PATH\"";
        lay_out_by(&server, empties).await?;
        std::fs::remove_dir_all(task.api())?;
        let lib = task.folder.join("lib");
        server.sh(&format!("LIB='{}'; {line}", lib.display()))?;
        restored(&server, &task).await?;
        let log = Path::new(&server.root).join("shop/log.txt");
        assert_eq!(log.exists(), runs, "{line}");
        assert!(task.api().join("z.txt").is_file(), "{line}");
        if line.contains("mine") {
            let mine = [lib.join("mine.txt"), task.folder.join("mine.txt")];
            assert!(mine.iter().any(|it| it.is_file()), "{line}");
        }
    }
    Ok(())
}

/// Two folders of one project take turns. What the command became while the
/// second waited is not what it was cleared for, though somebody approved it.
#[tokio::test]
async fn a_command_that_changed_during_the_wait_does_not_run() -> Result<()> {
    let server = Server::new(json!({})).await?;
    project(&server).await?;
    let first = Task::new(&server, "first").await?;
    let second = Task::new(&server, "second").await?;
    let (is_up, read) = pipe(&server, "alive")?;
    let command = format!(
        "{MAKES}; echo up > '{0}/alive'; until [ -e '{0}/seen' ]; do sleep 0.01; done",
        server.root
    );
    lay_out_by(&server, &command).await?;
    first.lose()?;
    second.lose()?;
    let of_first = restored(&server, &first);
    let of_second = async {
        is_up.await?;
        restored(&server, &second).await
    };
    let change = async {
        // It is made once the command was looked at, before the wait.
        while !second.folder.exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        lay_out_by(&server, "echo other >> log.txt").await?;
        std::fs::write(format!("{}/seen", server.root), "")?;
        anyhow::Ok(())
    };
    let (of_first, of_second, change) = tokio::join!(of_first, of_second, change);
    of_first?;
    of_second?;
    change?;
    read.await??;
    assert!(first.api().join("z.txt").is_file());
    assert!(second.api().join("z.txt").is_file());
    assert_eq!(server.output("cat shop/log.txt")?, "first\n");
    Ok(())
}

/// The undo holds the folder while the command runs, and a command that a
/// stopped undo started is ended with all it started, after a time to clean up.
#[tokio::test]
async fn a_stopped_undo_ends_the_projects_command() -> Result<()> {
    let server = Server::new(json!({})).await?;
    project(&server).await?;
    let task = Task::new(&server, "task").await?;
    // What it starts holds the pipe open, and so does the shell.
    let command = format!(
        "trap 'echo bye > bye.txt; exit' TERM; exec 3>'{}/alive'; sleep 60 & echo up >&3; wait",
        server.root
    );
    lay_out_by(&server, &command).await?;
    task.lose()?;
    let (is_up, read) = pipe(&server, "alive")?;
    let folder = task.folder.to_str().context("a path")?;
    let lease = Arc::new(server.leases.undo(folder, true).await);
    let missing = MissingWorktree::OfTask { is_own_gone: true };
    let undo =
        server
            .restores
            .make_again_for_undo(&task.thread, missing, Some(lease), only_attempt());
    tokio::select! {
        ended = undo => ended.map(drop).map_err(|error| anyhow!("{error}"))?,
        up = is_up => up?,
    }
    let said = tokio::time::timeout(PATIENCE, read).await;
    assert_eq!(said.context("the command still runs")???, "up\n");
    drop(server.leases.undo(folder, true).await);
    assert!(!task.api().exists());
    assert_eq!(server.output("cat shop/bye.txt")?, "bye\n");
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
            project(&server).await?;
            let mut task = Task::new(&server, "task").await?;
            lay_out_by(&server, "echo ran >> log.txt").await?;
            task.lose()?;
            if !origin.is_null() {
                task.thread.link_origin = Some(Some(serde_json::from_value(origin.clone())?));
            }
            if is_undo {
                let missing = MissingWorktree::OfTask { is_own_gone: false };
                let restores = &server.restores;
                let made =
                    restores.make_again_for_undo(&task.thread, missing, None, only_attempt());
                made.await.map_err(|error| anyhow!("{error}"))?;
            } else {
                restored(&server, &task).await?;
            }
            is_whole(&server, &task)?;
            let log = Path::new(&server.root).join("shop/log.txt");
            assert_eq!(log.exists(), runs, "{origin} {is_undo}");
        }
    }
    Ok(())
}

/// Makes the checkout of a project whose folder is a repository itself, and
/// what no plain checkout has.
const CHECKS_OUT: &str = "echo ran >> log.txt; git worktree prune; \
    git worktree add -q \"$T3_WORKTREE_PROJECT_PATH\" \"$T3_WORKTREE_BRANCH\" 2>&- \
    || git worktree add -q -b \"$T3_WORKTREE_BRANCH\" \"$T3_WORKTREE_PROJECT_PATH\" main; \
    echo made > \"$T3_WORKTREE_PROJECT_PATH/made\"";

/// The usual project of one repository, laid out by its command. The folder of
/// a task is the thread's worktree of it.
async fn repository_project(server: &Server) -> Result<()> {
    server.sh(
        "git init -q -b main shop && cd shop && echo 'slow.txt filter=slow' > .gitattributes \
         && mkdir docs && echo a > docs/a && ln -s z.txt link \
         && for name in slow z; do echo $name > $name.txt; done \
         && git add . && git commit -q -m first",
    )?;
    server.project(PROJECT, "shop", &json!([])).await?;
    lay_out_by(server, CHECKS_OUT).await
}

/// A thread's worktree of it, whose making is not counted.
async fn of_repository(server: &Server, branch: &str) -> Result<Task> {
    let task = Task::new(server, branch).await?;
    ensure!(task.folder.join("made").is_file());
    std::fs::remove_file(Path::new(&server.root).join("shop/log.txt"))?;
    Ok(task)
}

fn runs(server: &Server) -> String {
    std::fs::read_to_string(Path::new(&server.root).join("shop/log.txt")).unwrap_or_default()
}

fn is_checked_out(task: &Task) -> bool {
    task.folder.join(".git").is_file() && task.folder.join("z.txt").is_file()
}

/// The folder is made before the command runs. That one is no work of anybody.
#[tokio::test]
async fn a_repository_projects_command_makes_its_worktree_again() -> Result<()> {
    for is_undo in [false, true] {
        let server = Server::new(json!({})).await?;
        repository_project(&server).await?;
        let task = of_repository(&server, "task").await?;
        task.lose()?;
        if is_undo {
            let missing = MissingWorktree::OfTask { is_own_gone: true };
            let restores = &server.restores;
            let made = restores.make_again_for_undo(&task.thread, missing, None, only_attempt());
            made.await.map_err(|error| anyhow!("{error}"))?;
        } else {
            restored(&server, &task).await?;
        }
        assert_eq!(runs(&server), "ran\n", "{is_undo}");
        assert!(is_checked_out(&task), "{is_undo}");
        assert!(task.folder.join("made").is_file(), "{is_undo}");
    }
    Ok(())
}

/// What was there before the restore stays, and the command does not run over
/// it, also over a folder with nothing in it. No checkout goes over a file.
#[tokio::test]
async fn the_command_does_not_run_over_a_folder_that_was_there() -> Result<()> {
    for (inside, is_restored) in [
        (None, true),
        (Some("node_modules/"), true),
        (Some("mine.txt"), false),
    ] {
        let server = Server::new(json!({})).await?;
        repository_project(&server).await?;
        let task = of_repository(&server, "task").await?;
        task.lose()?;
        std::fs::create_dir(&task.folder)?;
        match inside {
            Some(folder) if folder.ends_with('/') => std::fs::create_dir(task.folder.join(folder))?,
            Some(file) => std::fs::write(task.folder.join(file), "mine\n")?,
            None => {}
        }
        let ended = restored(&server, &task).await;
        assert_eq!(runs(&server), "", "{inside:?}");
        assert_eq!(is_checked_out(&task), is_restored, "{inside:?}");
        if is_restored {
            ended?;
        } else {
            let error = ended.expect_err("no checkout goes over files");
            assert!(error.to_string().contains("something else is in its place"));
            let mine = task.folder.join("mine.txt");
            assert_eq!(std::fs::read_to_string(mine)?, "mine\n");
        }
    }
    Ok(())
}

/// Somebody writes into the new folder while the command waits for its turn.
#[tokio::test]
async fn what_arrives_in_the_new_folder_keeps_the_command_away() -> Result<()> {
    let server = Server::new(json!({})).await?;
    repository_project(&server).await?;
    let first = of_repository(&server, "first").await?;
    let second = of_repository(&server, "second").await?;
    let (is_up, read) = pipe(&server, "alive")?;
    let command = format!(
        "{CHECKS_OUT}; echo up > '{0}/alive'; until [ -e '{0}/seen' ]; do sleep 0.01; done",
        server.root
    );
    lay_out_by(&server, &command).await?;
    first.lose()?;
    second.lose()?;
    let of_first = restored(&server, &first);
    let of_second = async {
        is_up.await?;
        Ok::<_, anyhow::Error>(restored(&server, &second).await)
    };
    let write = async {
        while !second.folder.exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        std::fs::write(second.folder.join("mine.txt"), "mine\n")?;
        std::fs::write(format!("{}/seen", server.root), "")?;
        anyhow::Ok(())
    };
    let (of_first, of_second, write) = tokio::join!(of_first, of_second, write);
    of_first?;
    write?;
    assert!(of_second?.is_err());
    read.await??;
    assert_eq!(runs(&server), "ran\n");
    assert!(second.folder.join("mine.txt").is_file());
    Ok(())
}

/// A command that fails leaves plain checkouts to come back. One that left
/// files and no checkout leaves them where they are, and the restore says that
/// it did not make the worktree.
#[tokio::test]
async fn a_failed_command_leaves_no_half_worktree_as_if_it_were_whole() -> Result<()> {
    let ways = [
        ("echo ran >> log.txt; exit 1", true),
        // As one that a signal ended.
        ("echo ran >> log.txt; kill -9 $$", true),
        (
            "echo ran >> log.txt; echo half > \"$T3_WORKTREE_ROOT/half\"; exit 1",
            false,
        ),
        // git ends so when a branch is there already, and the number is one of
        // a signal too.
        (
            "echo ran >> log.txt; echo half > \"$T3_WORKTREE_ROOT/half\"; exit 255",
            false,
        ),
    ];
    for (command, comes_back) in ways {
        let server = Server::new(json!({})).await?;
        repository_project(&server).await?;
        let task = of_repository(&server, "task").await?;
        lay_out_by(&server, command).await?;
        task.lose()?;
        let ended = restored(&server, &task).await;
        assert_eq!(runs(&server), "ran\n", "{command}");
        if comes_back {
            ended?;
            assert!(is_checked_out(&task), "{command}");
        } else {
            let error = ended.expect_err("no checkout goes over files");
            assert!(error.to_string().contains("something else is in its place"));
            // The next one neither runs it over those files nor takes them.
            assert!(restored(&server, &task).await.is_err(), "{command}");
            assert_eq!(runs(&server), "ran\n", "{command}");
            assert!(task.folder.join("half").is_file(), "{command}");
        }
    }
    Ok(())
}

/// A stop before the command made anything. The empty folder that was made for
/// it does not keep it from running the next time.
#[tokio::test]
async fn a_stopped_command_runs_again_the_next_time() -> Result<()> {
    let server = Server::new(json!({})).await?;
    repository_project(&server).await?;
    let task = of_repository(&server, "task").await?;
    let command = format!("exec 3>'{}/alive'; echo up >&3; sleep 60", server.root);
    lay_out_by(&server, &command).await?;
    task.lose()?;
    let (is_up, read) = pipe(&server, "alive")?;
    tokio::select! {
        ended = restored(&server, &task) => ended?,
        up = is_up => up?,
    }
    let said = tokio::time::timeout(PATIENCE, read).await;
    assert_eq!(said.context("the command still runs")???, "up\n");
    let folder = task.folder.to_str().context("a path")?;
    drop(server.leases.undo(folder, true).await);
    assert!(!task.folder.exists());

    lay_out_by(&server, CHECKS_OUT).await?;
    restored(&server, &task).await?;
    assert_eq!(runs(&server), "ran\n");
    assert!(task.folder.join("made").is_file());
    Ok(())
}
