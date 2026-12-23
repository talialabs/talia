//! What a cleanup may remove, and all that keeps a worktree from it.

use std::path::Path;
use std::sync::Arc;

use anyhow::Result;
use serde_json::json;
use talia_kernel::{ShippedRule, UnneededWorktree, WorktreePlace, WorktreeRemoval};
use talia_model::ThreadId;
use talia_store::Query as _;

use crate::fixture::Server;
use crate::restore::thread_at;

/// A repository and, among the server's own worktrees, one of the branch
/// `feature`.
pub async fn server() -> Result<Server> {
    server_with(&[]).await
}

pub async fn server_with(variables: &[(&str, &str)]) -> Result<Server> {
    let server = Server::with(json!({}), variables).await?;
    server.sh(&format!(
        "git init -q repo; cd repo; echo a > a; echo ignored > .gitignore; git add .; \
         git commit -q -m one; mkdir -p {0}/worktrees/repo; \
         git worktree add -q -b feature {0}/worktrees/repo/wt",
        server.base
    ))?;
    server.project("project", "repo", &json!([])).await?;
    Ok(server)
}

pub fn own(server: &Server, name: &str) -> String {
    format!("{}/worktrees/repo/{name}", server.base)
}

pub fn due(server: &Server, path: &str) -> UnneededWorktree {
    UnneededWorktree {
        path: path.to_owned(),
        project_root: format!("{}/repo", server.root),
        branch: "feature".to_owned(),
        threads: Vec::new(),
        keep_ignored_files: false,
        only_if: None,
        finished_for: None,
        sweep: 0,
        dry_run: false,
        entry: serde_json::json!({ "path": path }),
        kept_since: Arc::new(|| Box::pin(async { None })),
    }
}

fn kept(outcome: WorktreeRemoval) -> String {
    match outcome {
        WorktreeRemoval::Kept(reason) => reason,
        other => panic!("not kept: {other:?}"),
    }
}

fn is_there(path: &str) -> bool {
    Path::new(path).join("a").exists()
}

#[tokio::test]
async fn a_worktree_that_is_due_goes_and_its_branch_stays() -> Result<()> {
    let server = server().await?;
    let path = own(&server, "wt");
    // Commits that were never pushed are on the branch.
    server.sh(&format!(
        "mkdir precious; echo kept > precious/file; cd {path}; echo b > b; git add b; \
         git commit -q -m two; mkdir ignored; echo out > ignored/file; \
         ln -s {}/precious ignored/link",
        server.root
    ))?;
    let outcome = server.cleanup.remove(due(&server, &path)).await;
    let WorktreeRemoval::Removed { bytes, shipped } = outcome else {
        panic!("{outcome:?}");
    };
    assert!(bytes > Some(0));
    assert_eq!(shipped, None);
    assert!(!Path::new(&path).exists());
    server.sh(
        "test \"$(cat precious/file)\" = kept; cd repo; test \"$(git show feature:b)\" = b; \
         test $(git worktree list | wc -l) = 1",
    )?;
    let again = server.cleanup.remove(due(&server, &path)).await;
    assert_eq!(again, WorktreeRemoval::Missing);
    Ok(())
}

#[tokio::test]
async fn nothing_outside_the_servers_own_folder_goes() -> Result<()> {
    let server = server().await?;
    server.sh(&format!(
        "cd repo; git worktree add -q -b outside ../outside; \
         ln -s {0}/outside {1}/worktrees/repo/link; ln -s {0} {1}/worktrees/elsewhere; \
         git worktree add -q -b beside {1}/beside",
        server.root, server.base
    ))?;
    let outside = "outside the managed worktree folder";
    let places = [
        (format!("{}/outside", server.root), outside),
        (own(&server, "link"), "worktree is a symbolic link"),
        (
            format!("{}/worktrees/elsewhere/outside", server.base),
            outside,
        ),
        (format!("{}/beside", server.base), outside),
        (format!("{}/worktrees", server.base), outside),
        (format!("{}/../outside", own(&server, "wt")), outside),
    ];
    for (path, reason) in places {
        let mut request = due(&server, &path);
        for branch in ["outside", "beside"] {
            branch.clone_into(&mut request.branch);
            let outcome = server.cleanup.remove(request.clone()).await;
            if path.contains("/../") {
                // Leads to a folder of that name in the server's own, where none is.
                assert_eq!(outcome, WorktreeRemoval::Missing, "{path}");
                continue;
            }
            assert_eq!(kept(outcome), reason, "{path}");
            let place = server.cleanup.place(&path).await;
            assert_eq!(place, WorktreePlace::OffLimits(reason.to_owned()), "{path}");
        }
    }
    server.sh(&format!(
        "test -e outside/a; test -e {}/beside/a",
        server.base
    ))
}

