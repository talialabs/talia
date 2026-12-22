//! What a cleanup may remove of the folder of a task in several repositories,
//! and all that keeps a checkout of it or the whole folder.

use std::path::Path;
use std::sync::Arc;

use anyhow::{Result, anyhow};
use serde_json::json;
use talia_kernel::{
    RemovedCheckout, ShippedRule, UnneededWorktree, WorktreePlace, WorktreeRemoval,
};
use talia_model::ThreadId;
use talia_store::Query as _;

use crate::cleanup::due;
use crate::cleanup_folders::while_a_turn_waits;
use crate::restore::thread_at;
use crate::task_losses::{PROJECT, REMOVE_ALL, Shop, shop};

const HOLDS_KEPT: &str = "holds a repository that was kept";

/// The request for the folder of a deleted thread, or of a thread `t` that is
/// still there.
fn of(shop: &Shop, is_deleted: bool) -> UnneededWorktree {
    UnneededWorktree {
        project_root: format!("{}/shop", shop.server.root),
        branch: "task".to_owned(),
        threads: match is_deleted {
            true => Vec::new(),
            false => vec![talia_kernel::testing::id("t")],
        },
        ..due(&shop.server, &shop.made)
    }
}

/// Paths in the folder: what goes, and what stays with its reason.
type Split = (Vec<String>, Vec<(String, String)>);

fn split(shop: &Shop, outcome: WorktreeRemoval) -> Split {
    let WorktreeRemoval::Checkouts { removed, kept, .. } = outcome else {
        panic!("{outcome:?}");
    };
    let within = |path: String| {
        let below = path.strip_prefix(&shop.made);
        let below = below.unwrap_or_else(|| panic!("{path} is not in the folder"));
        below.trim_start_matches('/').to_owned()
    };
    let removed = removed.into_iter();
    (
        removed
            .map(|RemovedCheckout { path, .. }| within(path))
            .collect(),
        kept.into_iter()
            .map(|(path, reason)| (within(path), reason))
            .collect(),
    )
}

fn kept(outcome: WorktreeRemoval) -> String {
    match outcome {
        WorktreeRemoval::Kept(reason) => reason,
        other => panic!("not kept: {other:?}"),
    }
}

fn is_there(shop: &Shop, path: &str) -> bool {
    Path::new(&shop.made).join(path).symlink_metadata().is_ok()
}

async fn records(shop: &Shop) -> Result<usize> {
    let count = shop.server.store.read(|conn| {
        let sql = "SELECT count(*) FROM task_folders";
        let count = conn.query_row(sql, [], |row| row.get::<_, i64>(0));
        count.map_err(talia_store::Error::from)
    });
    Ok(usize::try_from(count.await?)?)
}

#[tokio::test]
async fn a_task_folder_that_is_due_goes_whole_and_its_branches_stay() -> Result<()> {
    for (plain, is_deleted) in [(false, true), (true, true), (false, false), (true, false)] {
        let shop = shop(plain, &[]).await?;
        let case = format!("plain {plain}, deleted {is_deleted}");
        // Commits that were never pushed are on the branch.
        shop.server.sh(&format!(
            "git -C '{}/api' commit -q --allow-empty -m two",
            shop.made
        ))?;
        let mut request = of(&shop, is_deleted);
        let goes = vec!["api".to_owned(), String::new()];
        request.dry_run = true;
        let would = split(&shop, shop.server.cleanup.remove(request.clone()).await);
        assert_eq!(would, (goes.clone(), Vec::new()), "{case}");
        assert!(is_there(&shop, "api/.git"), "{case}");
        assert_eq!(records(&shop).await?, 1, "{case}");

        request.dry_run = false;
        let went = split(&shop, shop.server.cleanup.remove(request.clone()).await);
        assert_eq!(went, (goes, Vec::new()), "{case}");
        assert!(!is_there(&shop, ""), "{case}");
        shop.server
            .sh("[ $(git -C shop/api log --format=%s -1 task) = two ]")?;
        let again = shop.server.cleanup.remove(request).await;
        assert_eq!(again, WorktreeRemoval::Missing, "{case}");

        // Only a thread that is still there may need it again.
        assert_eq!(records(&shop).await?, usize::from(!is_deleted), "{case}");
        if !is_deleted {
            let thread = thread_at(PROJECT, Some("task"), &shop.made)?;
            let restored = shop.server.restores.restore(&thread).await;
            restored.map_err(|error| anyhow!("{error}"))?;
            shop.server.sh(&format!(
                "cd '{}/api'; [ $(git branch --show-current) = task ]; \
                 [ $(git log --format=%s -1) = two ]",
                shop.made
            ))?;
        }
    }
    Ok(())
}

