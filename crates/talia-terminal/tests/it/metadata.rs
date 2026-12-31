//! The feed of terminals and what is said about running commands.

use std::io::Write as _;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use talia_prims::ManualClock;
use talia_terminal::{AttachRequest, CloseRequest, MetadataStream};

use crate::support::{Follow, PATIENCE, Server, config, server, terminals_at};

/// Reads the feed until an event matches, and gives it.
async fn until(
    feed: &mut MetadataStream,
    matches: impl Fn(&Value) -> bool,
) -> anyhow::Result<Value> {
    let mut seen = Vec::new();
    loop {
        let event = tokio::time::timeout(PATIENCE, feed.next())
            .await
            .map_err(|_| anyhow::anyhow!("nothing came; got {seen:#?}"))?;
        let event = serde_json::to_value(event)?;
        if matches(&event) {
            return Ok(event);
        }
        seen.push(event);
    }
}

fn upsert(running: bool, label: &'static str) -> impl Fn(&Value) -> bool {
    move |event| {
        event["terminal"]["hasRunningSubprocess"] == running && event["terminal"]["label"] == label
    }
}

fn activity(running: bool) -> impl Fn(&Value) -> bool {
    move |event| event["type"] == "activity" && event["hasRunningSubprocess"] == running
}

fn attach(server: &Server, thread: &str) -> AttachRequest {
    AttachRequest {
        thread_id: thread.into(),
        terminal_id: "term-1".into(),
        cwd: Some(server.cwd()),
        ..AttachRequest::default()
    }
}

#[tokio::test]
async fn the_feed_follows_a_terminal_and_the_command_it_runs() -> anyhow::Result<()> {
    let server = server()?;
    let mut feed = server.terminals.watch_metadata();
    let first = until(&mut feed, |_| true).await?;
    assert_eq!(first["type"], "snapshot");
    assert_eq!(first["terminals"], json!([]));
    assert!(first["managerId"].is_string(), "{first}");

    server.terminals.open(server.open("t1", "term-1")).await?;
    let started = until(&mut feed, |event| event["type"] == "upsert").await?;
    assert_eq!(started["terminal"]["status"], "running");
    assert_eq!(started["terminal"]["label"], "Terminal 1");
    // With no mark of a shell's integration, the pinned app is told what it was:
    // there is no `lastCommandExitCode`, not even a null one.
    assert!(started["terminal"].get("lastCommandExitCode").is_none());

    let mut follow = Follow::new(server.terminals.attach(attach(&server, "t1"), "v1").await?);
    server.type_line("t1", "sleep 30\n").await?;
    until(&mut feed, upsert(true, "sleep")).await?;
    let event = follow.until(activity(true)).await?;
    assert_eq!(event["label"], "sleep");

    server.type_line("t1", "\u{3}").await?;
    until(&mut feed, upsert(false, "Terminal 1")).await?;
    follow.until(activity(false)).await?;

    // Another reader starts with what there is now.
    let mut later = server.terminals.watch_metadata();
    let list = until(&mut later, |_| true).await?;
    assert_eq!(list["terminals"][0]["threadId"], "t1");

    let close = CloseRequest {
        thread_id: "t1".into(),
        ..CloseRequest::default()
    };
    server.terminals.close(close).await?;
    let removed = until(&mut feed, |event| event["type"] == "remove").await?;
    assert_eq!(removed["terminalId"], "term-1");
    server.terminals.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_command_that_replaces_the_shell_is_reported() -> anyhow::Result<()> {
    let server = server()?;
    let mut feed = server.terminals.watch_metadata();
    // The list first: read after the opening, on a slow machine, it can hold the
    // command already, and then no change of its own follows.
    until(&mut feed, |_| true).await?;
    let request = server.open_script("t1", "exec sleep 30")?;
    server.terminals.open(request).await?;
    until(&mut feed, upsert(true, "sleep")).await?;
    server.terminals.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_reader_that_falls_behind_gets_the_whole_list_again() -> anyhow::Result<()> {
    let server = server()?;
    let mut feed = server.terminals.watch_metadata();
    until(&mut feed, |_| true).await?;
    server.terminals.open(server.open("t1", "term-1")).await?;
    for cols in 0..300 {
        let grid = (80 + cols % 2, 24);
        server.terminals.resize("t1", "term-1", grid, None).await?;
    }
    let event = until(&mut feed, |_| true).await?;
    assert_eq!(event["type"], "snapshot");
    assert_eq!(event["terminals"].as_array().map(Vec::len), Some(1));
    server.terminals.shutdown().await;
    Ok(())
}

/// Lets this much time pass, until the only thing that goes on is the wait for the next look.
async fn passes(clock: &ManualClock, time: Duration) -> anyhow::Result<()> {
    clock.advance(time).await;
    let looked = async {
        while clock.sleepers() != 1 {
            tokio::task::yield_now().await;
            clock.advance(Duration::ZERO).await;
        }
    };
    let looked = tokio::time::timeout(PATIENCE, looked).await;
    looked.map_err(|_| anyhow::anyhow!("{} sleeps", clock.sleepers()))
}

/// Whether the only terminal is told as busy.
async fn is_busy(server: &Server) -> anyhow::Result<Value> {
    let first = until(&mut server.terminals.watch_metadata(), |_| true).await?;
    Ok(first["terminals"][0]["hasRunningSubprocess"].clone())
}

/// The programs of a shell's startup files: each is there for one look, and the last one stays.
#[tokio::test]
async fn a_shell_that_starts_is_not_busy_with_its_short_programs() -> anyhow::Result<()> {
    const LOOK: Duration = Duration::from_secs(10);
    let home = tempfile::tempdir()?;
    let clock = ManualClock::at(0);
    let mut config = config(home.path());
    config.subprocess_poll = LOOK;
    let terminals = terminals_at(Arc::new(clock.clone()), config, None);
    let server = Server { terminals, home };
    let pipe = |name: &str| server.home.path().join(name);
    let made = std::process::Command::new("mkfifo")
        .args(["start", "one", "two"].map(pipe))
        .status()?;
    anyhow::ensure!(made.success(), "no pipes");
    // Who opens a pipe to write waits until the program there has opened it to read.
    let opened = |name: &str| std::fs::OpenOptions::new().write(true).open(pipe(name));

    let script = "read x < start; cat one; cat two";
    server
        .terminals
        .open(server.open_script("t1", script)?)
        .await?;
    passes(&clock, Duration::from_secs(1)).await?;
    assert_eq!(is_busy(&server).await?, false);

    opened("start")?.write_all(b"\n")?;
    let one = opened("one")?;
    passes(&clock, LOOK).await?;
    assert_eq!(is_busy(&server).await?, false, "the first program");
    drop(one);
    let two = opened("two")?;
    passes(&clock, LOOK).await?;
    assert_eq!(is_busy(&server).await?, false, "the second one");
    passes(&clock, LOOK).await?;
    assert_eq!(is_busy(&server).await?, true, "it stays");

    drop(two);
    let ends = async {
        loop {
            clock.advance(Duration::from_millis(20)).await;
        }
    };
    tokio::select! {
        () = server.terminals.shutdown() => Ok(()),
        () = ends => Ok(()),
    }
}
