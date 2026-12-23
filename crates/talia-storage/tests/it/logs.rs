//! The provider logs of deleted threads, against what upstream's cleanup left
//! of the same files (`tests/upstream/logs.mjs`).

use std::collections::BTreeSet;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use anyhow::Result;
use futures_util::FutureExt as _;
use serde::Deserialize;
use serde_json::json;
use talia_model::ThreadId;
use talia_provider_logs::thread_log_path;
use talia_store::{Query as _, Store};

use crate::fixture::{Server, rules};

const RECORDED: &str = include_str!("../upstream/expected/logs.json");

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Recorded {
    after_days: u64,
    threads: Vec<Thread>,
    files: Vec<Written>,
    left: BTreeSet<String>,
    entry: Entry,
}

#[derive(Deserialize)]
struct Thread {
    id: String,
    #[serde(default)]
    deleted: bool,
    parent: Option<String>,
    /// The file that upstream names after it, below the folder of the logs.
    file: String,
}

#[derive(Deserialize)]
struct Written {
    name: String,
    days: u64,
    #[serde(default)]
    link: bool,
}

#[derive(Deserialize)]
struct Entry {
    reason: String,
}

fn age(file: &Path, days: u64) -> Result<()> {
    let at = SystemTime::now() - Duration::from_secs(days * 86_400);
    File::options().write(true).open(file)?.set_modified(at)?;
    Ok(())
}

async fn thread(server: &Server, id: &str, parent: Option<&str>, deleted: bool) -> Result<()> {
    let lineage = json!({
        "parentThreadId": parent, "relationshipToParent": parent.map(|_| "subagent"),
        "rootThreadId": parent.unwrap_or(id),
    });
    let own = json!({ "worktreePath": null, "branch": null, "lineage": lineage });
    server.thread(id, 9, own).await?;
    if deleted {
        server.delete(id).await?;
    }
    Ok(())
}

/// A dry run says of the same files that they would go, and leaves them.
#[tokio::test]
async fn the_logs_of_deleted_threads_go_as_upstreams_do() -> Result<()> {
    let recorded: Recorded = serde_json::from_str(RECORDED)?;
    for dry_run in [true, false] {
        let settings = rules(json!({ "logsAfterDays": recorded.after_days }));
        let server = Server::with(settings, dry_run).await?;
        for known in &recorded.threads {
            let named = thread_log_path(Path::new("provider/events.log"), &known.id);
            assert_eq!(named, Path::new(&known.file), "{}", known.id);
            thread(&server, &known.id, known.parent.as_deref(), known.deleted).await?;
        }
        let logs = server.state.join("logs");
        let outside = server.root.join("outside.log");
        std::fs::write(&outside, "mine")?;
        age(&outside, 9)?;
        for file in &recorded.files {
            let target = logs.join(&file.name);
            std::fs::create_dir_all(target.parent().unwrap_or(&logs))?;
            if file.link {
                std::os::unix::fs::symlink(&outside, target)?;
            } else {
                std::fs::write(&target, "x\n")?;
                age(&target, file.days)?;
            }
        }

        let said = server.outcomes().await?;
        let left: BTreeSet<String> = recorded
            .files
            .iter()
            .filter(|file| logs.join(&file.name).exists())
            .map(|file| file.name.clone())
            .collect();
        assert!(outside.exists());
        if dry_run {
            let would = recorded.entry.reason.replace("Removed", "Would remove");
            assert_eq!(said["logs"], format!("kept: {would}"));
            assert_eq!(left.len(), recorded.files.len());
        } else {
            assert_eq!(said["logs"], format!("removed: {}", recorded.entry.reason));
            assert_eq!(left, recorded.left);
        }
    }
    Ok(())
}

/// Upstream gives an id that can name no file the log of what belongs to no
/// thread, and removes that with the thread. Here it stays.
#[tokio::test]
async fn the_log_of_no_thread_stays() -> Result<()> {
    let server = Server::new(rules(json!({ "logsAfterDays": 3 }))).await?;
    thread(&server, "!!!", None, true).await?;
    let folder = server.state.join("logs/provider");
    std::fs::create_dir_all(&folder)?;
    let file = folder.join("events._global.log");
    std::fs::write(&file, "x\n")?;
    age(&file, 9)?;
    assert_eq!(server.outcomes().await?["logs"], "kept: No expired files");
    assert!(file.exists());
    Ok(())
}