/// Whether the project's folder is no repository, what is done in the folder,
/// what goes, and what stays.
type Work = (
    bool,
    &'static str,
    &'static [&'static str],
    &'static [(&'static str, &'static str)],
);

const KEPT: &[Work] = &[
    (
        false,
        "echo work > api/work",
        &[],
        &[
            ("api", "has uncommitted changes (1 file)"),
            ("", HOLDS_KEPT),
        ],
    ),
    (
        false,
        "echo work > work",
        &["api"],
        &[("", "has uncommitted changes (1 file)")],
    ),
    (
        false,
        "git -C api checkout -q --detach",
        &[],
        &[("api", "repository or branch changed"), ("", HOLDS_KEPT)],
    ),
    (
        false,
        "git checkout -q -b other",
        &["api"],
        &[("", "repository or branch changed")],
    ),
    (
        false,
        "touch \"$(git -C api rev-parse --git-dir)/MERGE_HEAD\"",
        &[],
        &[("api", "repository or branch changed"), ("", HOLDS_KEPT)],
    ),
    (
        false,
        "echo out/ >> \"$(git -C api rev-parse --git-common-dir)/info/exclude\"; \
         git init -q api/out; echo work > api/out/a",
        &[],
        &[
            ("api", "contains a nested Git repository"),
            ("", HOLDS_KEPT),
        ],
    ),
    (
        false,
        "git -C api worktree lock \"$PWD/api\"",
        &[],
        &[("api", "worktree is locked"), ("", HOLDS_KEPT)],
    ),
    // Beside the checkouts.
    (
        true,
        "echo notes > notes.txt",
        &["api"],
        &[("", "has files that exist only in this folder")],
    ),
    (
        true,
        "echo work > api/work",
        &[],
        &[("api", "has uncommitted changes (1 file)")],
    ),
];

#[tokio::test]
async fn work_in_a_checkout_keeps_it_and_what_holds_it() -> Result<()> {
    for (plain, work, goes, stays) in KEPT {
        let shop = shop(*plain, &[]).await?;
        shop.server.sh(&format!("cd '{}'; {work}", shop.made))?;
        let goes: Vec<String> = goes.iter().map(|&it| it.to_owned()).collect();
        let stays: Vec<(String, String)> = stays
            .iter()
            .map(|&(path, reason)| (path.to_owned(), reason.to_owned()))
            .collect();
        let mut request = of(&shop, true);
        request.dry_run = true;
        let would = split(&shop, shop.server.cleanup.remove(request.clone()).await);
        assert_eq!(would, (goes.clone(), stays.clone()), "{work}");
        assert!(is_there(&shop, "api/.git"), "{work}");

        request.dry_run = false;
        let went = split(&shop, shop.server.cleanup.remove(request).await);
        assert_eq!(went, (goes.clone(), stays), "{work}");
        assert_eq!(is_there(&shop, "api/.git"), goes.is_empty(), "{work}");
        assert!(is_there(&shop, ""), "{work}");
        // What stays is still known as a task's.
        assert_eq!(records(&shop).await?, 1, "{work}");
    }
    Ok(())
}

#[tokio::test]
async fn ignored_files_keep_a_checkout_when_asked() -> Result<()> {
    let shop = shop(false, &[]).await?;
    // The project ignores the folder of its other repository, as projects do.
    shop.server.sh(&format!(
        "printf '/api/\\nout\\nnode_modules\\n' >> shop/.git/info/exclude; \
         printf 'out\\n' >> shop/api/.git/info/exclude; \
         mkdir '{0}/node_modules'; echo 1 > '{0}/node_modules/a'; echo 1 > '{0}/api/out'",
        shop.made
    ))?;
    let mut request = of(&shop, true);
    request.keep_ignored_files = true;
    let outcome = shop.server.cleanup.remove(request.clone()).await;
    let because = [("api", "has ignored files (out)"), ("", HOLDS_KEPT)]
        .map(|(path, reason)| (path.to_owned(), reason.to_owned()));
    assert_eq!(split(&shop, outcome), (Vec::new(), because.to_vec()));

    shop.server.sh(&format!("rm '{}/api/out'", shop.made))?;
    let (_, stays) = split(&shop, shop.server.cleanup.remove(request).await);
    assert_eq!(stays, Vec::new());
    assert!(!is_there(&shop, ""));
    Ok(())
}

