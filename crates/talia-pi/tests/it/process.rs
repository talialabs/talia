//! What Pi leaves behind it.

use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use talia_claude_cli::PROCESS_MARKER;
use talia_pi::launch::Env;
use talia_pi::rpc::{Command, Connection};
use talia_prims::ManualClock;

/// False once the process is dead, reaped or not.
fn runs(pid: u64) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
        stat.rsplit_once(") ")
            .is_some_and(|(_, rest)| !rest.starts_with('Z'))
    })
}

#[tokio::test]
async fn what_a_command_left_running_ends_with_pi() {
    // As Pi's bash does it: a process group of its own, then forgotten. It says
    // who it is once it has left Pi's group.
    let script = r#"setsid sh -c 'echo "{\"type\":\"left\",\"pid\":$$}"; exec sleep 600 >/dev/null 2>&1' & read wait"#;
    let args = ["-c".to_owned(), script.to_owned()];
    let env: Env = [("PATH".into(), "/usr/bin:/bin".into())].into();
    let marker = format!("talia-pi-test-{}", std::process::id());
    let command = Command {
        program: "/bin/sh",
        args: &args,
        env: &env,
        cwd: None,
        marker: marker.clone(),
    };
    // Another's process, with another mark.
    let mut other = std::process::Command::new("sleep")
        .arg("600")
        .env(PROCESS_MARKER, format!("{marker}-other"))
        .stdout(Stdio::null())
        .spawn()
        .unwrap();

    let clock = ManualClock::default();
    let (connection, mut events) = Connection::spawn(&command, Arc::new(clock.clone())).unwrap();
    let said = events.recv().await.unwrap().unwrap();
    let left = said["pid"].as_u64().unwrap();
    assert!(runs(left));

    let ticking = tokio::spawn(async move {
        loop {
            clock.advance(Duration::from_millis(20)).await;
        }
    });
    connection.terminate().await;
    ticking.abort();

    let deadline = Instant::now() + Duration::from_secs(10);
    while runs(left) && Instant::now() < deadline {
        std::thread::yield_now();
    }
    let outlived = runs(left);
    let spared = other.try_wait().unwrap().is_none();
    other.kill().unwrap();
    other.wait().unwrap();
    if outlived {
        let _ = std::process::Command::new("kill")
            .args(["-KILL", &left.to_string()])
            .status();
    }
    assert!(!outlived, "the command goes on after Pi");
    assert!(spared, "a process of another was killed");
}
