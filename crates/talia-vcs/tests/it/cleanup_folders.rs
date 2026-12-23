//! Cleanup beside the server's own folder for worktrees: the folders that the
//! settings name, and those of threads without a project.

use std::path::Path;
use std::sync::Arc;

use anyhow::Result;
use serde_json::json;
use talia_kernel::{UnneededWorktree, WorktreePlace, WorktreeRemoval};
use talia_model::ProjectId;
use talia_store::Query as _;

use crate::cleanup::due;
use crate::fixture::Server;

const OUTSIDE: &str = "outside the managed worktree folder";

fn kept(outcome: WorktreeRemoval) -> String {
    match outcome {
        WorktreeRemoval::Kept(reason) => reason,
        other => panic!("not kept: {other:?}"),
    }
}

/// The settings name `~/now`, and named `~/before`.
async fn server() -> Result<Server> {
    let server = Server::new(json!({
        "worktreesDirectory": "~/now", "previousWorktreesDirectories": ["~/before", "/", "here"],
    }))
    .await?;
    server.sh("git init -q repo; cd repo; echo a > a; git add .; git commit -q -m one")?;
    server.project("project", "repo", &json!([])).await?;
    Ok(server)
}

/// A worktree of the branch of that name in the user's home.
fn worktree(server: &Server, branch: &str, at: &str) -> Result<UnneededWorktree> {
    let path = format!("{}/{at}", server.home.display());
    server.sh(&format!("cd repo; git worktree add -q -b {branch} {path}"))?;
    let mut request = due(server, &path);
    branch.clone_into(&mut request.branch);
    Ok(request)
}

#[tokio::test]
async fn worktrees_go_from_the_folders_that_the_settings_name() -> Result<()> {
    let server = server().await?;
    for (branch, at) in [
        ("a", "now/repo/a-0123456789abcdef"),
        ("b", "before/repo/b-0123456789abcdef"),
    ] {
        let request = worktree(&server, branch, at)?;
        server.sh(&format!("echo new > {}/new", request.path))?;
        let reason = kept(server.cleanup.remove(request.clone()).await);
        assert_eq!(reason, "has uncommitted changes (1 file)");
        server.sh(&format!("rm {}/new", request.path))?;
        let outcome = server.cleanup.remove(request.clone()).await;
        assert!(
            matches!(outcome, WorktreeRemoval::Removed { .. }),
            "{outcome:?}"
        );
        assert!(!Path::new(&request.path).exists());
    }
    // Where this server makes none, and could make none again.
    let others = [
        ("c", "now/c-0123456789abcdef"),
        ("d", "now/repo/deep/d-0123456789abcdef"),
        ("e", "elsewhere/repo/e-0123456789abcdef"),
        // Those that somebody made by hand beside its own.
        ("f", "now/repo/f"),
        ("g", "now/repo/g-0123456789abcde"),
        ("h", "now/repo/h-0123456789ABCDEF"),
    ];
    for (branch, at) in others {
        let request = worktree(&server, branch, at)?;
        assert_eq!(kept(server.cleanup.remove(request.clone()).await), OUTSIDE);
        assert!(Path::new(&request.path).join("a").exists());
    }
    Ok(())
}

#[tokio::test]
async fn but_not_if_t3_code_has_that_folder_too() -> Result<()> {
    let server = server().await?;
    let request = worktree(&server, "a", "now/repo/a-0123456789abcdef")?;
    server.sh(&format!(
        "mkdir -p {0}/.t3/userdata; echo '{{\"worktreesDirectory\": \"~/now\"}}' \
         > {0}/.t3/userdata/settings.json",
        server.home.display()
    ))?;
    let reason = kept(server.cleanup.remove(request.clone()).await);
    assert_eq!(reason, "in a folder that T3 Code may use too");
    // Nor when what it uses cannot be read.
    server.sh(&format!(
        "echo '{{' > {}/.t3/userdata/settings.json",
        server.home.display()
    ))?;
    let reason = kept(server.cleanup.remove(request.clone()).await);
    assert_eq!(reason, "in a folder that T3 Code may use too");
    assert!(Path::new(&request.path).join("a").exists());
    Ok(())
}

/// Data that was copied for developing leads to the real worktrees.
#[tokio::test]
async fn nor_from_a_home_inside_a_worktree() -> Result<()> {
    let server = server().await?;
    let request = worktree(&server, "a", "now/repo/a-0123456789abcdef")?;
    server.sh("echo 'gitdir: elsewhere' > ../.git")?;
    assert_eq!(kept(server.cleanup.remove(request.clone()).await), OUTSIDE);
    assert!(Path::new(&request.path).join("a").exists());
    Ok(())
}

fn scratch(server: &Server, name: &str) -> UnneededWorktree {
    let mut request = due(server, &format!("{}/scratch/{name}", server.base));
    request.branch.clear();
    request
}