#[tokio::test]
async fn who_uses_any_part_of_it_keeps_all_of_it() -> Result<()> {
    let shop = shop(false, &[]).await?;
    let server = &shop.server;
    let mut request = of(&shop, false);
    let api = format!("{}/api", shop.made);
    server
        .thread("other", PROJECT, Some(&api), "completed")
        .await?;
    let outcome = server.cleanup.remove(request.clone()).await;
    assert_eq!(kept(outcome), "a thread uses it");
    // A place in it is the whole folder's.
    let WorktreePlace::Task { root, worktree } = server.cleanup.place(&api).await else {
        panic!("not a task folder");
    };
    assert_eq!(root, Path::new(&shop.made).canonicalize()?);
    assert_eq!(worktree, Path::new(&api).canonicalize()?);
    let of_the_other = UnneededWorktree {
        path: api.clone(),
        threads: vec![ThreadId::try_from("other".to_owned())?],
        ..request.clone()
    };
    let outcome = server.cleanup.remove(of_the_other).await;
    assert_eq!(kept(outcome), "belongs to a task in several repositories");

    server
        .store
        .write(|tx| tx.run("DELETE FROM orchestration_v2_projection_threads", []))
        .await?;
    server.project("inside", "inside", &json!([])).await?;
    let moved = "UPDATE projection_projects SET workspace_root = ?1 WHERE project_id = 'inside'";
    server.store.write(move |tx| tx.run(moved, [api])).await?;
    let outcome = server.cleanup.remove(request.clone()).await;
    assert_eq!(kept(outcome), "contains a project checkout");
    server
        .store
        .write(|tx| {
            tx.run(
                "DELETE FROM projection_projects WHERE project_id = 'inside'",
                [],
            )
        })
        .await?;

    request.kept_since = Arc::new(|| Box::pin(async { Some("the thread runs again".into()) }));
    let outcome = server.cleanup.remove(request.clone()).await;
    assert_eq!(kept(outcome), "the thread runs again");
    // Work that comes even later is seen by the last look at the files.
    let late = Path::new(&shop.made).join("api/late");
    request.kept_since = Arc::new(move || {
        std::fs::write(&late, "late").ok();
        Box::pin(async { None })
    });
    let (goes, stays) = split(&shop, server.cleanup.remove(request).await);
    assert!(goes.is_empty() && stays.len() == 2, "{goes:?} {stays:?}");
    assert!(is_there(&shop, "api/late"));
    Ok(())
}

