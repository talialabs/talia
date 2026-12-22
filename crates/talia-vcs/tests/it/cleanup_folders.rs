//! Cleanup beside the server's own folder for worktrees: the folders that the
//! settings name, and those of threads without a project.

use std::path::Path;
use std::sync::Arc;

use anyhow::Result;
use serde_json::json;
use talia_kernel::{UnneededWorktree, WorktreePlace, WorktreeRemoval};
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
    for (branch, at) in [("a", "now/repo/a"), ("b", "before/repo/b")] {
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
    let others = ["now/c", "now/repo/deep/d", "elsewhere/repo/e"];
    for (branch, at) in ["c", "d", "e"].into_iter().zip(others) {
        let request = worktree(&server, branch, at)?;
        assert_eq!(kept(server.cleanup.remove(request.clone()).await), OUTSIDE);
        assert!(Path::new(&request.path).join("a").exists());
    }
    Ok(())
}

#[tokio::test]
async fn but_not_if_t3_code_has_that_folder_too() -> Result<()> {
    let server = server().await?;
    let request = worktree(&server, "a", "now/repo/a")?;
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
    let request = worktree(&server, "a", "now/repo/a")?;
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