#[tokio::test]
async fn an_empty_folder_of_a_thread_without_a_project_goes() -> Result<()> {
    let server = server().await?;
    server.sh(&format!(
        "echo precious > precious; mkdir -p {0}/scratch/empty {0}/scratch/modules/node_modules/x; \
         cd {0}/scratch/modules/node_modules; echo x > x/index.js; ln -s {1} linked",
        server.base, server.root
    ))?;
    for name in ["empty", "modules"] {
        let request = scratch(&server, name);
        let outcome = server.cleanup.remove(request.clone()).await;
        assert!(
            matches!(outcome, WorktreeRemoval::Removed { .. }),
            "{outcome:?}"
        );
        assert!(!Path::new(&request.path).exists());
        let again = server.cleanup.remove(request).await;
        assert_eq!(again, WorktreeRemoval::Missing);
    }
    server.sh(&format!(
        "test -e precious; test -d {}/scratch",
        server.base
    ))
}

#[tokio::test]
async fn whatever_is_in_such_a_folder_keeps_it() -> Result<()> {
    let server = server().await?;
    let nested = "contains a nested Git repository";
    let cases = [
        ("file", "echo x > notes.md", "has local files (notes.md)"),
        ("hidden", "echo x > .env", "has local files (.env)"),
        ("folder", "mkdir out", "has local files (out)"),
        ("link", "ln -s /tmp out", "has local files (out)"),
        (
            "named",
            "echo x > node_modules",
            "has local files (node_modules)",
        ),
        ("repository", "git init -q", "has local files (.git)"),
        ("nested", "git init -q node_modules/x", nested),
        (
            "closed",
            "mkdir -p node_modules/x; chmod 0 node_modules/x",
            "worktree could not be fully inspected",
        ),
    ];
    for (name, setup, reason) in cases {
        let request = scratch(&server, name);
        server.sh(&format!("mkdir -p {0}; cd {0}; {setup}", request.path))?;
        let outcome = server.cleanup.remove(request.clone()).await;
        server.sh(&format!("chmod -R u+rwX {}", request.path))?;
        assert_eq!(kept(outcome), reason, "{name}");
        assert!(Path::new(&request.path).exists());
    }
    // One that is deeper, one that leads elsewhere, and all of them.
    server.sh(&format!(
        "mkdir -p {0}/scratch/file/inner elsewhere; ln -s {1}/elsewhere {0}/scratch/away",
        server.base, server.root
    ))?;
    for (name, reason) in [
        ("file/inner", OUTSIDE),
        ("away", "worktree is a symbolic link"),
        ("", OUTSIDE),
    ] {
        let request = scratch(&server, name);
        assert_eq!(kept(server.cleanup.remove(request).await), reason, "{name}");
    }
    Ok(())
}

#[tokio::test]
async fn who_uses_such_a_folder_keeps_it() -> Result<()> {
    let server = server().await?;
    let request = scratch(&server, "mine");
    server.sh(&format!("mkdir -p {}", request.path))?;

    let mut program = std::process::Command::new("sleep");
    let mut program = program.arg("60").current_dir(&request.path).spawn()?;
    let reason = kept(server.cleanup.remove(request.clone()).await);
    program.kill()?;
    program.wait()?;
    assert!(reason.starts_with("`sleep` (process "), "{reason}");

    // A file that comes while the folder is looked at.
    let mut late = request.clone();
    let path = request.path.clone();
    late.kept_since = Arc::new(move || {
        let path = path.clone();
        Box::pin(async move {
            std::fs::write(Path::new(&path).join("late"), "work").expect("written");
            None
        })
    });
    assert_eq!(
        kept(server.cleanup.remove(late).await),
        "has local files (late)"
    );
    server.sh(&format!("rm {}/late", request.path))?;

    let mut asked = request.clone();
    asked.kept_since = Arc::new(|| Box::pin(async { Some("no longer due".to_owned()) }));
    assert_eq!(kept(server.cleanup.remove(asked).await), "no longer due");

    // With a branch it would be a worktree, and is none.
    let mut named = request.clone();
    "feature".clone_into(&mut named.branch);
    assert_eq!(kept(server.cleanup.remove(named).await), OUTSIDE);

    server
        .thread("other", "project", Some(&request.path), "completed")
        .await?;
    assert_eq!(
        kept(server.cleanup.remove(request.clone()).await),
        "a thread uses it"
    );
    let gone = server.store.write(|tx| {
        tx.run(
            "UPDATE orchestration_v2_projection_threads SET deleted_at = 'x'",
            [],
        )
    });
    gone.await?;
    server.project("inside", "inside", &json!([])).await?;
    let folder = format!("{}/inside", request.path);
    let moved = server.store.write(move |tx| {
        tx.run(
            "UPDATE projection_projects SET workspace_root = ?1 WHERE project_id = 'inside'",
            [folder],
        )
    });
    moved.await?;
    assert_eq!(
        kept(server.cleanup.remove(request.clone()).await),
        "contains a project checkout"
    );
    let place = server.cleanup.place(&request.path).await;
    assert!(matches!(place, WorktreePlace::Scratch(_)));
    assert!(Path::new(&request.path).exists());
    Ok(())
}