/// The provider folder as a link to another one is not followed.
#[tokio::test]
async fn a_linked_folder_of_logs_is_not_entered() -> Result<()> {
    let server = Server::new(rules(json!({ "logsAfterDays": 3 }))).await?;
    thread(&server, "thread:gone", None, true).await?;
    server.sh(
        "mkdir -p elsewhere $STATE/logs; echo x > elsewhere/events.thread-gone.log; \
         touch -t $(date -v-9d +%Y%m%d%H%M 2>/dev/null || date -d '9 days ago' +%Y%m%d%H%M) elsewhere/events.thread-gone.log; \
         ln -s $PWD/elsewhere $STATE/logs/provider",
    )?;
    assert_eq!(server.outcomes().await?["logs"], "kept: No expired files");
    server.sh("test -e elsewhere/events.thread-gone.log")
}

/// A server with one deleted thread and its old log.
async fn one_old_log(dry_run: bool) -> Result<(Server, PathBuf)> {
    let server = Server::with(rules(json!({ "logsAfterDays": 3 })), dry_run).await?;
    thread(&server, "thread:gone", None, true).await?;
    let folder = server.state.join("logs/provider");
    std::fs::create_dir_all(&folder)?;
    let file = folder.join("events.thread-gone.log");
    std::fs::write(&file, "x\n")?;
    age(&file, 9)?;
    Ok((server, file))
}

async fn change(store: Store, sql: &'static str) {
    let made = store.write(move |tx| tx.run(sql, ()));
    made.await
        .map_err(|error: talia_store::Error| error)
        .expect("written");
}

/// What happens between the look at a log and its removal keeps it: the thread
/// is back, the file is written to or its folder is a link by then, or the rule
/// was turned off.
#[tokio::test]
async fn a_log_that_changed_before_its_removal_stays() -> Result<()> {
    for case in ["thread is back", "written to", "linked folder", "rule off"] {
        let (server, file) = one_old_log(false).await?;
        let (store, at) = (server.store.clone(), file.clone());
        let settings = server.settings();
        server.on_lock(Box::new(move || {
            async move {
                match case {
                    "thread is back" => {
                        let sql =
                            "UPDATE orchestration_v2_projection_threads SET deleted_at = NULL";
                        change(store, sql).await;
                    }
                    "written to" => age(&at, 0).expect("touched"),
                    "linked folder" => {
                        let folder = at.parent().expect("a folder");
                        let away = folder.with_file_name("away");
                        std::fs::rename(folder, &away).expect("moved");
                        std::os::unix::fs::symlink(&away, folder).expect("linked");
                    }
                    _ => {
                        let off = serde_json::from_value(rules(json!({}))).expect("settings");
                        settings.send_replace(Arc::new(off));
                    }
                }
            }
            .boxed()
        }));
        assert_eq!(
            server.outcomes().await?["logs"],
            "kept: No expired files",
            "{case}"
        );
        assert!(file.exists(), "{case}");
    }
    Ok(())
}

/// The thread stays locked until its log is gone.
#[tokio::test]
async fn the_lock_is_held_while_the_log_goes() -> Result<()> {
    let (server, file) = one_old_log(false).await?;
    let (read, locks) = (server.on_read(), Arc::clone(&server.locks));
    let held = Arc::new(Mutex::new(Vec::new()));
    let (seen, at) = (Arc::clone(&held), file.clone());
    server.on_lock(Box::new(move || {
        async move {
            *read.lock().expect("lock") = Some(Box::new(move || {
                if at.exists() {
                    let id = ThreadId::try_from("thread:gone".to_owned()).expect("an id");
                    let taken = locks.thread(id).now_or_never().is_none();
                    seen.lock().expect("lock").push(taken);
                }
            }));
        }
        .boxed()
    }));
    assert_eq!(
        server.outcomes().await?["logs"],
        "removed: Removed 1 rotated log"
    );
    assert!(!file.exists());
    let held = held.lock().expect("lock");
    assert!(
        !held.is_empty() && held.iter().all(|taken| *taken),
        "{held:?}"
    );
    Ok(())
}

/// A row whose parent is no text stops nothing.
#[tokio::test]
async fn a_damaged_parent_does_not_stop_the_rule() -> Result<()> {
    let (server, file) = one_old_log(false).await?;
    change(
        server.store.clone(),
        "UPDATE orchestration_v2_projection_threads
         SET payload_json = json_set(payload_json, '$.lineage.parentThreadId', 5)",
    )
    .await;
    assert_eq!(
        server.outcomes().await?["logs"],
        "removed: Removed 1 rotated log"
    );
    assert!(!file.exists());
    Ok(())
}
