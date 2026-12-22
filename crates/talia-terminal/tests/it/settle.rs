//! Which terminals a settled thread keeps.

use serde_json::json;
use talia_terminal::MetadataStream;

use crate::support::{PATIENCE, alive, gone, server};

/// Reads the feed until the terminal is said to run a command.
async fn busy(feed: &mut MetadataStream, terminal: &str) -> anyhow::Result<()> {
    loop {
        let event = tokio::time::timeout(PATIENCE, feed.next()).await?;
        let event = serde_json::to_value(event)?;
        let seen = &event["terminal"];
        if seen["terminalId"] == json!(terminal) && seen["hasRunningSubprocess"] == true {
            return Ok(());
        }
    }
}

#[tokio::test]
async fn a_running_command_keeps_its_terminal_unless_it_ends_with_the_thread() -> anyhow::Result<()>
{
    let server = server()?;
    let mut feed = server.terminals.watch_metadata();
    let script = "sleep 30";
    let idle = server.terminals.open(server.open("t1", "term-1")).await?;

    let mut request = server.open_script("t1", script)?;
    request.terminal_id = "term-2".into();
    let running = server.terminals.open(request.clone()).await?;
    busy(&mut feed, "term-2").await?;

    request.terminal_id = "term-3".into();
    request.stop_on_settle = Some(true);
    let ending = server.terminals.open(request).await?;

    let pid = |snapshot: &talia_contracts_rpc::TerminalSessionSnapshot| {
        let pid = snapshot.pid.and_then(|pid| i32::try_from(pid).ok());
        pid.ok_or_else(|| anyhow::anyhow!("no process"))
    };
    let (idle, running, ending) = (pid(&idle)?, pid(&running)?, pid(&ending)?);
    assert!(server.terminals.has_active_subprocess("t1").await);
    assert!(!server.terminals.has_active_subprocess("t2").await);

    server.terminals.close_on_settle("t1").await;
    gone(&[idle, ending])?;
    assert!(alive(running));
    server.terminals.shutdown().await;
    gone(&[running])
}
