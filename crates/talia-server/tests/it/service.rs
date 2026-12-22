//! The server as `talia service` starts it (`--service`).

use std::process::{Output, Stdio};
use std::time::Duration;

use rustix::process::{Pid, Signal, kill_process};

use crate::server::{Home, PATIENCE, command};

/// Runs a server with `arguments` until its log has `mark`, stops it in order
/// and gives what it wrote to its output, and the log.
async fn run_until(home: &Home, arguments: &[&str], mark: &str) -> (Output, String) {
    let mut command = command(home);
    command
        .env_remove("TALIA_TEST_SESSION")
        .arg("--service")
        .args(arguments)
        .stdout(Stdio::piped());
    let server = command.spawn().expect("the server starts");
    let log = home.state_dir().join("logs/talia.log");
    let read = || std::fs::read_to_string(&log).unwrap_or_default();
    let marked = async {
        while !read().contains(mark) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let marked = tokio::time::timeout(PATIENCE, marked).await;
    assert!(marked.is_ok(), "the log has no {mark:?}:\n{}", read());
    let pid = server.id().and_then(|pid| i32::try_from(pid).ok());
    let pid = pid.and_then(Pid::from_raw).expect("the server runs");
    kill_process(pid, Signal::TERM).expect("the signal is sent");
    let output = tokio::time::timeout(PATIENCE, server.wait_with_output()).await;
    let output = output.expect("the server stops").expect("its output");
    (output, read())
}

/// The output of a service goes to the system's journal.
#[tokio::test]
async fn a_service_prints_no_way_in() {
    let home = Home::new();
    let (output, log) = run_until(&home, &[], "ready on http://127.0.0.1:").await;
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    assert!(!log.contains("token="), "{log}");
}

/// Its network can come later than the server when the machine starts.
#[tokio::test]
async fn a_service_waits_for_its_address() {
    let home = Home::new();
    // Reserved for documentation: no machine has it.
    let arguments = ["--host=192.0.2.1"];
    let (output, log) = run_until(&home, &arguments, "waiting for the address 192.0.2.1:").await;
    assert_eq!(output.status.code(), Some(0), "{log}");
}
