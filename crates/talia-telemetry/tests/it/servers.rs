//! Local servers, with real processes of this machine as the listeners. Each is
//! a copy of this test binary, and only what the tests started is ever
//! signaled.

use std::io::{self, Read as _, Write as _};
use std::os::unix::process::ExitStatusExt as _;
use std::process::Stdio;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::{Context as _, Result};
use serde_json::{Value, json};
use talia_app::{ClientSession, RpcError, RpcRequest};
use talia_contracts::ThreadId;
use talia_kernel::RunningShell;
use talia_prims::ManualClock;
use talia_telemetry::{GroupSignal, Machine, Procfs, SignalGroup};
use tokio::io::{AsyncBufReadExt as _, BufReader};
use tokio::process::Command;
use tokio::task::JoinHandle;

use super::{Server, Subscription, recorded};

const LISTEN: &str = "TALIA_TELEMETRY_LISTEN";
const LIST: &str = "subscribeDiscoveredLocalServers";
/// A process id nothing has.
const NOBODY: u32 = u32::MAX - 1;
const TERM: i32 = 15;
const KILL: i32 = 9;

/// Not a test: the listener the others start. It goes with whoever started it.
#[test]
fn listen() {
    if std::env::var_os(LISTEN).is_none() {
        return;
    }
    std::thread::spawn(|| {
        let _ = io::stdin().read_to_end(&mut Vec::new());
        std::process::exit(0);
    });
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
    let port = listener.local_addr().expect("an address").port();
    println!("\nlistening on {port}");
    for mut stream in listener.incoming().flatten() {
        let _ = stream.read(&mut [0; 1024]);
        let page = "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n\
                    Content-Length: 0\r\nConnection: close\r\n\r\n";
        let _ = stream.write_all(page.as_bytes());
    }
}

struct Listener {
    pid: u32,
    port: u16,
    /// The signal that ended it.
    ended: JoinHandle<Option<i32>>,
}

/// Starts a listener as its own job, the way a tool shell starts one.
async fn listener(thread: Option<&str>, ignores_term: bool) -> Result<Listener> {
    command_listener(thread, ignores_term, None).await
}

/// A listener that is an agent's command, named as Codex names one.
async fn command_listener(
    thread: Option<&str>,
    ignores_term: bool,
    command_id: Option<&str>,
) -> Result<Listener> {
    let program = std::env::current_exe()?;
    let mut command = if ignores_term {
        let mut shell = Command::new("/bin/sh");
        shell.args(["-c", "trap '' TERM; exec \"$0\" \"$@\""]);
        shell.arg(program);
        shell
    } else {
        Command::new(program)
    };
    command
        .args(["servers::listen", "--exact", "--nocapture"])
        .env(LISTEN, "1")
        .env_remove("T3CODE_THREAD_ID")
        .env_remove("T3CODE_MCP_SERVER")
        .env_remove("CODEX_TOOL_CALL_ID")
        .envs(command_id.map(|id| ("CODEX_TOOL_CALL_ID", id)))
        .envs(thread.map(|thread| ("T3CODE_THREAD_ID", thread)))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .kill_on_drop(true);
    let mut child = command.spawn()?;
    let pid = child.id().context("no process id")?;
    let stdin = child.stdin.take();
    let mut lines = BufReader::new(child.stdout.take().context("no output")?).lines();
    let port = loop {
        let line = lines.next_line().await?.context("it said no port")?;
        if let Some(port) = line.strip_prefix("listening on ") {
            break port.parse()?;
        }
    };
    let ended = tokio::spawn(async move {
        let _open = (stdin, lines);
        child.wait().await.ok().and_then(|status| status.signal())
    });
    Ok(Listener { pid, port, ended })
}

fn machine(server_pid: u32, signal: SignalGroup) -> Machine {
    Machine {
        proc: Procfs::default(),
        server_pid,
        linux: true,
        listeners: true,
        signal_group: signal,
        ..Machine::current()
    }
}

