//! What a cleanup may remove of the folder of a task in several repositories,
//! and all that keeps a checkout of it or the whole folder.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use serde_json::json;
use talia_kernel::{
    RemovedCheckout, ShippedRule, UnneededWorktree, WorktreePlace, WorktreeRemoval,
};
use talia_model::ThreadId;
use talia_store::Query as _;

use crate::cleanup::due;
use crate::cleanup_folders::while_a_turn_waits;
use crate::fixture::add_thread;
use crate::restore::thread_at;
use crate::task_losses::{
    PROJECT, REMOVE_ALL, Shop, WAIT_ONCE, go_on, lay_out, let_the_others_wait, made_path, pipes,
    shop, started,
};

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

/// A second after it made a worktree, the server refreshes its index once more.
#[tokio::test]
async fn the_servers_own_git_in_a_new_folder_does_not_keep_it() -> Result<()> {
    let shop = shop(false, &[]).await?;
    let server = &shop.server;
    server.sh(
        "mkfifo go; echo '* filter=slow' >> shop/api/.git/info/attributes; \
         git -C shop/api config filter.slow.clean \
         \"case \\\"\\$GIT_INDEX_FILE\\\" in *.talia-refresh) \
         touch '$PWD/started'; read line < '$PWD/go';; esac; cat\"; \
         echo 1 > shop/api/file; git -C shop/api add file; git -C shop/api commit -q -m file",
    )?;
    let started = Path::new(&server.root).join("started");
    // None comes if the clock went to its next second while the worktree was made.
    let mut request = of(&shop, true);
    'made: for attempt in 0..30 {
        request.branch = format!("new-{attempt}");
        request.path = made_path(&shop.create(&request.branch).await)?;
        let until = Instant::now() + Duration::from_secs(3);
        while Instant::now() < until {
            if started.exists() {
                break 'made;
            }
            server
                .store
                .read(|_| Ok::<_, talia_store::Error>(()))
                .await?;
        }
    }
    assert!(started.exists());
    let (cleanup, path) = (Arc::clone(&server.cleanup), request.path.clone());
    let removal = tokio::spawn(async move { cleanup.remove(request).await });
    let_the_others_wait(server).await?;
    assert!(!removal.is_finished());
    go_on(server).await?;
    let outcome = removal.await?;
    let went = matches!(&outcome, WorktreeRemoval::Checkouts { kept, .. } if kept.is_empty());
    assert!(went, "{outcome:?}");
    assert!(!Path::new(&path).exists());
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

type Looked = futures_util::future::BoxFuture<'static, Option<String>>;

/// The request with `then` done when the cleanup looks again right before the
/// project's checkout goes: that of `api` is gone by then.
fn between_the_checkouts(
    shop: &Shop,
    mut request: UnneededWorktree,
    then: impl Fn() -> Looked + Send + Sync + 'static,
) -> UnneededWorktree {
    let api = Path::new(&shop.made).join("api");
    request.kept_since = Arc::new(move || match api.exists() {
        true => Box::pin(async { None }),
        false => then(),
    });
    request
}

