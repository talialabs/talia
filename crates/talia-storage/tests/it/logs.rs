//! The provider logs of deleted threads, against what upstream's cleanup left
//! of the same files (`tests/upstream/logs.mjs`).

use std::collections::BTreeSet;
use std::fs::File;
use std::path::Path;
use std::time::{Duration, SystemTime};

use anyhow::Result;
use serde::Deserialize;
use serde_json::json;
use talia_provider_logs::thread_log_path;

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
         touch -d '9 days ago' elsewhere/events.thread-gone.log; \
         ln -s $PWD/elsewhere $STATE/logs/provider",
    )?;
    assert_eq!(server.outcomes().await?["logs"], "kept: No expired files");
    server.sh("test -e elsewhere/events.thread-gone.log")
}
