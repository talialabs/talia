//! Gate scripts as the machine runs them, and one run at a time.

use std::time::Duration;

use serde_json::{Value, json};
use talia_contracts_rpc::ScheduledTaskUpsertInput;
use tempfile::TempDir;

use crate::support::{Bench, payload};

const START: i64 = 1_777_622_400_000;
const HOUR: Duration = Duration::from_secs(3_600);

async fn save(bench: &Bench, folder: &Value, script: &str) {
    let input = json!({
        "commandId": "gated",
        "title": "Gated",
        "prompt": "Look.",
        "enabled": true,
        "schedule": {"type": "interval", "everyMs": 3_600_000},
        "projectId": "project-a",
        "threadMode": "new_thread",
        "workspaceStrategy": folder,
        "modelSelection": {"instanceId": "codex", "model": "gpt-5"},
        "runtimeMode": "full-access",
        "interactionMode": "default",
        "gateScript": script,
    });
    let input: ScheduledTaskUpsertInput = payload("scheduledTasks.upsert", &input);
    bench.schedules.upsert(input).await.expect("a saved task");
}

fn worktree(folder: &TempDir) -> Value {
    json!({"type": "existing_worktree", "worktreePath": folder.path(), "branch": "main"})
}

/// The launches asked for after a tick.
async fn launches(bench: &Bench) -> usize {
    for run in bench.schedules.tick().await.expect("a tick") {
        run.await.expect("a run");
    }
    std::mem::take(&mut *bench.stage.asked.lock().expect("asked")).len()
}

#[tokio::test]
async fn a_script_decides_whether_a_timed_run_happens() {
    let folder = TempDir::new().expect("a folder");
    let bench = Bench::new("UTC", START).await;
    save(&bench, &worktree(&folder), "test -f ready").await;

    bench.clock.advance(HOUR).await;
    assert_eq!(launches(&bench).await, 0);
    let row = bench.rows().await.remove(0);
    assert_eq!(row["last_run_status"], "never");
    assert_eq!(row["last_run_error"], Value::Null);
    assert_eq!(row["next_run_at"], "2026-05-01T10:00:00.000Z");

    std::fs::write(folder.path().join("ready"), "").expect("a file");
    bench.clock.advance(HOUR).await;
    assert_eq!(launches(&bench).await, 1);
    assert_eq!(bench.rows().await[0]["last_run_status"], "succeeded");
}

#[tokio::test]
async fn a_script_that_does_not_end_is_stopped() {
    let folder = TempDir::new().expect("a folder");
    let bench = Bench::new("UTC", START).await;
    save(&bench, &worktree(&folder), "sleep 1000").await;

    bench.clock.advance(HOUR).await;
    let mut runs = bench.schedules.tick().await.expect("a tick");
    let run = runs.remove(0);
    // The limit starts once the script does.
    while !run.is_finished() {
        bench.clock.advance(Duration::from_secs(60)).await;
        tokio::task::yield_now().await;
    }
    let row = bench.rows().await.remove(0);
    assert_eq!(row["last_run_status"], "failed");
    assert_eq!(
        row["last_run_error"],
        "Gate script timed out after 60 seconds."
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn what_a_stopped_script_started_ends_with_it() {
    let folder = TempDir::new().expect("a folder");
    let bench = Bench::new("UTC", START).await;
    let script = "sleep 1000 & echo $! > child.tmp && mv child.tmp child; wait";
    save(&bench, &worktree(&folder), script).await;

    bench.clock.advance(HOUR).await;
    let mut runs = bench.schedules.tick().await.expect("a tick");
    let run = runs.remove(0);
    let child = loop {
        if let Ok(written) = std::fs::read_to_string(folder.path().join("child")) {
            break written.trim().to_owned();
        }
        tokio::task::yield_now().await;
    };
    while !run.is_finished() {
        bench.clock.advance(Duration::from_secs(60)).await;
        tokio::task::yield_now().await;
    }
    // Gone, or dead and waiting to be collected.
    let lives = || {
        let stat = std::fs::read_to_string(format!("/proc/{child}/stat"));
        stat.is_ok_and(|stat| !stat.contains(") Z "))
    };
    while lives() {
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn a_script_needs_a_folder() {
    let bench = Bench::new("UTC", START).await;
    save(&bench, &json!({"type": "root"}), "exit 0").await;

    bench.clock.advance(HOUR).await;
    assert_eq!(launches(&bench).await, 0);
    let row = bench.rows().await.remove(0);
    assert_eq!(row["last_run_status"], "failed");
    assert_eq!(
        row["last_run_error"],
        "Could not find the project folder for the gate script."
    );
}

#[tokio::test]
async fn a_task_has_one_run_at_a_time() {
    let bench = Bench::new("UTC", START).await;
    let input = json!({
        "commandId": "slow",
        "title": "Slow",
        "prompt": "Look.",
        "enabled": true,
        "schedule": {"type": "interval", "everyMs": 3_600_000},
        "projectId": "project-a",
        "threadMode": "new_thread",
        "workspaceStrategy": {"type": "root"},
        "modelSelection": {"instanceId": "codex", "model": "gpt-5"},
        "runtimeMode": "full-access",
        "interactionMode": "default",
    });
    let input: ScheduledTaskUpsertInput = payload("scheduledTasks.upsert", &input);
    bench.schedules.upsert(input).await.expect("a saved task");
    *bench.stage.step.lock().expect("the step") = json!({"launch": {"hang": true}});

    bench.clock.advance(HOUR).await;
    let runs = bench.schedules.tick().await.expect("a tick");
    let mut changes = bench.schedules.changes();
    while bench.rows().await[0]["last_run_status"] != "running" {
        changes.changed().await.expect("the tasks");
    }
    let again = bench.schedules.run_now("scheduled-task:slow").await;
    assert_eq!(
        again.expect_err("one run").message,
        "Schedule task is already running."
    );
    // A running row is not due.
    bench.clock.advance(HOUR).await;
    assert!(bench.schedules.tick().await.expect("a tick").is_empty());

    bench.schedules.shutdown().await;
    for run in runs {
        assert_eq!(run.await.expect("a run"), None);
    }
    // The next start finds it as it was left.
    assert_eq!(bench.rows().await[0]["last_run_status"], "running");
}
