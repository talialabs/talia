//! A full disk, against upstream's answers (`tests/oracle/storage.mjs`).

use std::sync::Arc;

use serde_json::Value;
use talia_acp::error::AcpError;
use talia_antigravity::storage::{CODE, Diagnosed, MESSAGE, disk_full, storage_full};
use talia_claude_cli::{Command, ProcessSpawner, Spawner};

fn fixture() -> Value {
    serde_json::from_str(include_str!("../fixtures/storage.json")).unwrap()
}

#[test]
fn a_log_tells_of_a_full_disk_as_upstream_reads_it() {
    let folder = tempfile::tempdir().unwrap();
    let log = folder.path().join("log");
    for case in fixture()["cases"].as_array().unwrap() {
        let parts = case["parts"].as_array().unwrap().iter();
        let contents: String = parts
            .map(|part| match part.as_str() {
                Some(text) => text.to_owned(),
                None => {
                    let length = part["filler"].as_u64().unwrap() as usize;
                    let line = format!("{}\n", "x".repeat(99));
                    line.chars().cycle().take(length).collect()
                }
            })
            .collect();
        std::fs::write(&log, contents).unwrap();
        assert_eq!(disk_full(&log), case["full"] == true, "{}", case["name"]);
    }
    let told = &fixture()["failure"];
    assert_eq!(
        (told["code"].as_str(), told["message"].as_str()),
        (Some(CODE), Some(MESSAGE))
    );
    assert_eq!(told["retryable"], false);
}

/// How a process that logs `line` and leaves with `status` is seen to end.
#[cfg(unix)]
async fn ended(status: i32, line: &str) -> AcpError {
    let folder = tempfile::tempdir().unwrap();
    let log = folder.path().join("log");
    let script = "printf '%s\\n' \"$0\" > \"$2\"; echo gone >&2; exit \"$3\"";
    let command = Command {
        program: "/bin/sh".to_owned(),
        args: ["-c", script, line, "--log-file"]
            .into_iter()
            .map(str::to_owned)
            .chain([log.display().to_string(), status.to_string()])
            .collect(),
        env: Default::default(),
        cwd: Some(folder.path().to_owned()),
    };
    let connection = Diagnosed(Arc::new(ProcessSpawner::default()))
        .spawn(&command, None)
        .unwrap();
    connection.control.wait().await;
    AcpError::Exited {
        how: String::new(),
        stderr: format!(": {}", connection.control.stderr_tail().await.trim()),
    }
}

#[cfg(unix)]
#[tokio::test]
async fn an_agent_that_leaves_for_a_full_disk_is_known_by_its_log() {
    let line = "E0102 15:04:05 1 store.go:12] save: no space left on device";
    assert!(storage_full(&ended(2, line).await));
    assert!(!storage_full(&ended(1, line).await));
    assert!(!storage_full(
        &ended(2, "E0102 1 store.go:12] save: denied").await
    ));
}