#[tokio::test]
async fn a_turn_does_not_start_in_a_checkout_that_goes() -> Result<()> {
    let shop = shop(false, &[]).await?;
    let api = format!("{}/api", shop.made);
    let outcome = while_a_turn_waits(&shop.server, of(&shop, false), &api).await?;
    assert_eq!(split(&shop, outcome).1, Vec::new());
    assert!(!is_there(&shop, ""));
    Ok(())
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_program_in_one_checkout_keeps_the_folder() -> Result<()> {
    let shop = shop(false, &[]).await?;
    let mut program = std::process::Command::new("sleep")
        .arg("600")
        .current_dir(format!("{}/api", shop.made))
        .spawn()?;
    let outcome = shop.server.cleanup.remove(of(&shop, true)).await;
    program.kill()?;
    program.wait()?;
    let expected = format!("`sleep` (process {}) runs in it", program.id());
    assert_eq!(kept(outcome), expected);
    assert!(is_there(&shop, "api/.git"));
    Ok(())
}

/// It takes all of the folder and cannot be told what to keep.
#[tokio::test]
async fn the_projects_command_runs_only_for_a_deleted_thread_and_if_all_goes() -> Result<()> {
    for command in ["create", "remove"] {
        let shop = shop(false, &[(command, "true")]).await?;
        let outcome = shop.server.cleanup.remove(of(&shop, false)).await;
        assert_eq!(
            kept(outcome),
            "project lays out its worktree folders by a command"
        );
        assert!(is_there(&shop, "api/.git"));
    }

    let shop = shop(false, &[("remove", REMOVE_ALL)]).await?;
    let server = &shop.server;

    server.sh(&format!("echo work > '{}/api/work'", shop.made))?;
    let (goes, stays) = split(&shop, server.cleanup.remove(of(&shop, true)).await);
    assert!(goes.is_empty() && stays.len() == 2, "{goes:?} {stays:?}");
    assert!(!shop.ran() && is_there(&shop, "api/work"));

    server.sh(&format!("rm '{}/api/work'", shop.made))?;
    let mut request = of(&shop, true);
    request.dry_run = true;
    let would = split(&shop, server.cleanup.remove(request.clone()).await);
    assert!(!shop.ran() && is_there(&shop, "api/.git"));
    request.dry_run = false;
    let went = split(&shop, server.cleanup.remove(request).await);
    assert_eq!(went, would);
    assert!(shop.ran() && !is_there(&shop, ""));
    assert_eq!(records(&shop).await?, 0);
    Ok(())
}

/// Whoever wrote to it from outside may not have it run commands here.
#[tokio::test]
async fn nor_for_a_thread_that_came_through_a_link() -> Result<()> {
    let shop = shop(false, &[("remove", REMOVE_ALL)]).await?;
    let server = &shop.server;
    server
        .thread("linked", PROJECT, Some(&shop.made), "completed")
        .await?;
    server
        .store
        .write(|tx| {
            tx.run(
                "UPDATE orchestration_v2_projection_threads SET deleted_at = 'x',
                   payload_json = json_set(payload_json, '$.deletedAt', 'x',
                     '$.linkOrigin', json('{\"environmentId\":\"e\"}'))",
                [],
            )
        })
        .await?;
    let (_, stays) = split(&shop, server.cleanup.remove(of(&shop, true)).await);
    assert_eq!(stays, Vec::new());
    assert!(!shop.ran() && !is_there(&shop, ""));
    Ok(())
}

const UNCHANGED: ShippedRule = ShippedRule {
    merged: false,
    unchanged: true,
};

/// The rules about commits read the project's checkout; the others have to be
/// pushed or merged.
#[tokio::test]
async fn commits_can_be_asked_to_be_shipped() -> Result<()> {
    let plain = shop(true, &[]).await?;
    let mut request = of(&plain, true);
    request.only_if = Some(UNCHANGED);
    let outcome = plain.server.cleanup.remove(request).await;
    assert_eq!(outcome, WorktreeRemoval::NotShipped(None));

    let shop = shop(false, &[]).await?;
    let mut request = of(&shop, true);
    request.only_if = Some(UNCHANGED);
    let commit = |folder: &str| {
        shop.server.sh(&format!(
            "git -C '{}/{folder}' commit -q --allow-empty -m two",
            shop.made
        ))
    };
    commit("api")?;
    let outcome = shop.server.cleanup.remove(request.clone()).await;
    let because = [
        ("api", "has commits that are not merged or pushed"),
        ("", HOLDS_KEPT),
    ]
    .map(|(path, reason)| (path.to_owned(), reason.to_owned()));
    assert_eq!(split(&shop, outcome), (Vec::new(), because.to_vec()));

    commit("")?;
    request.sweep = 1;
    let outcome = shop.server.cleanup.remove(request.clone()).await;
    assert!(
        matches!(outcome, WorktreeRemoval::NotShipped(_)),
        "{outcome:?}"
    );
    assert!(is_there(&shop, "api/.git"));

    shop.server
        .sh("git -C shop merge -q task; git init -q --bare api.git; \
         git -C shop/api push -q ../../api.git task; cd shop/api; \
         git remote add origin ../../api.git; git fetch -q origin")?;
    request.sweep = 2;
    let outcome = shop.server.cleanup.remove(request).await;
    let WorktreeRemoval::Checkouts { kept, shipped, .. } = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(kept, Vec::new());
    assert_eq!(
        shipped.as_deref(),
        Some("no commits beyond the project branch")
    );
    assert!(!is_there(&shop, ""));
    Ok(())
}

/// Nothing here knows how to make such a folder again.
#[tokio::test]
async fn a_folder_that_is_not_the_servers_own_stays() -> Result<()> {
    let shop = shop(false, &[]).await?;
    let elsewhere = format!("{}/elsewhere", shop.server.root);
    shop.server
        .sh(&format!("cp -r '{}' '{elsewhere}'", shop.made))?;
    let moved = elsewhere.clone();
    shop.server
        .store
        .write(move |tx| {
            tx.run(
                "UPDATE task_folders SET root = ?1, real_root = ?1, project_path = ?1",
                [moved],
            )
        })
        .await?;
    let request = UnneededWorktree {
        path: elsewhere.clone(),
        ..of(&shop, true)
    };
    let outcome = shop.server.cleanup.remove(request).await;
    assert_eq!(kept(outcome), "outside the managed worktree folder");
    assert!(Path::new(&elsewhere).join("api/.git").exists());
    Ok(())
}