/// A turn that starts while its folder goes waits for the end of it, and only
/// that turn.
#[tokio::test]
async fn a_turn_does_not_start_in_a_folder_that_goes() -> Result<()> {
    let server = server().await?;
    let mine = scratch(&server, "mine");
    server.sh(&format!("mkdir -p {}", mine.path))?;
    let own = format!("{}/worktrees/repo/a", server.base);
    server.sh(&format!("cd repo; git worktree add -q -b a {own}"))?;
    let mut linked = due(&server, &own);
    "a".clone_into(&mut linked.branch);
    for request in [linked, mine] {
        let folder = request.path.clone();
        let outcome = while_a_turn_waits(&server, request, &folder).await?;
        assert!(
            matches!(outcome, WorktreeRemoval::Removed { .. }),
            "{outcome:?}"
        );
    }
    Ok(())
}

/// Removes, and in the middle of it starts a turn and opens a terminal in `folder`.
pub async fn while_a_turn_waits(
    server: &Server,
    mut request: UnneededWorktree,
    folder: &str,
) -> Result<WorktreeRemoval> {
    let project = ProjectId::new("project")?;
    let (entered, is_in) = tokio::sync::oneshot::channel();
    let (go, may_go) = tokio::sync::oneshot::channel::<()>();
    let hold = Arc::new(std::sync::Mutex::new(Some((entered, may_go))));
    request.kept_since = Arc::new(move || {
        let held = hold.lock().expect("lock").take();
        Box::pin(async move {
            if let Some((entered, may_go)) = held {
                entered.send(()).ok();
                may_go.await.ok();
            }
            None
        })
    });
    let cleanup = Arc::clone(&server.cleanup);
    let removal = tokio::spawn(async move { cleanup.remove(request).await });
    is_in.await?;

    let (leases, id, inside) = (
        Arc::clone(&server.leases),
        project.clone(),
        folder.to_owned(),
    );
    // Each lets go by itself: they wait for each other, too.
    let turn = tokio::spawn(async move {
        let lease = leases.start_turn(&id, Some(&inside)).await;
        lease.map(drop).map_err(|error| error.to_string())
    });
    let (leases, inside) = (Arc::clone(&server.leases), folder.to_owned());
    let terminal = tokio::spawn(async move { drop(leases.open_terminal(&inside).await) });
    // As long as others take, who start in other folders.
    for other in 0..20 {
        let other = format!("{}/scratch/other-{other}", server.base);
        let lease = server.leases.start_turn(&project, Some(&other)).await;
        drop(lease.map_err(|error| anyhow::anyhow!("{error}"))?);
        drop(server.leases.open_terminal(&other).await);
    }
    assert!(!turn.is_finished() && !terminal.is_finished(), "{folder}");
    go.send(()).ok();
    let outcome = removal.await?;
    { turn.await? }.map_err(anyhow::Error::msg)?;
    terminal.await?;
    Ok(outcome)
}

/// What a folder of the server's own, outside all worktrees, is asked before
/// it is deleted (talia-triage's old source clones).
#[tokio::test]
async fn a_folder_that_somebody_uses_is_said_to_be_so() -> Result<()> {
    let server = Server::new(json!({})).await?;
    server.sh(
        "for it in free project tracked worktree nested; do mkdir -p cache/$it/sub; done; \
         git init -q cache/free; git init -q cache/nested/sub/inner; mkdir other; \
         ln -s \"$PWD/cache\" link",
    )?;
    server
        .project("project", "cache/project/sub", &json!([]))
        .await?;
    let tracked = format!("{}/cache/tracked/sub", server.root);
    let tracked = json!([{ "path": tracked }]);
    server.project("other", "other", &tracked).await?;
    let worktree = format!("{}/cache/worktree/sub", server.root);
    server
        .thread("thread", "other", Some(&worktree), "completed")
        .await?;

    let asked = async |folder: &str| {
        let folder = format!("{}/{folder}", server.root);
        server.used.reason_to_keep(Path::new(&folder)).await
    };
    // Its own repository is none inside it. Programs are only seen on Linux.
    if cfg!(target_os = "linux") {
        assert_eq!(asked("cache/free").await, None);
    }
    let project = Some("contains a project checkout".to_owned());
    for folder in ["cache/project", "link/project", "cache/tracked"] {
        assert_eq!(asked(folder).await, project, "{folder}");
    }
    let thread = Some("a thread uses it".to_owned());
    assert_eq!(asked("cache/worktree").await, thread);
    assert_eq!(asked("link/worktree").await, thread);
    assert!(asked("cache/gone").await.is_some());

    if cfg!(target_os = "linux") {
        assert_eq!(
            asked("cache/nested").await.as_deref(),
            Some("has a repository of its own inside")
        );
        let mut program = std::process::Command::new("sleep")
            .arg("60")
            .current_dir(format!("{}/cache/free/sub", server.root))
            .spawn()?;
        let said = asked("cache/free").await;
        program.kill()?;
        program.wait()?;
        assert!(said.is_some_and(|it| it.contains("runs in it")));
    }
    Ok(())
}