/// Made by a link, the whole folder of worktrees is another place.
#[tokio::test]
async fn nor_when_the_folder_of_worktrees_is_a_link_out_of_it() -> Result<()> {
    let server = Server::new(json!({})).await?;
    server.sh(&format!(
        "git init -q repo; cd repo; echo a > a; git add .; git commit -q -m one; \
         mkdir ../disk; git worktree add -q -b feature ../disk/repo/wt; ln -s {}/disk {}/worktrees",
        server.root, server.base
    ))?;
    let path = own(&server, "wt");
    let reason = kept(server.cleanup.remove(due(&server, &path)).await);
    assert!(reason.starts_with("outside"), "{reason}");
    assert!(is_there(&path));
    Ok(())
}

#[tokio::test]
async fn what_another_server_uses_stays() -> Result<()> {
    let server = server().await?;
    let path = own(&server, "shared");
    server.sh(&format!("cd repo; git worktree add -q -b shared {path}"))?;
    let mut request = due(&server, &path);
    "shared".clone_into(&mut request.branch);
    assert_eq!(
        kept(server.cleanup.remove(request).await),
        "also used by the server that this data was imported from"
    );
    assert!(is_there(&path));
    Ok(())
}

#[tokio::test]
async fn work_in_a_worktree_keeps_it() -> Result<()> {
    let changed = "repository or branch changed";
    let states = [
        ("echo b > a", "has uncommitted changes (1 file)"),
        ("echo b > b", "has uncommitted changes (1 file)"),
        ("echo b > b; git add b", "has uncommitted changes (1 file)"),
        (
            // A setting of the repository does not hide them.
            "git config status.showUntrackedFiles no; echo b > b",
            "has uncommitted changes (1 file)",
        ),
        (
            "git update-index --assume-unchanged a; echo b > a",
            "has files that git status does not check (a)",
        ),
        (
            "git update-index --skip-worktree a; echo b > a",
            "has files that git status does not check (a)",
        ),
        ("git checkout -q --detach", changed),
        (
            "git checkout -q --detach; git commit -q --allow-empty -m 2",
            changed,
        ),
        ("git checkout -q -b other", changed),
        ("touch \"$(git rev-parse --git-dir)/MERGE_HEAD\"", changed),
        ("mkdir \"$(git rev-parse --git-dir)/rebase-merge\"", changed),
        (
            "git update-ref -d refs/heads/feature",
            "branch ref is missing",
        ),
        (
            // Its commits are in no other repository.
            "mkdir ignored; git init -q ignored/own; cd ignored/own; git commit -q --allow-empty -m 1",
            "contains a nested Git repository",
        ),
        (
            "mkdir ignored; git init -q --bare ignored/own",
            "contains a nested Git repository",
        ),
        (
            "git init -q ../sub; git -C ../sub commit -q --allow-empty -m 1; \
             git -c protocol.file.allow=always submodule --quiet add ../sub sub; \
             git commit -q -m sub; git -C sub commit -q --allow-empty -m 2; git add sub; \
             git commit -q -m moved",
            "submodule has commits not on a remote-tracking ref",
        ),
    ];
    for (work, reason) in states {
        let server = server().await?;
        let path = own(&server, "wt");
        server.sh(&format!("cd {path}; {work}"))?;
        let outcome = server.cleanup.remove(due(&server, &path)).await;
        assert_eq!(kept(outcome), reason, "{work}");
        assert!(is_there(&path), "{work}");
    }
    Ok(())
}

