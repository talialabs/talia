//! Which terminals a settled thread keeps.

use serde_json::json;
use talia_contracts::NonBlankString;
use talia_terminal::{CloseRequest, MetadataStream};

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

/// The shell of such a terminal can be anywhere, and it runs no command.
#[tokio::test]
async fn an_open_terminal_is_in_the_folder_it_was_started_in() -> anyhow::Result<()> {
    let server = server()?;
    // By its own name, as the callers ask too: a Mac reaches the temporary
    // folder through a link.
    let home = server.home.path().canonicalize()?;
    for folder in ["wt/src", "wt2", "elsewhere"] {
        std::fs::create_dir_all(home.join(folder))?;
    }
    std::os::unix::fs::symlink(home.join("wt"), home.join("alias"))?;
    let is_open = async |name: &str| server.terminals.is_open_in(&[home.join(name)]).await;
    let mut request = server.open_script("t1", "cd /; read -r _")?;
    request.cwd = home.join("alias/src").display().to_string();
    server.terminals.open(request.clone()).await?;
    assert!(is_open("wt").await && is_open("alias").await && is_open("wt/src").await);
    assert!(!is_open("wt2").await && !is_open("elsewhere").await);
    // The folder it is for counts as well.
    request.thread_id = "t2".into();
    request.worktree_path = Some(Some(NonBlankString::new(
        home.join("wt2").display().to_string(),
    )?));
    request.cwd = home.join("elsewhere").display().to_string();
    server.terminals.open(request).await?;
    assert!(is_open("wt2").await && is_open("elsewhere").await);
    let request = CloseRequest {
        thread_id: "t1".into(),
        ..CloseRequest::default()
    };
    server.terminals.close(request).await?;
    assert!(!is_open("wt").await && is_open("wt2").await);
    server.terminals.shutdown().await;
    Ok(())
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
