//! `server.signalProcess`, against what upstream's own `signal` answered
//! (`tests/oracle/signal.mjs`).

use std::io;
use std::sync::{Arc, Mutex, PoisonError};

use anyhow::{Context as _, Result};
use serde_json::{Value, json};
use talia_telemetry::{Machine, Procfs, SignalProcess};

use super::Server;
use super::monitor::{CHILD, Proc, SERVER};

type Asked = Arc<Mutex<Vec<(u32, &'static str)>>>;

fn asked(asked: &Asked) -> Vec<(u32, &'static str)> {
    asked
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .drain(..)
        .collect()
}

/// Signals nothing and remembers what it was asked.
fn recorder(fails: Arc<Mutex<bool>>) -> (SignalProcess, Asked) {
    let asked = Asked::default();
    let record = Arc::clone(&asked);
    let signal: SignalProcess = Arc::new(move |pid, signal| {
        let mut record = record.lock().unwrap_or_else(PoisonError::into_inner);
        record.push((pid, signal.as_str()));
        match *fails.lock().unwrap_or_else(PoisonError::into_inner) {
            true => Err(io::Error::from(io::ErrorKind::PermissionDenied)),
            false => Ok(()),
        }
    });
    (signal, asked)
}

#[tokio::test]
async fn a_process_is_signaled_or_refused_as_upstream_does() -> Result<()> {
    let cases: Vec<Value> = serde_json::from_str(include_str!("../fixtures/signal.json"))?;
    let proc = Proc::new()?;
    let fails = Arc::new(Mutex::new(false));
    let (signal_process, sent) = recorder(Arc::clone(&fails));
    let server = Server::new(Machine {
        proc: Procfs::new(proc.path()),
        server_pid: SERVER,
        linux: true,
        signal_process,
        ..Machine::current()
    })?;
    let mut messages = Vec::new();
    for case in cases {
        match case["readable"].as_bool().context("no readable")? {
            true => proc.boot()?,
            false => std::fs::remove_file(proc.path().join("stat"))?,
        }
        *fails.lock().unwrap_or_else(PoisonError::into_inner) = case["kill"] == "fails";
        let input = case["input"].clone();
        let answer = server.call("server.signalProcess", input).await?;
        assert_eq!(answer, case["answer"], "{}", case["input"]);
        let asked = asked(&sent);
        assert_eq!(json!(asked), case["asked"], "{}", case["input"]);
        messages.push(answer["message"]["value"].clone());
    }
    // Each way of refusing was among them.
    for part in [
        "server process",
        "Could not refresh",
        "no longer matches",
        "Failed to",
    ] {
        let found = messages
            .iter()
            .any(|message| message.as_str().is_some_and(|text| text.contains(part)));
        assert!(found, "{part}");
    }
    Ok(())
}

#[tokio::test]
async fn a_process_outside_the_server_is_refused_with_its_own_identity() -> Result<()> {
    let proc = Proc::new()?;
    let (signal_process, sent) = recorder(Arc::new(Mutex::new(false)));
    let server = Server::new(Machine {
        proc: Procfs::new(proc.path()),
        server_pid: SERVER,
        linux: true,
        signal_process,
        ..Machine::current()
    })?;
    // The stranger's pid and start time are both right; it is not below the
    // server. Nor are the process above the server and the system's first one.
    for pid in [7, 1] {
        let input = json!({"pid": pid, "startTimeMs": 1_767_322_810_000_u64, "signal": "SIGKILL"});
        let answer = server.call("server.signalProcess", input).await?;
        assert_eq!(answer["signaled"], false);
        assert_eq!(
            answer["message"]["value"],
            format!("Process {pid} no longer matches the selected process identity.")
        );
    }
    assert_eq!(asked(&sent), []);
    let input = json!({"pid": CHILD, "startTimeMs": 1_767_322_810_000_u64, "signal": "SIGKILL"});
    let answer = server.call("server.signalProcess", input).await?;
    assert_eq!(answer["signaled"], true);
    assert_eq!(asked(&sent), [(CHILD, "SIGKILL")]);
    Ok(())
}

/// A real child, signaled by the real `kill`.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_child_of_the_server_is_ended() -> Result<()> {
    use std::os::unix::process::ExitStatusExt as _;

    // However the tests were started, the child takes an interrupt.
    let mut child = std::process::Command::new("env")
        .args(["--default-signal=INT", "sleep", "30"])
        .spawn()?;
    let pid = child.id();
    let comm = format!("/proc/{pid}/comm");
    while std::fs::read_to_string(&comm)?.trim() != "sleep" {
        std::thread::yield_now();
    }
    let server = Server::new(Machine::current())?;
    let mut stream = super::Subscription::new(&server, "subscribeResourceTelemetry", json!({}));
    stream.next().await?;
    let snapshot = stream.next().await?;
    let listed = snapshot["processes"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|process| process["identity"]["pid"] == pid)
        .context("the child is not listed")?;
    let started = listed["identity"]["startTimeMs"].clone();
    let input = json!({"pid": pid, "startTimeMs": started, "signal": "SIGINT"});
    let answer = server.call("server.signalProcess", input).await;
    stream.end().await?;
    let answer = answer?;
    let signaled = answer["signaled"] == true;
    if !signaled {
        child.kill()?;
    }
    let status = child.wait()?;
    assert!(signaled, "{answer}");
    assert_eq!(status.signal(), Some(2));
    Ok(())
}