/// The project may hold the other repository as a gitlink. Its removal forces
/// git then, which looks at no file any more.
#[tokio::test]
async fn a_file_that_comes_last_keeps_its_checkout() -> Result<()> {
    for is_gitlink in [false, true] {
        for (file, reason) in [
            ("late", "has uncommitted changes (1 file)"),
            ("out", "has ignored files (out)"),
        ] {
            let shop = shop(false, &[]).await?;
            shop.server.sh(&format!(
                "printf 'out\\n' >> shop/.git/info/exclude; cd '{}'; {}",
                shop.made,
                match is_gitlink {
                    true => "git add api 2> /dev/null; git commit -q -m api",
                    false => "echo /api/ >> \"$(git rev-parse --git-common-dir)/info/exclude\"",
                }
            ))?;
            let mut request = of(&shop, true);
            request.keep_ignored_files = true;
            let late = Path::new(&shop.made).join(file);
            let request = between_the_checkouts(&shop, request, move || {
                std::fs::write(&late, "work").expect("a file");
                Box::pin(async { None })
            });
            let (goes, stays) = split(&shop, shop.server.cleanup.remove(request).await);
            let case = format!("{file}, gitlink {is_gitlink}");
            assert_eq!(goes, ["api"], "{case}");
            assert_eq!(stays, [(String::new(), reason.to_owned())], "{case}");
            assert!(is_there(&shop, file), "{case}");
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn who_comes_between_two_checkouts_keeps_the_rest() -> Result<()> {
    let program = Arc::new(std::sync::Mutex::new(None));
    for who in ["rule", "thread", "program"] {
        let shop = shop(false, &[]).await?;
        let (store, made, slot) = (
            shop.server.store.clone(),
            shop.made.clone(),
            Arc::clone(&program),
        );
        let request = between_the_checkouts(&shop, of(&shop, true), move || {
            let (store, made, slot) = (store.clone(), made.clone(), Arc::clone(&slot));
            Box::pin(async move {
                match who {
                    "rule" => return Some("settings changed since check".to_owned()),
                    "thread" => add_thread(&store, "late", PROJECT, Some(&made), "idle")
                        .await
                        .expect("a thread"),
                    _ => {
                        let mut sleep = std::process::Command::new("sleep");
                        let sleep = sleep.arg("600").current_dir(&made).spawn();
                        *slot.lock().expect("lock") = Some(sleep.expect("sleep"));
                    }
                }
                None
            })
        });
        let outcome = shop.server.cleanup.remove(request).await;
        let sleep = program.lock().expect("lock").take();
        let reason = match (who, sleep) {
            ("rule", _) => "settings changed since check".to_owned(),
            ("thread", _) => "a thread uses it".to_owned(),
            (_, sleep) => {
                let mut sleep = sleep.expect("it was started");
                let ended = sleep.kill().and_then(|()| sleep.wait());
                ended.expect("it ends");
                format!("`sleep` (process {}) runs in it", sleep.id())
            }
        };
        let (goes, stays) = split(&shop, outcome);
        assert_eq!(goes, ["api"], "{who}");
        assert_eq!(stays, [(String::new(), reason)], "{who}");
        assert!(is_there(&shop, ".git"), "{who}");
    }
    Ok(())
}

/// Another command of the project's can hold it up for minutes.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_projects_command_does_not_run_on_old_answers() -> Result<()> {
    for late in [
        "echo secret > api/.env",
        "git -C api worktree lock \"$PWD/api\"",
        "sleep 600 > /dev/null 2>&1 & echo $! > \"$OLDPWD/pid\"",
    ] {
        let shop = shop(false, &[]).await?;
        let server = &shop.server;
        server
            .sh("echo .env >> shop/api/.git/info/exclude; echo /api/ >> shop/.git/info/exclude")?;
        let second = made_path(&shop.create("second").await)?;
        let command = format!("{WAIT_ONCE}; {REMOVE_ALL}");
        let project = format!("{}/shop", server.root);
        lay_out(server, &project, &[("remove", &command)]).await?;
        pipes(server)?;
        let mut request = UnneededWorktree {
            path: second.clone(),
            branch: "second".to_owned(),
            ..of(&shop, true)
        };
        request.keep_ignored_files = true;

        let meanwhile = async {
            started(server).await?;
            let release = async {
                let_the_others_wait(server).await?;
                server.sh(&format!("cd '{second}'; {late}"))?;
                go_on(server).await
            };
            let (outcome, released) = tokio::join!(server.cleanup.remove(request), release);
            released?;
            anyhow::Ok(outcome)
        };
        let (first, outcome) = tokio::join!(shop.remove(), meanwhile);
        server.sh("[ ! -e pid ] || kill \"$(cat pid)\"")?;
        let outcome = outcome?;
        assert_eq!(first["_tag"], "Success", "{first}");
        assert!(
            Path::new(&second).join("api/.git").exists(),
            "{late}: {outcome:?}"
        );
        // Only for the first.
        server.sh("[ $(grep -c remove ran) = 1 ]")?;
    }
    Ok(())
}

/// The server can end at any time. What it did not get to is still recorded,
/// and nothing that is there is made again.
#[tokio::test]
async fn half_a_removal_can_be_finished_or_taken_back() -> Result<()> {
    for is_deleted in [true, false] {
        let shop = shop(false, &[]).await?;
        let server = &shop.server;
        server.sh(&format!(
            "printf '/api/\\nmine\\n' >> shop/.git/info/exclude; cd '{}'; echo 1 > mine; \
             git -C api commit -q --allow-empty -m two",
            shop.made
        ))?;
        let killed = between_the_checkouts(&shop, of(&shop, is_deleted), || panic!("killed"));
        let outcome = server.cleanup.remove(killed).await;
        assert!(matches!(outcome, WorktreeRemoval::Failed(_)), "{outcome:?}");
        assert!(!is_there(&shop, "api") && is_there(&shop, "mine"));
        let recorded = server.store.read(|conn| {
            let sql = "SELECT repositories_json FROM task_folders";
            let found = conn.query_row(sql, [], |row| row.get::<_, String>(0));
            found.map_err(talia_store::Error::from)
        });
        let recorded = recorded.await?;
        assert!(recorded.contains("/api"), "{recorded}");

        if is_deleted {
            let outcome = server.cleanup.remove(of(&shop, true)).await;
            assert_eq!(split(&shop, outcome), (vec![String::new()], Vec::new()));
            assert!(!is_there(&shop, "") && records(&shop).await? == 0);
        } else {
            let thread = thread_at(PROJECT, Some("task"), &shop.made)?;
            let restored = server.restores.restore(&thread).await;
            restored.map_err(|error| anyhow!("{error}"))?;
            server.sh(&format!(
                "cd '{}'; [ $(cat mine) = 1 ]; [ $(git -C api branch --show-current) = task ]; \
                 [ $(git -C api log --format=%s -1) = two ]",
                shop.made
            ))?;
        }
    }
    Ok(())
}

/// A person who moved a checkout can still repair it, and git keeps no names of
/// what the project's command deleted.
#[tokio::test]
async fn only_what_the_command_took_is_unregistered() -> Result<()> {
    let shop = shop(false, &[]).await?;
    let server = &shop.server;
    server.sh(&format!(
        "echo /api/ >> shop/.git/info/exclude; mv '{}/api' moved; cd moved; echo 1 > staged",
        shop.made
    ))?;
    let outcome = server.cleanup.remove(of(&shop, true)).await;
    assert_eq!(split(&shop, outcome), (vec![String::new()], Vec::new()));
    server.sh(
        "cd moved; git worktree repair > /dev/null 2>&1; git add staged; \
         [ $(git branch --show-current) = task ]",
    )?;

    for is_asked in [false, true] {
        let shop = crate::task_losses::shop(false, &[("remove", REMOVE_ALL)]).await?;
        match is_asked {
            true => assert_eq!(shop.remove().await["_tag"], "Success"),
            false => {
                let outcome = shop.server.cleanup.remove(of(&shop, true)).await;
                assert_eq!(split(&shop, outcome).1, Vec::new());
            }
        }
        assert!(shop.ran());
        shop.server
            .sh("[ $(git -C shop worktree list | wc -l) = 1 ]; \
             [ $(git -C shop/api worktree list | wc -l) = 1 ]")?;
    }
    Ok(())
}

/// A turn of the thread makes a checkout anew that is gone, and git gives it the
/// metadata's old name. So what is left of the removal waits for whoever has any
/// part of the folder.
#[tokio::test]
async fn what_a_removal_left_waits_for_the_whole_folder() -> Result<()> {
    let shop = shop(false, &[]).await?;
    let api = std::fs::canonicalize(&shop.made)?.join("api");
    let aside = api.with_file_name("api.removing-0a1b2c");
    let note = json!([{
        "adminDir": format!("{}/shop/api/.git/worktrees/api", shop.server.root),
        "entry": { "path": api },
        "mine": { "path": api, "aside": aside, "seen": {
            "folder": "", "metadata": "", "head": "", "index": null,
        }},
    }]);
    let file = format!(
        "{}/../state/storage-cleanup-leftovers.json",
        shop.server.base
    );
    std::fs::write(&file, note.to_string())?;
    std::fs::create_dir(&aside)?;

    let lease = shop.server.leases.open_terminal(&shop.made).await;
    let cleanup = Arc::clone(&shop.server.cleanup);
    let finishing = tokio::spawn(async move { cleanup.finish(false).await.map(|it| it.len()) });
    for _ in 0..50 {
        shop.server.sh("true")?;
        tokio::task::yield_now().await;
        assert!(aside.exists());
    }
    drop(lease);
    finishing.await?.map_err(|error| anyhow!("{error}"))?;
    assert!(!aside.exists() && !Path::new(&file).exists());
    Ok(())
}