fn real() -> SignalGroup {
    Machine::current().signal_group
}

type Asked = Arc<Mutex<Vec<(u32, GroupSignal)>>>;

/// Signals nothing, and answers each request with `error`.
fn deaf(error: Option<rustix::io::Errno>) -> (SignalGroup, Asked) {
    let asked = Asked::default();
    let log = Arc::clone(&asked);
    let signal: SignalGroup = Arc::new(move |group, signal| {
        let mut log = log.lock().unwrap_or_else(PoisonError::into_inner);
        log.push((group, signal));
        error.map_or(Ok(()), |error| Err(error.into()))
    });
    (signal, asked)
}

fn asked(log: &Asked) -> Vec<(u32, GroupSignal)> {
    log.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

/// The server listed on a port.
fn on(list: &Value, port: u16) -> Option<&Value> {
    let servers = list["servers"].as_array()?;
    servers.iter().find(|server| server["port"] == port)
}

fn refusal(reason: &str) -> RpcError {
    RpcError::Fail(json!({ "_tag": "PreviewStopLocalServerError", "reason": reason }))
}

async fn stop(server: &Server, pid: u32, port: u16) -> Result<Value, RpcError> {
    let input = json!({ "pid": pid, "port": port });
    server.call("preview.stopLocalServer", input).await
}

/// Moves the clock on by a poll of the stop each time the stop waits for one,
/// until it is done. `others` sleeps belong to somebody else.
async fn drive(
    clock: &ManualClock,
    others: usize,
    server: &Server,
    pid: u32,
    port: u16,
) -> (Result<Value, RpcError>, u32) {
    let request = RpcRequest::local(
        "preview.stopLocalServer",
        json!({ "pid": pid, "port": port }),
    );
    let rpc = server.app.rpc.clone();
    let stopping = tokio::spawn(async move { rpc.call(request).await });
    let mut polls = 0;
    while !stopping.is_finished() {
        if clock.sleepers() > others {
            clock.advance(Duration::from_millis(250)).await;
            polls += 1;
        } else {
            tokio::task::yield_now().await;
        }
    }
    let answer = stopping.await.unwrap_or(Err(RpcError::Interrupted));
    (answer, polls)
}

#[tokio::test]
async fn an_agents_server_is_listed_as_upstream_lists_it_and_stops() -> Result<()> {
    let server = Server::new(machine(NOBODY, real()))?;
    let dev = listener(Some("thread:oracle"), false).await?;
    let mut stream = Subscription::new(&server, LIST, json!({}));
    let first = stream.next().await?;
    let found = on(&first, dev.port).context("not listed")?;

    let recorded = recorded();
    let mut expected = recorded["listed"]["servers"][0].clone();
    expected["port"] = dev.port.into();
    expected["url"] = format!("http://localhost:{}", dev.port).into();
    expected["pid"] = dev.pid.into();
    expected["processName"] = found["processName"].clone();
    assert_eq!(found.to_string(), expected.to_string());
    let keys = |list: &Value| {
        let object = list.as_object();
        object.map(|object| object.keys().cloned().collect::<Vec<_>>())
    };
    assert_eq!(keys(&first), keys(&recorded["listed"]));
    assert_eq!(first["scannedAt"], "2026-01-02T03:04:05.000Z");

    let other = stop(&server, dev.pid, dev.port - 1).await;
    let upstream = &recorded["stop"]["otherPort"]["cause"][0]["error"];
    assert_eq!(other, Err(RpcError::Fail(upstream.clone())));

    let (stopped, _) = drive(&server.clock, 1, &server, dev.pid, dev.port).await;
    assert_eq!(stopped?, recorded["stop"]["stopped"]["value"]);
    assert_eq!(dev.ended.await?, Some(TERM));
    assert_eq!(recorded["stop"]["signal"], "SIGTERM");
    // The subscriber hears that it left without waiting for the next look.
    let mut last = stream.next().await?;
    while on(&last, dev.port).is_some() {
        last = stream.next().await?;
    }
    assert_eq!(
        stop(&server, dev.pid, dev.port).await,
        Err(refusal("not-found"))
    );
    stream.end().await
}

/// What keeps the session of the thread whose agent started the server.
#[tokio::test]
async fn only_the_threads_whose_agent_started_a_listener_have_a_server() -> Result<()> {
    let server = Server::new(machine(NOBODY, real()))?;
    let ids = |names: &[&str]| {
        let ids = names.iter().map(|&name| ThreadId::new(name));
        ids.collect::<Result<Vec<_>, _>>()
    };
    let mine = ids(&["thread:other", "thread:serving"])?;
    assert!(!server.agents.listening(&mine).await);
    let dev = listener(Some("thread:serving"), false).await?;
    assert!(server.agents.listening(&mine).await);
    assert!(!server.agents.listening(&ids(&["thread:other"])?).await);
    assert!(!server.agents.listening(&[]).await);
    // A terminal's server is not the agent's.
    *server
        .shells
        .0
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = vec![RunningShell {
        thread_id: ThreadId::new("thread:serving")?,
        terminal_id: "term-1".to_owned(),
        pid: dev.pid,
    }];
    assert!(!server.agents.listening(&mine).await);
    Ok(())
}

#[tokio::test]
async fn a_server_that_ignores_the_first_signal_is_killed_after_three_seconds() -> Result<()> {
    let server = Server::new(machine(NOBODY, real()))?;
    let dev = listener(Some("thread:a"), true).await?;
    let (stopped, polls) = drive(&server.clock, 0, &server, dev.pid, dev.port).await;
    assert_eq!(stopped?, Value::Null);
    assert_eq!(dev.ended.await?, Some(KILL));
    assert_eq!(polls, 12);
    Ok(())
}

#[tokio::test]
async fn only_a_thread_s_own_server_outside_this_server_s_group_is_signaled() -> Result<()> {
    let (signal, log) = deaf(None);
    // This process plays the server, so what it starts is its direct child:
    // an agent's CLI, or a terminal's shell.
    let server = Server::new(machine(std::process::id(), signal))?;
    let cli = listener(Some("thread:a"), false).await?;
    let shell = listener(None, false).await?;
    let not_found = Err(refusal("not-found"));
    // The agent CLI itself, somebody's process, and no process at all.
    assert_eq!(stop(&server, cli.pid, cli.port).await, not_found);
    assert_eq!(stop(&server, shell.pid, shell.port).await, not_found);
    assert_eq!(stop(&server, NOBODY, shell.port).await, not_found);

    server
        .shells
        .0
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(RunningShell {
            thread_id: ThreadId::new("thread:a")?,
            terminal_id: "term-1".to_owned(),
            pid: shell.pid,
        });
    let mut stream = Subscription::new(&server, LIST, json!({}));
    let list = stream.next().await?;
    let found = on(&list, shell.port).context("not listed")?;
    assert_eq!(
        found["terminal"],
        json!({ "threadId": "thread:a", "terminalId": "term-1" })
    );
    assert_eq!(found["agent"], Value::Null);
    let shared = stop(&server, shell.pid, shell.port).await;
    assert_eq!(shared, Err(refusal("shared-group")));
    assert_eq!(asked(&log), []);
    assert!(!cli.ended.is_finished() && !shell.ended.is_finished());
    stream.end().await
}

#[tokio::test]
async fn a_signal_that_fails_is_told_and_one_to_nobody_is_done() -> Result<()> {
    let dev = listener(Some("thread:a"), false).await?;
    let (signal, log) = deaf(Some(rustix::io::Errno::PERM));
    let server = Server::new(machine(NOBODY, signal))?;
    let failed = stop(&server, dev.pid, dev.port).await;
    assert_eq!(failed, Err(refusal("signal-failed")));
    assert_eq!(asked(&log), [(dev.pid, GroupSignal::Terminate)]);

    let (signal, log) = deaf(Some(rustix::io::Errno::SRCH));
    let server = Server::new(machine(NOBODY, signal))?;
    assert_eq!(stop(&server, dev.pid, dev.port).await, Ok(Value::Null));
    assert_eq!(asked(&log), [(dev.pid, GroupSignal::Terminate)]);
    assert!(!dev.ended.is_finished());
    Ok(())
}

#[tokio::test]
async fn an_agent_is_told_which_of_its_commands_a_person_stops() -> Result<()> {
    let server = Server::new(machine(NOBODY, real()))?;
    let dev = command_listener(Some("thread:a"), false, Some("call-1")).await?;
    let plain = listener(Some("thread:a"), false).await?;
    let (stopped, _) = drive(&server.clock, 0, &server, dev.pid, dev.port).await;
    stopped?;
    assert_eq!(server.told.take(), ["stopping call-1"]);
    let (stopped, _) = drive(&server.clock, 0, &server, plain.pid, plain.port).await;
    stopped?;
    assert!(server.told.take().is_empty());

    // The signal that never arrives takes it back, whether it failed or the
    // command had ended by itself.
    for error in [rustix::io::Errno::PERM, rustix::io::Errno::SRCH] {
        let (deaf, _) = deaf(Some(error));
        let server = Server::new(machine(NOBODY, deaf))?;
        let dev = command_listener(Some("thread:a"), false, Some("call-2")).await?;
        let _ = stop(&server, dev.pid, dev.port).await;
        assert_eq!(server.told.take(), ["stopping call-2", "abandoned call-2"]);
    }
    Ok(())
}

/// `removeRpcClient`: presence ends with the socket, not with the report's time.
#[tokio::test]
async fn a_client_whose_socket_closed_looks_at_nothing() -> Result<()> {
    let server = Server::new(machine(NOBODY, real()))?;
    let mut stream = Subscription::new(&server, LIST, json!({}));
    stream.next().await?;
    server.look().await?;
    let session = ClientSession {
        session_id: "session".to_owned(),
        client_id: "socket".to_owned(),
        ..ClientSession::default()
    };
    for closed in &server.app.socket_closed {
        closed(&session);
    }
    let _dev = listener(Some("thread:a"), false).await?;
    while server.clock.sleepers() == 0 {
        tokio::task::yield_now().await;
    }
    server.clock.advance(Duration::from_secs(3)).await;
    // Had it looked, it would still be reading rather than asleep again.
    assert_eq!(server.clock.sleepers(), 1);
    assert!(stream.items.try_recv().is_err());
    stream.end().await
}

#[tokio::test]
async fn new_servers_are_looked_for_only_while_somebody_looks() -> Result<()> {
    let server = Server::new(machine(NOBODY, real()))?;
    let mut stream = Subscription::new(&server, LIST, json!({}));
    stream.next().await?;
    let dev = listener(Some("thread:a"), false).await?;
    while server.clock.sleepers() == 0 {
        tokio::task::yield_now().await;
    }
    server.clock.advance(Duration::from_secs(3)).await;
    // Had it looked, it would still be reading rather than asleep again.
    assert_eq!(server.clock.sleepers(), 1);
    assert!(stream.items.try_recv().is_err());

    server.look().await?;
    server.clock.advance(Duration::from_secs(3)).await;
    let mut list = stream.next().await?;
    while on(&list, dev.port).is_none() {
        server.clock.advance(Duration::from_secs(3)).await;
        list = stream.next().await?;
    }
    stream.end().await
}

#[tokio::test]
async fn a_configured_address_that_serves_a_page_is_listed_as_given() -> Result<()> {
    let server = Server::new(machine(NOBODY, real()))?;
    let dev = listener(None, false).await?;
    let url = format!("http://127.0.0.1:{}/app", dev.port);
    let mut stream = Subscription::new(&server, LIST, json!({ "configuredUrls": [url] }));
    let list = stream.next().await?;
    let found = on(&list, dev.port).context("not listed")?;
    assert_eq!(found["url"], url);
    assert_eq!(found["pid"], dev.pid);
    stream.end().await
}
