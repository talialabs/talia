//! What Pi leaves behind it.

use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use talia_claude_cli::{PROCESS_MARKER, kill_marked};
use talia_pi::launch::Env;
use talia_pi::rpc::{self, Command, Connection};
use talia_prims::ManualClock;

/// A Mac has no `setsid` program; `perl` does what it does.
const SETSID: &str = if cfg!(target_os = "macos") {
    "setsid() { exec /usr/bin/perl -MPOSIX -e 'setsid; exec @ARGV' \"$@\"; }\n"
} else {
    ""
};

/// False once the process is dead, reaped or not.
fn runs(pid: u64) -> bool {
    let said = std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .expect("ps");
    let state = String::from_utf8_lossy(&said.stdout);
    !state.trim().is_empty() && !state.trim().starts_with('Z')
}

/// Ends what a test started, however the test ends.
struct Started {
    marker: String,
    other: Option<std::process::Child>,
}

impl Drop for Started {
    fn drop(&mut self) {
        if let Some(mut other) = self.other.take() {
            let _ = other.kill();
            let _ = other.wait();
        }
        kill_marked(&self.marker);
    }
}

/// Waits a while for a killed process to be dead.
pub(crate) fn dies(pid: u64) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while runs(pid) && Instant::now() < deadline {
        std::thread::yield_now();
    }
    !runs(pid)
}

fn env() -> Env {
    [("PATH".into(), "/usr/bin:/bin".into())].into()
}

#[tokio::test]
async fn what_a_command_left_running_ends_with_pi() {
    // As Pi's bash does it: a process group of its own, then forgotten. It says
    // who it is once it has left Pi's group.
    let script = r#"setsid sh -c 'echo "{\"type\":\"left\",\"pid\":$$}"; exec sleep 600 >/dev/null 2>&1' & read wait"#;
    let args = ["-c".to_owned(), format!("{SETSID}{script}")];
    let env = env();
    let marker = format!("talia-pi-test-{}", std::process::id());
    let command = Command {
        program: "/bin/sh",
        args: &args,
        env: &env,
        cwd: None,
        marker: marker.clone(),
    };
    // Another's process, with another mark.
    let other = std::process::Command::new("sleep")
        .arg("600")
        .env(PROCESS_MARKER, format!("{marker}-other"))
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let mut started = Started {
        marker: marker.clone(),
        other: Some(other),
    };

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

    assert!(dies(left), "the command goes on after Pi");
    let other = started.other.as_mut().unwrap();
    assert!(
        other.try_wait().unwrap().is_none(),
        "a process of another was killed"
    );
}

/// A check that takes too long is given up, and so is what it started.
#[tokio::test]
async fn what_a_command_that_is_given_up_left_running_ends_too() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("left");
    let script =
        r#"setsid sh -c 'echo $$ > "$0"; exec sleep 600' "$0" >/dev/null 2>&1 & exec sleep 600"#;
    let args = [
        "-c".to_owned(),
        format!("{SETSID}{script}"),
        file.to_str().unwrap().to_owned(),
    ];
    let env = env();
    let marker = format!("talia-pi-test-given-up-{}", std::process::id());
    let command = Command {
        program: "/bin/sh",
        args: &args,
        env: &env,
        cwd: None,
        marker: marker.clone(),
    };
    let _started = Started {
        marker,
        other: None,
    };

    let written = async {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let pid = std::fs::read_to_string(&file)
                .ok()
                .and_then(|text| text.strip_suffix('\n')?.parse::<u64>().ok());
            if let Some(pid) = pid {
                return pid;
            }
            assert!(Instant::now() < deadline, "the command never started");
            tokio::task::yield_now().await;
        }
    };
    let left = tokio::select! {
        _ = rpc::run(&command) => panic!("the command ended by itself"),
        left = written => left,
    };
    assert!(dies(left), "the command goes on after it was given up");
}