#[tokio::test]
async fn ignored_files_keep_it_when_asked() -> Result<()> {
    let server = server().await?;
    let path = own(&server, "wt");
    let mut request = due(&server, &path);
    request.keep_ignored_files = true;
    server.sh(&format!(
        "cd {path}; mkdir node_modules; echo out > node_modules/x; \
         echo node_modules >> \"$(git rev-parse --git-common-dir)/info/exclude\"; echo x > ignored"
    ))?;
    let outcome = server.cleanup.remove(request.clone()).await;
    assert_eq!(kept(outcome), "has ignored files (ignored)");
    assert!(is_there(&path));
    server.sh(&format!("rm {path}/ignored"))?;
    let outcome = server.cleanup.remove(request).await;
    assert!(
        matches!(outcome, WorktreeRemoval::Removed { .. }),
        "{outcome:?}"
    );
    Ok(())
}

/// Only a whole `node_modules` folder is no local file, as upstream.
#[tokio::test]
async fn so_do_files_in_and_named_node_modules() -> Result<()> {
    let states = [
        (
            "mkdir node_modules; echo t > node_modules/t; echo '*.env' > .gitignore; git add .; \
             git commit -q -m t; echo x > node_modules/x.env",
            Some("node_modules/x.env"),
        ),
        (
            "mkdir node_modules; echo t > node_modules/t; git add .; \
             echo 'node_modules/*' > .gitignore; git add .; git commit -q -m t; \
             echo x > node_modules/x",
            Some("node_modules/x"),
        ),
        (
            "mkdir -p packages/a/node_modules/b; echo t > packages/a/node_modules/b/t; \
             echo .env > .gitignore; git add .; git commit -q -m t; \
             echo x > packages/a/node_modules/b/.env",
            Some("packages/a/node_modules/b/.env"),
        ),
        (
            "echo node_modules > .gitignore; git commit -q -a -m t; echo x > node_modules",
            Some("node_modules"),
        ),
        (
            "echo node_modules > .gitignore; echo t > t; mkdir packages; echo t > packages/t; \
             git add .; git commit -q -m t; mkdir node_modules packages/node_modules; \
             echo x > node_modules/x; echo x > packages/node_modules/.env",
            None,
        ),
    ];
    for (work, file) in states {
        let server = server().await?;
        let path = own(&server, "wt");
        server.sh(&format!(
            "cd {path}; {work}; test -z \"$(git status --porcelain)\""
        ))?;
        let mut request = due(&server, &path);
        request.keep_ignored_files = true;
        let outcome = server.cleanup.remove(request).await;
        match file {
            Some(file) => {
                assert_eq!(
                    kept(outcome),
                    format!("has ignored files ({file})"),
                    "{work}"
                );
                assert!(is_there(&path), "{work}");
            }
            None => assert!(
                matches!(outcome, WorktreeRemoval::Removed { .. }),
                "{work}: {outcome:?}"
            ),
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_locked_worktree_stays() -> Result<()> {
    let server = server().await?;
    let path = own(&server, "wt");
    server.sh(&format!("cd repo; git worktree lock --reason mine {path}"))?;
    let outcome = server.cleanup.remove(due(&server, &path)).await;
    assert_eq!(kept(outcome), "worktree is locked");
    assert!(is_there(&path));
    Ok(())
}

#[tokio::test]
async fn only_worktrees_of_the_projects_repository_go() -> Result<()> {
    let server = server().await?;
    server.sh(&format!(
        "git clone -q repo {0}; mkdir {1}; echo a > {1}/a; git init -q other; cd other; \
         echo a > a; git add a; git commit -q -m one; git worktree add -q -b feature {2}",
        own(&server, "clone"),
        own(&server, "plain"),
        own(&server, "other"),
    ))?;
    for name in ["clone", "plain"] {
        let path = own(&server, name);
        let outcome = server.cleanup.remove(due(&server, &path)).await;
        assert_eq!(kept(outcome), "not a linked worktree", "{name}");
        assert!(is_there(&path));
    }
    let path = own(&server, "other");
    let outcome = server.cleanup.remove(due(&server, &path)).await;
    let WorktreeRemoval::Failed(reason) = outcome else {
        panic!("{outcome:?}");
    };
    // git's own sentence, without the operation and the folder in front.
    assert_eq!(reason, format!("fatal: '{path}' is not a working tree"));
    assert!(is_there(&path));
    Ok(())
}

#[tokio::test]
async fn a_program_in_it_keeps_it() -> Result<()> {
    let server = server().await?;
    let path = own(&server, "wt");
    let mut program = std::process::Command::new("sleep")
        .arg("600")
        .current_dir(&path)
        .spawn()?;
    let outcome = server.cleanup.remove(due(&server, &path)).await;
    program.kill()?;
    program.wait()?;
    let expected = format!("`sleep` (process {}) runs in it", program.id());
    assert_eq!(kept(outcome), expected);
    assert!(is_there(&path));
    Ok(())
}

#[tokio::test]
async fn projects_and_other_threads_in_it_keep_it() -> Result<()> {
    let server = server().await?;
    let path = own(&server, "wt");
    server
        .thread("mine", "project", Some(&path), "completed")
        .await?;
    let mut request = due(&server, &path);
    let outcome = server.cleanup.remove(request.clone()).await;
    assert_eq!(kept(outcome), "a thread uses it");
    request.threads = vec![ThreadId::try_from("mine".to_owned())?];

    let inside = format!("{path}/inside");
    server
        .thread("inside", "project", Some(&inside), "completed")
        .await?;
    let outcome = server.cleanup.remove(request.clone()).await;
    assert_eq!(kept(outcome), "a thread uses it");
    let change = |sql: &'static str, value: String| {
        let made = server.store.write(move |tx| tx.run(sql, [value]));
        async {
            made.await
                .map_err(|error: talia_store::Error| anyhow::Error::from(error))
        }
    };
    change(
        "DELETE FROM orchestration_v2_projection_threads WHERE thread_id = ?1",
        "inside".to_owned(),
    )
    .await?;

    let moved = "UPDATE projection_projects SET workspace_root = ?1";
    change(moved, inside).await?;
    let outcome = server.cleanup.remove(request.clone()).await;
    assert_eq!(kept(outcome), "contains a project checkout");
    change(moved, format!("{}/repo", server.root)).await?;
    let tracked = "UPDATE projection_projects SET tracked_folders_json = ?1";
    let folder = json!([{ "name": "x", "path": format!("{path}/x") }]);
    change(tracked, folder.to_string()).await?;
    let outcome = server.cleanup.remove(request.clone()).await;
    assert_eq!(kept(outcome), "contains a project checkout");
    change(tracked, "[]".to_owned()).await?;
    assert!(is_there(&path));

    let outcome = server.cleanup.remove(request).await;
    assert!(
        matches!(outcome, WorktreeRemoval::Removed { .. }),
        "{outcome:?}"
    );
    Ok(())
}

/// The caller looks last, once everything slow is done.
#[tokio::test]
async fn what_happened_in_the_meantime_keeps_it() -> Result<()> {
    let server = server().await?;
    let path = own(&server, "wt");
    let mut request = due(&server, &path);
    request.kept_since = Arc::new(|| Box::pin(async { Some("the thread runs again".into()) }));
    let outcome = server.cleanup.remove(request.clone()).await;
    assert_eq!(kept(outcome), "the thread runs again");
    // Work that comes even later is seen by the last look at the files.
    let late = path.clone();
    request.kept_since = Arc::new(move || {
        let file = Path::new(&late).join("late");
        Box::pin(async move {
            std::fs::write(file, "late").ok();
            None
        })
    });
    let outcome = server.cleanup.remove(request.clone()).await;
    assert_eq!(kept(outcome), "has uncommitted changes (1 file)");
    assert!(is_there(&path));
    server.sh(&format!("rm {path}/late"))?;
    let late = path.clone();
    request.kept_since = Arc::new(move || {
        let nested = Path::new(&late).join("ignored/.git");
        Box::pin(async move {
            std::fs::create_dir_all(nested).ok();
            None
        })
    });
    let outcome = server.cleanup.remove(request.clone()).await;
    assert_eq!(kept(outcome), "contains a nested Git repository");
    server.sh(&format!("rm -r {path}/ignored"))?;
    let late = path.clone();
    let repo = format!("{}/repo", server.root);
    request.kept_since = Arc::new(move || {
        let (late, repo) = (late.clone(), repo.clone());
        Box::pin(async move {
            let git = |args: &[&str]| {
                let made = std::process::Command::new("git").args(args).output();
                assert!(made.expect("git").status.success(), "{args:?}");
            };
            git(&["-C", &repo, "branch", "elsewhere", "feature"]);
            git(&["-C", &late, "checkout", "-q", "elsewhere"]);
            None
        })
    });
    let outcome = server.cleanup.remove(request).await;
    assert_eq!(kept(outcome), "repository or branch changed since check");
    assert!(is_there(&path));
    Ok(())
}

const UNCHANGED: ShippedRule = ShippedRule {
    merged: false,
    unchanged: true,
};
const MERGED: ShippedRule = ShippedRule {
    merged: true,
    unchanged: false,
};

#[tokio::test]
async fn commits_can_be_asked_to_be_shipped() -> Result<()> {
    let server = server().await?;
    let path = own(&server, "wt");
    let mut request = due(&server, &path);
    server.sh(&format!("cd {path}; git commit -q --allow-empty -m two"))?;
    for rule in [UNCHANGED, MERGED] {
        request.only_if = Some(rule);
        let outcome = server.cleanup.remove(request.clone()).await;
        assert!(
            matches!(outcome, WorktreeRemoval::NotShipped(_)),
            "{outcome:?}"
        );
        assert!(is_there(&path));
    }
    // Without a remote the project's own branch counts.
    server.sh("cd repo; git merge -q feature")?;
    request.only_if = Some(UNCHANGED);
    assert_eq!(
        shipped(server.cleanup.remove(request.clone()).await).as_deref(),
        Some("no commits beyond the project branch")
    );
    assert!(!Path::new(&path).exists());

    // With one, only what it is known to have does.
    server.sh(&format!(
        "git init -q --bare origin.git; cd repo; git remote add origin ../origin.git; \
         git push -q -u origin main; git remote set-head origin main; \
         git worktree add -q {path} feature; cd {path}; git commit -q --allow-empty -m three; \
         cd -; git merge -q feature"
    ))?;
    request.sweep = 1;
    let outcome = server.cleanup.remove(request.clone()).await;
    assert_eq!(outcome, WorktreeRemoval::NotShipped(None));
    server.sh("cd repo; git push -q origin main")?;
    assert_eq!(
        shipped(server.cleanup.remove(request).await).as_deref(),
        Some("no commits beyond the default branch")
    );
    Ok(())
}

#[tokio::test]
async fn a_merged_pull_request_ships_them() -> Result<()> {
    let server = server().await?;
    let path = own(&server, "merged");
    server.sh(&format!(
        "git init -q --bare origin.git; cd repo; git remote add origin ../origin.git; \
         git push -q -u origin main; git remote set-head origin main; \
         git worktree add -q -b merged/one {path}; cd {path}; git commit -q --allow-empty -m two"
    ))?;
    let mut request = due(&server, &path);
    "merged/one".clone_into(&mut request.branch);
    request.only_if = Some(UNCHANGED);
    let outcome = server.cleanup.remove(request.clone()).await;
    assert_eq!(outcome, WorktreeRemoval::NotShipped(None));
    request.only_if = Some(MERGED);
    assert_eq!(
        shipped(server.cleanup.remove(request).await).as_deref(),
        Some("pull request was merged")
    );
    Ok(())
}

#[tokio::test]
async fn a_pull_request_that_cannot_be_read_ships_nothing() -> Result<()> {
    let server = server().await?;
    let path = own(&server, "unread");
    server.sh(&format!(
        "git init -q --bare origin.git; cd repo; git remote add origin ../origin.git; \
         git push -q -u origin main; git remote set-head origin main; \
         git worktree add -q -b unread/one {path}; cd {path}; git commit -q --allow-empty -m two"
    ))?;
    let mut request = due(&server, &path);
    "unread/one".clone_into(&mut request.branch);
    request.only_if = Some(MERGED);
    let outcome = server.cleanup.remove(request).await;
    assert!(matches!(outcome, WorktreeRemoval::Failed(_)), "{outcome:?}");
    assert!(is_there(&path));
    Ok(())
}

fn shipped(outcome: WorktreeRemoval) -> Option<String> {
    match outcome {
        WorktreeRemoval::Removed { shipped, .. } => shipped,
        other => panic!("not removed: {other:?}"),
    }
}

/// Nothing says whose they are, so they are told and stay.
#[tokio::test]
async fn folders_of_no_thread_are_only_reported() -> Result<()> {
    let server = server().await?;
    server.sh(&format!(
        "cd repo; git worktree add -q -b free {0}; git worktree add -q -b used {1}; \
         git worktree add -q -b new {2}; mkdir -p {3}/worktrees/repo/plain {3}/worktrees/empty; \
         echo x > {3}/worktrees/repo/plain/x; ln -s {4} {3}/worktrees/link; \
         touch -t $(date -v-2d +%Y%m%d%H%M 2>/dev/null || date -d '2 days ago' +%Y%m%d%H%M) {0} {1} {3}/worktrees/repo/plain {3}/worktrees/empty",
        own(&server, "free"),
        own(&server, "used"),
        own(&server, "new"),
        server.base,
        server.root,
    ))?;
    server
        .thread(
            "deleted",
            "project",
            Some(&own(&server, "used")),
            "completed",
        )
        .await?;
    let deleted = server.store.write(|tx| {
        tx.run(
            "UPDATE orchestration_v2_projection_threads SET deleted_at = 'x'",
            [],
        )
    });
    deleted
        .await
        .map_err(|error: talia_store::Error| anyhow::Error::from(error))?;
    let found = server.cleanup.unused().await;
    let found = found.map_err(|error| anyhow::anyhow!("{error}"))?;
    let found: Vec<_> = found
        .iter()
        .map(|it| (it.path.as_str(), it.reason.as_str(), it.bytes > Some(0)))
        .collect();
    let (free, plain) = (own(&server, "free"), own(&server, "plain"));
    assert_eq!(
        found,
        [
            (free.as_str(), "No thread uses this worktree", true),
            (
                plain.as_str(),
                "No thread uses this folder, and it isn't a git worktree",
                true
            ),
        ]
    );
    assert!(is_there(&free));
    Ok(())
}

/// A turn that starts while its worktree goes gets it back afterwards.
#[tokio::test]
async fn a_restore_waits_for_a_removal() -> Result<()> {
    let server = Arc::new(server().await?);
    let path = own(&server, "wt");
    let thread = thread_at("project", Some("feature"), &path)?;
    let (entered, is_in) = tokio::sync::oneshot::channel();
    let (go, may_go) = tokio::sync::oneshot::channel::<()>();
    let hold = Arc::new(std::sync::Mutex::new(Some((entered, may_go))));
    let mut request = due(&server, &path);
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
    let restores = Arc::clone(&server.restores);
    let restored = tokio::spawn(async move { restores.restore(&thread).await });
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
    assert!(!restored.is_finished());
    go.send(()).ok();
    assert!(matches!(removal.await?, WorktreeRemoval::Removed { .. }));
    restored
        .await?
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    assert!(is_there(&path));
    Ok(())
}

/// What git kept of them goes too, and the thread gets all of it back.
#[tokio::test]
async fn submodules_go_and_come_back_with_their_worktree() -> Result<()> {
    let server = server().await?;
    let path = own(&server, "wt");
    server.sh(&format!(
        "git config --global protocol.file.allow always; git init -q ../sub; \
         cd ../sub; echo s > s; git add s; git commit -q -m 1; \
         cd {path}; git submodule --quiet add $OLDPWD sub; git commit -q -m sub"
    ))?;
    let admin =
        "cd repo; test -e \"$(git rev-parse --git-common-dir)\"/worktrees/*/modules/sub/HEAD";
    server.sh(admin)?;
    let mut request = due(&server, &path);
    request.dry_run = true;
    let outcome = server.cleanup.remove(request.clone()).await;
    assert_eq!(outcome, WorktreeRemoval::WouldRemove { shipped: None });
    assert!(is_there(&path));
    request.dry_run = false;
    let outcome = server.cleanup.remove(request).await;
    assert!(
        matches!(outcome, WorktreeRemoval::Removed { bytes: Some(_), .. }),
        "{outcome:?}"
    );
    assert!(!Path::new(&path).exists());
    assert!(server.sh(admin).is_err());

    let thread = thread_at("project", Some("feature"), &path)?;
    let restored = server.restores.restore(&thread).await;
    restored.map_err(|error| anyhow::anyhow!("{error}"))?;
    server.sh(&format!("test -e {path}/sub/s"))
}

/// The branch and its own log have all that they made.
#[tokio::test]
async fn an_amend_and_a_rebase_on_the_branch_keep_nothing() -> Result<()> {
    let server = server().await?;
    let path = own(&server, "wt");
    server.sh(&format!(
        "cd {path}; for it in b c d; do echo $it > $it; git add $it; git commit -q -m $it; done; \
         git commit -q --amend -m d2; \
         GIT_SEQUENCE_EDITOR='perl -pi -e \"s/pick/edit/ if \\$. == 1\"' git rebase -q -i HEAD~2 2> /dev/null; \
         git commit -q --amend -m c2; git rebase --continue > /dev/null 2>&1;"
    ))?;
    server.sh(&format!(
        "cd repo; echo main > b; git add b; git commit -q -m main; cd {path}; \
         git rebase main > /dev/null 2>&1 || true; echo both > b; git add b; \
         git commit -q -m b2; git rebase --continue > /dev/null 2>&1; \
         git reflog HEAD | grep -q 'commit (amend)'; test $(git rev-list --count main..) = 3"
    ))?;
    let outcome = server.cleanup.remove(due(&server, &path)).await;
    assert!(
        matches!(outcome, WorktreeRemoval::Removed { .. }),
        "{outcome:?}"
    );
    Ok(())
}

#[tokio::test]
async fn a_commit_that_comes_and_goes_in_a_submodule_keeps_it() -> Result<()> {
    let server = server().await?;
    let path = own(&server, "wt");
    server.sh(&format!(
        "git config --global protocol.file.allow always; git init -q ../sub; \
         git -C ../sub commit -q --allow-empty -m 1; cd {path}; \
         git submodule --quiet add $OLDPWD/../sub sub; git commit -q -m sub"
    ))?;
    let mut request = due(&server, &path);
    let sub = format!("{path}/sub");
    request.kept_since = Arc::new(move || {
        for args in [
            &["commit", "-q", "--allow-empty", "-m", "late"][..],
            &["reset", "-q", "--hard", "HEAD~1"],
        ] {
            let mut git = std::process::Command::new("git");
            // Not the user's own name, which not every machine has.
            git.args(["-c", "user.name=Test", "-c", "user.email=test@example.com"]);
            let made = git.current_dir(&sub).args(args).output();
            assert!(made.expect("git").status.success(), "{args:?}");
        }
        Box::pin(async { None })
    });
    let outcome = server.cleanup.remove(request).await;
    assert_eq!(
        kept(outcome),
        "submodule has commits not on a remote-tracking ref"
    );
    assert!(is_there(&path));
    Ok(())
}

/// git's own checks look neither at ignored files nor at the rules.
#[tokio::test]
async fn what_comes_after_the_second_look_keeps_it() -> Result<()> {
    for (rule, expected) in [
        (None, "has ignored files (out)"),
        (Some("settings changed"), "settings changed"),
    ] {
        let server = server().await?;
        let path = own(&server, "wt");
        server.sh("echo out >> repo/.git/info/exclude")?;
        let mut request = due(&server, &path);
        request.keep_ignored_files = true;
        let late = Path::new(&path).join("out");
        let looks = std::sync::atomic::AtomicUsize::new(0);
        request.kept_since = Arc::new(move || {
            let is_last = looks.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 1;
            if is_last {
                std::fs::write(&late, "work").expect("a file");
            }
            let reason = rule.filter(|_| is_last).map(str::to_owned);
            Box::pin(async move { reason })
        });
        let outcome = server.cleanup.remove(request).await;
        assert_eq!(kept(outcome), expected);
        assert!(is_there(&path));
    }
    Ok(())
}
