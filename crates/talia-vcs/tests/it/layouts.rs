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
fn checkout_hangs(server: &Server, is_frozen: bool) -> Result<()> {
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
        "git -C shop/api config filter.slow.smudge \"exec sh '{root}/smudge'\""
    ))
}

async fn restored(server: &Server, task: &Task) -> Result<()> {
    let restored = server.restores.restore(&task.thread).await;
    restored.map_err(|error| anyhow!("{error}"))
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
        checkout_hangs(&server, is_frozen)?;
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
        checkout_hangs(&server, is_frozen)?;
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
