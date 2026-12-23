//! Real processes: what the agent leaves behind.

use std::sync::Arc;

use talia_acp::error::AcpError;
use talia_acp::testing::soon;
use talia_antigravity::flavor::needs_sign_in;
use talia_antigravity::links::{SignedIn, browser};
use talia_antigravity::spawner::Marked;
use talia_claude_cli::{Command, ProcessSpawner, Spawner, process_env};
use talia_prims::{SystemClock, SystemRandom, Uuids};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};

/// A Mac has no `setsid` program; `perl` does what it does.
const SETSID: &str = if cfg!(target_os = "macos") {
    "setsid() { exec /usr/bin/perl -MPOSIX -e 'setsid; exec @ARGV' \"$@\"; }\n"
} else {
    ""
};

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
            format!("{SETSID}setsid sh -c 'echo $$; exec sleep 600' & exec sleep 600"),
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
    let left = line.trim().to_owned();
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
        while runs(&left) {
            tokio::task::yield_now().await;
        }
    })
    .await;
}

/// An `agy` that says something and then waits, as for a browser.
fn waiting(script: &str) -> Command {
    let mut env = process_env();
    env.insert("BROWSER".into(), browser().into());
    Command {
        program: "/bin/sh".to_owned(),
        args: vec![
            "-c".to_owned(),
            // As Python does: the link in place of `%s`, no shell around it. For
            // `sed`, `&` is what it found.
            format!(
                r#"open() {{ eval "set -- $(printf %s "$BROWSER" | sed "s|%s|$(printf %s "$1" | sed 's/&/\\&/g')|")"; "$@"; }}
                {script}
                exec sleep 600"#
            ),
        ],
        env,
        cwd: None,
    }
}

#[tokio::test]
async fn an_agent_that_asks_for_a_sign_in_is_not_waited_for() {
    let spawner = SignedIn(Arc::new(ProcessSpawner::default()));
    for script in [
        "echo '{}'; echo 'Open the following link to authenticate the ACP server: https://accounts.google.com/o/oauth2/v2/auth?state=s'",
        "echo '{}'; open 'https://accounts.google.com/o/oauth2/v2/auth?response_type=code&redirect_uri=http%3A%2F%2F127.0.0.1%3A8085%2F&state=s'",
    ] {
        let mut agent = spawner.spawn(&waiting(script), None).unwrap();
        let mut output = String::new();
        soon(
            "its output to end",
            agent.stdout.read_to_string(&mut output),
        )
        .await
        .unwrap();
        // The link itself goes no further.
        assert_eq!(output, "{}\n");
        soon("it to end", agent.control.wait()).await;
        let stderr = agent.control.stderr_tail().await;
        assert_eq!(
            stderr,
            "Sign in to Antigravity in Settings before you continue."
        );
        let how = String::new();
        assert!(needs_sign_in(&AcpError::Exited { how, stderr }));
    }
}

#[tokio::test]
async fn an_agent_that_opens_another_page_goes_on() {
    let spawner = SignedIn(Arc::new(ProcessSpawner::default()));
    // Also Google's sign-in, when it is that of a tool, such as `gcloud`.
    let tool = "https://accounts.google.com/o/oauth2/auth?response_type=code\
                &redirect_uri=http%3A%2F%2Flocalhost%3A8085%2F&state=s";
    for page in ["https://example.com/help", tool] {
        let script = format!("open '{page}'; echo first; sleep 0.2; echo second");
        let agent = spawner.spawn(&waiting(&script), None).unwrap();
        let mut lines = BufReader::new(agent.stdout).lines();
        for expected in ["first", "second"] {
            let line = soon("a line", lines.next_line()).await.unwrap();
            assert_eq!(line.as_deref(), Some(expected), "{page}");
        }
        agent.control.kill();
        soon("it to end", agent.control.wait()).await;
    }
}

/// Whether the process is there and has not ended.
fn runs(pid: &str) -> bool {
    let said = std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", pid])
        .output()
        .expect("ps");
    let state = String::from_utf8_lossy(&said.stdout);
    !state.trim().is_empty() && !state.trim().starts_with('Z')
}
