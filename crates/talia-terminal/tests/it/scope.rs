//! Terminals in scopes of their own, and without. The systemd is two scripts.

use std::sync::Arc;

use talia_agent_scope::scripted::{Scripted, Unit};
use talia_agent_scope::{AgentScopes, names};
use talia_prims::{SystemClock, SystemRandom, Uuids};
use talia_terminal::{AttachRequest, CloseRequest};

use crate::support::{Follow, Server, alive, config, gone, kill, terminals};

fn scopes(systemd: &Scripted) -> AgentScopes {
    let clock = Arc::new(SystemClock::new());
    let uuids = Arc::new(Uuids::new(Arc::new(SystemRandom), clock.clone()));
    let host = systemd.host(clock, uuids);
    AgentScopes::on(move || host.clone())
}

/// Terminals that find the scripts and nothing else on `PATH`.
fn server(home: tempfile::TempDir, systemd: &Scripted, scopes: &AgentScopes) -> Server {
    let mut config = config(home.path());
    config.base_env.extend(systemd.env());
    config.scopes = scopes.clone();
    Server {
        terminals: terminals(config),
        home,
    }
}

/// A terminal with a script in it: its process id and what it prints.
async fn open(server: &Server, thread: &str, script: &str) -> anyhow::Result<(i32, Follow)> {
    let request = server.open_script(thread, script)?;
    let opened = serde_json::to_value(server.terminals.open(request).await?)?;
    let attach = AttachRequest {
        thread_id: thread.into(),
        terminal_id: "term-1".into(),
        ..AttachRequest::default()
    };
    let follow = Follow::new(server.terminals.attach(attach, "v1").await?);
    let pid = opened["pid"].as_i64().unwrap_or_default();
    Ok((i32::try_from(pid)?, follow))
}

async fn close(server: &Server, thread: &str) -> anyhow::Result<()> {
    let close = CloseRequest {
        thread_id: thread.into(),
        ..CloseRequest::default()
    };
    Ok(server.terminals.close(close).await?)
}

/// The scopes that terminals were started in.
fn units(systemd: &Scripted) -> anyhow::Result<Vec<String>> {
    let calls = systemd.calls()?;
    let words = calls.iter().flatten();
    let units = words.filter_map(|word| word.strip_prefix("--unit="));
    let units = units.filter(|unit| unit.starts_with("talia-terminal-"));
    Ok(units.map(str::to_owned).collect())
}

/// What systemd was asked to end.
fn ends(systemd: &Scripted) -> anyhow::Result<Vec<Vec<String>>> {
    let mut calls = systemd.calls()?;
    calls.retain(|call| ["stop", "kill", "reset-failed"].contains(&&*call[2]));
    Ok(calls)
}

fn command_line(pid: i32) -> anyhow::Result<Vec<String>> {
    let line = std::fs::read_to_string(format!("/proc/{pid}/cmdline"))?;
    let words = line.trim_end_matches('\0').split('\0');
    Ok(words.map(str::to_owned).collect())
}

fn oom_score(process: impl std::fmt::Display) -> anyhow::Result<String> {
    Ok(std::fs::read_to_string(format!(
        "/proc/{process}/oom_score_adj"
    ))?)
}

#[tokio::test]
async fn a_shell_runs_in_a_scope_that_nobody_stops() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let systemd = Scripted::new(home.path())?;
    let scopes = scopes(&systemd);
    let server = server(home, &systemd, &scopes);
    let script = "echo pid=$$ switch=${TALIA_AGENT_SCOPES-none}; read x; echo got-$x; read x";
    let (pid, mut follow) = open(&server, "t1", script).await?;
    // The shell took the place of what started it, and has the terminal.
    follow.expect(&format!("pid={pid} switch=none")).await?;
    server.type_line("t1", "typed\n").await?;
    follow.expect("got-typed").await?;

    let calls = systemd.calls()?;
    let is_terminal = |word: &String| word.starts_with("--unit=talia-terminal-");
    let started = calls.iter().find(|call| call.iter().any(is_terminal));
    let started = started.ok_or_else(|| anyhow::anyhow!("no scope: {calls:?}"))?;
    // Of all servers, so that a restart leaves it alone.
    let slice = format!("--slice={}", names::AGENTS_SLICE);
    assert!(started.contains(&slice), "{started:?}");
    close(&server, "t1").await?;
    server.terminals.shutdown().await;
    gone(&[pid])?;
    scopes.close().await;
    assert_eq!(ends(&systemd)?, Vec::<Vec<String>>::new());
    Ok(())
}

