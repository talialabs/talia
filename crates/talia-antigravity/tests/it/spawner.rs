//! Real processes: what the agent leaves behind.

use std::sync::Arc;

use talia_acp::testing::soon;
use talia_antigravity::spawner::Marked;
use talia_claude_cli::{Command, Spawner, process_env};
use talia_prims::{SystemClock, SystemRandom, Uuids};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};

/// A command in a process group of its own, which holds the agent's output.
#[tokio::test]
async fn what_runs_in_a_group_of_its_own_ends_with_the_agent() {
    let clock = Arc::new(SystemClock::new());
    let spawner = Marked(Arc::new(Uuids::new(Arc::new(SystemRandom), clock)));
    let command = Command {
        program: "/bin/sh".to_owned(),
        args: vec![
            "-c".to_owned(),
            // It says its number only once it is in its own group.
            "setsid sh -c 'echo $$; exec sleep 600' & exec sleep 600".to_owned(),
        ],
        env: process_env(),
        cwd: None,
    };
    let connection = spawner.spawn(&command, None).unwrap();
    let mut output = BufReader::new(connection.stdout);
    let mut line = String::new();
    soon("the command to start", output.read_line(&mut line))
        .await
        .unwrap();
    let left = format!("/proc/{}", line.trim());
    connection.control.kill();
    let mut rest = Vec::new();
    let ended = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        output.read_to_end(&mut rest),
    )
    .await;
    if ended.is_err() {
        // Do not leave it running when the test fails.
        let pid = line
            .trim()
            .parse()
            .ok()
            .and_then(rustix::process::Pid::from_raw);
        let _ = pid.map(|pid| rustix::process::kill_process(pid, rustix::process::Signal::KILL));
    }
    assert!(ended.is_ok(), "the output was never closed");
    soon("the agent to be reaped", connection.control.wait()).await;
    soon("the command to be gone", async {
        // A killed process can be a zombie for a moment.
        while std::fs::read(format!("{left}/environ")).is_ok_and(|it| !it.is_empty()) {
            tokio::task::yield_now().await;
        }
    })
    .await;
}
