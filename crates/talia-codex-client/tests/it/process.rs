//! Real processes: `/bin/sh` in the place of an app-server.

use std::time::Duration;

use talia_codex_client::{Command, Error, spawn};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

fn shell(script: &str, marker: &str) -> Command {
    Command {
        program: "/bin/sh".to_owned(),
        args: vec!["-c".to_owned(), script.to_owned()],
        env: std::env::vars_os()
            .filter(|(name, _)| name == "PATH")
            .collect(),
        cwd: None,
        marker: marker.to_owned(),
    }
}

fn is_running(pid: &str) -> bool {
    let said = std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", pid])
        .output()
        .expect("ps");
    let state = String::from_utf8_lossy(&said.stdout);
    !state.trim().is_empty() && !state.trim().starts_with('Z')
}

#[tokio::test]
async fn it_talks_and_says_how_it_ended() {
    let command = shell(
        "read line; echo \"got $line\"; echo 'error: bad' >&2; exit 3",
        &format!("talk-{}", std::process::id()),
    );
    let mut connection = spawn(&command).unwrap();
    connection.stdin.write_all(b"hello\n").await.unwrap();
    let mut lines = BufReader::new(connection.stdout).lines();
    assert_eq!(lines.next_line().await.unwrap().unwrap(), "got hello");
    assert_eq!(connection.control.wait().await.code, Some(3));
    assert_eq!(connection.control.stderr_tail().await, "error: bad\n");
}

/// A Mac has no `setsid` program; `perl` does what it does.
const SETSID: &str = if cfg!(target_os = "macos") {
    "setsid() { exec /usr/bin/perl -MPOSIX -e 'setsid; exec @ARGV' \"$@\"; }\n"
} else {
    ""
};

#[tokio::test]
async fn close_ends_what_left_the_group() {
    let marker = format!("group-{}", std::process::id());
    let script = "setsid sleep 60 & echo $!; trap '' TERM; echo ready; while :; do sleep 60; done";
    let connection = spawn(&shell(&format!("{SETSID}{script}"), &marker)).unwrap();
    let mut lines = BufReader::new(connection.stdout).lines();
    let away = lines.next_line().await.unwrap().unwrap();
    lines.next_line().await.unwrap();
    assert!(is_running(&away));
    connection.control.close().await;
    assert_eq!(connection.control.wait().await.signal, Some(9));
    for _ in 0..50 {
        if !is_running(&away) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("{away} still runs");
}

#[tokio::test]
async fn a_missing_program_is_an_error() {
    let mut command = shell("", "missing");
    command.program = "/no/such/codex".to_owned();
    command.args = vec!["app-server".to_owned()];
    let error = spawn(&command).err().unwrap();
    assert!(matches!(error, Error::Spawn { .. }));
    assert_eq!(
        error.to_string(),
        "Failed to spawn Codex App Server process for command: /no/such/codex app-server"
    );
}

/// The watcher of the group is not company.
#[tokio::test]
async fn a_process_that_the_app_server_started_is_seen() {
    let marker = format!("busy-{}", std::process::id());
    let connection = talia_codex_client::spawn(&shell("read line", &marker)).unwrap();
    assert!(!connection.control.busy().await);
    connection.control.close().await;

    let script = "sleep 30 & echo ready; read line";
    let connection = talia_codex_client::spawn(&shell(script, &marker)).unwrap();
    let mut lines = BufReader::new(connection.stdout).lines();
    assert_eq!(lines.next_line().await.unwrap().unwrap(), "ready");
    assert!(connection.control.busy().await);
    connection.control.close().await;
    assert!(!connection.control.busy().await);
}