/// Turned off, the shell is started itself, with what it always gets, and the
/// systemd that is on `PATH` is not asked for anything.
#[tokio::test]
async fn turned_off_a_shell_starts_as_it_always_did() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let systemd = Scripted::new(home.path())?;
    let server = server(home, &systemd, &AgentScopes::default());
    let script = "echo parent=$PPID runtime=$XDG_RUNTIME_DIR; read x; exit 7";
    let (pid, mut follow) = open(&server, "t1", script).await?;
    let own = std::process::id();
    let said = format!("parent={own} runtime=/run/user/1");
    follow.expect(&said).await?;
    let script = server.home.path().join("t1.sh").display().to_string();
    assert_eq!(command_line(pid)?, ["/bin/sh", &script]);
    // Of an agent it would be raised.
    assert_eq!(oom_score(pid)?, oom_score("self")?);
    server.type_line("t1", "end\n").await?;
    let exited = follow.until(|event| event["type"] == "exited").await?;
    assert_eq!(exited["exitCode"], 7);
    server.terminals.shutdown().await;
    assert_eq!(systemd.calls()?, Vec::<Vec<String>>::new());
    Ok(())
}

/// Each has a scope of its own. One that ends, or is closed, takes along what
/// it takes along without scopes: not what was told to stay, not another
/// terminal, and not the server.
#[tokio::test]
async fn a_terminal_that_ends_takes_nobody_with_it() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let systemd = Scripted::new(home.path())?;
    let scopes = scopes(&systemd);
    let server = server(home, &systemd, &scopes);
    let goes_on = "echo ready; read x; echo got-$x; read x";
    let (other, mut follow_other) = open(&server, "other", goes_on).await?;
    let (_, mut ends_itself) = open(&server, "ends", "echo bye; exit 3").await?;
    // It can have ended before it is followed: then the snapshot says so.
    let exited = ends_itself
        .until(|event| event["type"] == "exited" || event["snapshot"]["status"] == "exited")
        .await?;
    let code = exited.get("snapshot").unwrap_or(&exited);
    assert_eq!(code["exitCode"], 3);

    // As `nohup` starts it, and as a person does who thinks of nothing.
    let script = "/bin/sleep 300 & taken=$!; trap '' HUP; /bin/sleep 300 & \
        echo \"$taken $!\" >started; trap - HUP; echo ready; read x";
    let (shell, mut follow) = open(&server, "closed", script).await?;
    follow.expect("ready").await?;
    let started = std::fs::read_to_string(server.home.path().join("started"))?;
    let started: Vec<i32> = started
        .split_whitespace()
        .map(str::parse)
        .collect::<Result<_, _>>()?;
    let [taken, kept] = started[..] else {
        anyhow::bail!("{started:?}")
    };
    assert!(alive(taken) && alive(kept));
    close(&server, "closed").await?;
    let ended = gone(&[shell, taken]);
    let stays = alive(kept);

    server.type_line("other", "typed\n").await?;
    let answered = follow_other.expect("got-typed").await;
    server.terminals.shutdown().await;
    let stays = stays && alive(kept);
    kill(kept);
    ended?;
    answered?;
    assert!(stays);
    gone(&[other, kept])?;
    scopes.close().await;

    let units = units(&systemd)?;
    let different: std::collections::BTreeSet<_> = units.iter().collect();
    assert_eq!((units.len(), different.len()), (3, 3), "{units:?}");
    assert_eq!(ends(&systemd)?, Vec::<Vec<String>>::new());
    Ok(())
}

/// The next server on the same folder stops the agents of the one before it,
/// and leaves its terminals alone.
#[tokio::test]
async fn the_next_server_leaves_terminals_alone() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let systemd = Scripted::new(home.path())?;
    let before = scopes(&systemd);
    let server = server(home, &systemd, &before);
    let (pid, mut follow) = open(&server, "t1", "echo ready; read x").await?;
    follow.expect("ready").await?;
    let units = units(&systemd)?;
    let agents = names::owned_slice(&systemd.state_dir().display().to_string());
    let running = Unit {
        populated: Some(1),
        ..Unit::default()
    };
    for unit in [&units[0], &agents, names::AGENTS_SLICE] {
        systemd.unit(unit, &running)?;
    }

    let next = scopes(&systemd);
    next.start().await;
    let stop = ["systemctl", "--user", "stop", &agents].map(str::to_owned);
    assert_eq!(ends(&systemd)?, [stop]);
    assert!(alive(pid));
    server.terminals.shutdown().await;
    gone(&[pid])
}
