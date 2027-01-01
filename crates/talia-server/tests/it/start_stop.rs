//! How the server starts, answers and stops, against what upstream's did
//! (`tests/upstream/record.sh`).

use rustix::process::Signal;
use serde_json::{Value, json};
use talia_store::rusqlite::Connection;
use talia_store::{OwnerLock, StateDir};

use crate::client::Client;
use crate::server::{Home, Log, PATIENCE, Server, command, mode};

fn upstream() -> Value {
    talia_json::parse(include_str!("../upstream/expected.json")).expect("the recording is JSON")
}

fn texts(value: &Value) -> Vec<&str> {
    let list = value.as_array().into_iter().flatten();
    list.filter_map(Value::as_str).collect()
}

#[tokio::test]
async fn answers_as_upstream_does() {
    let home = Home::new();
    let server = Server::start(&home).await;
    let mut client = Client::connect(&server).await;
    let recorded = upstream();
    let step = |at: usize| {
        let step = &recorded["conversation"][at];
        (step["send"].clone(), step["receive"][0].clone())
    };

    let (ping, pong) = step(0);
    client.send(&ping).await;
    assert_eq!(client.receive().await, Ok(pong));

    let (unknown, answer) = step(1);
    client.send(&unknown).await;
    assert_eq!(client.receive().await, Ok(answer));

    // A payload that does not fit, in upstream's words.
    let (misfit, answer) = step(2);
    client.send(&misfit).await;
    assert_eq!(client.receive().await, Ok(answer));

    // A stream stays open until the client ends it. No stream is unbuilt any
    // more, so this one says its first word before the ping is answered.
    let mut request = step(3).0;
    request["tag"] = json!("subscribeHtmlPreviewTheme");
    request["payload"]["theme"] = json!({"appearance": "dark", "colors": {}});
    client.send(&request).await;
    let said = client.receive().await.expect("the stream speaks");
    assert_eq!(said["values"], json!([true]));
    client.send(&ping).await;
    assert_eq!(client.receive().await, Ok(step(0).1));
    let (interrupt, mut answer) = step(4);
    answer["exit"]["cause"][0]["fiberId"] = json!(0);
    client.send(&interrupt).await;
    assert_eq!(client.receive().await, Ok(answer));

    let problems = server.log.method_problems();
    assert_eq!(
        problems,
        ["refused  orchestration.getThreadTitles: Missing key"]
    );
    server.stop().await;
}

/// A version that brings an index answers first and makes it afterwards: on a
/// large history that takes long.
#[tokio::test]
async fn an_index_that_the_database_lacks_is_made_once_it_answers() {
    let home = Home::new();
    Server::start(&home).await.stop().await;
    let database = home.state_dir().join("statev2.sqlite");
    let conn = Connection::open(&database).unwrap();
    conn.execute_batch("DROP INDEX orchestration_v2_projection_messages_resuming_idx")
        .unwrap();
    drop(conn);

    let mut server = Server::start(&home).await;
    let made = server
        .log
        .wait(|line| line.contains("made an index").then_some(()));
    let made = tokio::time::timeout(PATIENCE, made).await;
    assert_eq!(made, Ok(Some(())), "{}", server.log.text());
    server.stop().await;
}

#[tokio::test]
async fn the_folder_belongs_to_one_server_and_survives_it() {
    let home = Home::new();
    let recorded = upstream();
    let mut server = Server::start(&home).await;

    let state = home.state_dir();
    assert_eq!(mode(&state), recorded["stateMode"]);
    let folders = texts(&recorded["folders"]);
    for name in [
        "caches",
        "worktrees",
        "userdata/attachments",
        "userdata/logs/provider",
        "userdata/logs/terminals",
        "userdata/server-owner-machines",
    ] {
        assert!(folders.contains(&name), "upstream has no {name}");
        // The machines that own a home are named on Linux only, as upstream has it.
        if cfg!(target_os = "linux") || name != "userdata/server-owner-machines" {
            assert!(home.base_dir().join(name).is_dir(), "no {name}");
        }
    }
    let runtime = state.join("server-runtime.json");
    assert_eq!(mode(&runtime), recorded["runtimeState"]["mode"]);
    let written = std::fs::read_to_string(&runtime).unwrap();
    let written = talia_json::parse(&written).unwrap();
    assert_eq!(written["origin"], json!(server.origin));
    // `testSession` is talia's own, and this server has one.
    assert_eq!(written["testSession"], json!(true));
    let keys: Vec<&str> = written
        .as_object()
        .unwrap()
        .keys()
        .map(|key| &**key)
        .filter(|key| *key != "testSession")
        .collect();
    // `host` is written only when it was given. talia has no managed policy.
    let upstream_keys: Vec<&str> = texts(&recorded["runtimeState"]["keys"])
        .into_iter()
        .filter(|key| !["host", "managedPolicy"].contains(key))
        .collect();
    assert_eq!(keys, upstream_keys);

    let second = command(&home).output();
    let second = tokio::time::timeout(PATIENCE, second)
        .await
        .unwrap()
        .unwrap();
    let text = String::from_utf8_lossy(&second.stderr);
    assert_eq!(
        json!(second.status.code()),
        recorded["secondInstance"]["code"]
    );
    assert!(text.contains("already running"), "{text}");
    assert!(!text.contains("listening"), "{text}");

    // Its attempt changed nothing for the first.
    let mut client = Client::connect(&server).await;
    server.signal(Signal::TERM);
    let closed = client.receive().await.expect_err("the socket closes");
    let code = closed.map(|frame| u16::from(frame.code));
    assert_eq!(json!(code), recorded["stop"]["socket"]["code"]);
    let exit = server.exit_code().await;
    assert_eq!(json!(exit), recorded["stop"]["exit"]["code"]);
    assert_eq!(
        json!(!runtime.exists()),
        recorded["stop"]["runtimeStateRemoved"]
    );
    // talia's own, for `talia service update`: that one was ready.
    assert!(state.join("last-ready").is_file());

    let mut again = Server::start(&home).await;
    again.signal(Signal::INT);
    let exit = again.exit_code().await;
    assert_eq!(json!(exit), recorded["again"]["exit"]["code"]);
}

/// A server that stops takes its record away first and lets go of its data a moment later. Who
/// starts one in that moment, as "Retry now" does, gets one.
#[tokio::test]
async fn a_server_waits_for_the_data_of_the_one_that_ends() {
    let home = Home::new();
    let ending = OwnerLock::acquire(&StateDir::new(home.state_dir())).unwrap();
    let (mut next, mut log) = waiting(&home).await;
    drop(ending);
    let ready = log.wait(|line| line.contains("ready on ").then_some(()));
    let ready = tokio::time::timeout(PATIENCE, ready).await;
    assert_eq!(ready, Ok(Some(())), "{}", log.text());
    next.kill().await.unwrap();
}

/// It ends as one that was stopped, not as one that found the data taken, and has opened nothing.
#[tokio::test]
async fn a_server_that_waits_for_the_data_can_be_stopped() {
    let home = Home::new();
    let _ending = OwnerLock::acquire(&StateDir::new(home.state_dir())).unwrap();
    let (mut next, log) = waiting(&home).await;
    let pid = next.id().and_then(|pid| i32::try_from(pid).ok());
    let pid = pid.and_then(rustix::process::Pid::from_raw).unwrap();
    rustix::process::kill_process(pid, Signal::TERM).unwrap();
    let exit = tokio::time::timeout(PATIENCE, next.wait()).await.unwrap();
    assert_eq!(exit.unwrap().code(), Some(0), "{}", log.text());
    assert!(!log.text().contains("listening"), "{}", log.text());
}

/// A server whose data another one still holds, once it says that it waits for it.
async fn waiting(home: &Home) -> (tokio::process::Child, Log) {
    let mut next = command(home).spawn().expect("a server");
    let mut log = Log::follow(next.stderr.take().expect("its output"));
    let waits = log.wait(|line| {
        line.contains("waiting until the server before")
            .then_some(())
    });
    let waits = tokio::time::timeout(PATIENCE, waits).await;
    assert_eq!(waits, Ok(Some(())), "{}", log.text());
    (next, log)
}

/// T3 Code looks for the marker in `/proc/<pid>/environ`, where the environment
/// is that of the program's start.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn it_leaves_the_agent_whose_shell_started_it() {
    let home = Home::new();
    let environment = |server: &Server| {
        let read = std::fs::read(format!("/proc/{}/environ", server.pid())).unwrap();
        let text = String::from_utf8(read).unwrap();
        text.split_terminator('\0')
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };

    let mut marked = command(&home);
    marked
        .env("T3CODE_CLAUDE_CLI", "cli-test-id")
        .env("T3CODE_HOST", "0.0.0.0")
        .env("T3CODE_THREAD_ID", "thread:theirs")
        .env("CLAUDE_CODE_TASK_LIST_ID", "thread:theirs")
        .env("KEPT", "yes");
    let started = Server::spawn(marked).await;
    let left = environment(&started);
    let theirs = |set: &&String| set.starts_with("T3CODE_") || set.starts_with("CLAUDE_CODE_");
    assert_eq!(left.iter().find(theirs), None);
    assert!(left.contains(&"KEPT=yes".to_owned()));
    let arguments = std::fs::read(format!("/proc/{}/cmdline", started.pid())).unwrap();
    assert!(String::from_utf8_lossy(&arguments).contains("\0serve\0--port=0\0"));
    assert!(
        started.origin.starts_with("http://127.0.0.1:"),
        "{}",
        started.origin
    );
    let text = started.log.text();
    let told = text
        .lines()
        .filter(|line| line.contains("started again without"));
    assert_eq!(told.count(), 1, "{text}");
    assert!(text.contains("T3CODE_HOST"), "{text}");
    assert!(
        !text.contains("cli-test-id") && !text.contains("thread:theirs"),
        "{text}"
    );
    started.stop().await;

    // Without the marker they are the user's own.
    let mut chosen = command(&home);
    chosen.env("T3CODE_LOG_LEVEL", "info");
    let started = Server::spawn(chosen).await;
    assert!(environment(&started).contains(&"T3CODE_LOG_LEVEL=info".to_owned()));
    assert!(!started.log.text().contains("started again"));
    started.stop().await;
}

#[tokio::test]
async fn a_socket_needs_a_session() {
    let home = Home::new();
    let server = Server::start(&home).await;
    let url = server.origin.replacen("http", "ws", 1) + "/ws?orchestrationProtocol=2";
    let error = tokio_tungstenite::connect_async(url).await.unwrap_err();
    let tokio_tungstenite::tungstenite::Error::Http(response) = error else {
        panic!("{error}");
    };
    assert_eq!(response.status().as_u16(), 401);
    server.stop().await;
}

/// One thread that was at work and has a record that nobody can read.
#[tokio::test]
async fn it_starts_with_a_thread_that_cannot_be_read() {
    let home = Home::new();
    Server::start(&home).await.stop().await;
    let database = home.state_dir().join("statev2.sqlite");
    let conn = talia_store::rusqlite::Connection::open(database).unwrap();
    conn.execute_batch(
        "INSERT INTO orchestration_v2_projection_threads (thread_id, project_id, title,
           payload_json, default_provider, runtime_mode, interaction_mode, created_at, updated_at)
         VALUES ('t', 'p', 't', '{}', '', '', '', '', '');
         INSERT INTO orchestration_v2_projection_runs (run_id, thread_id, ordinal, provider, status,
           requested_at, payload_json) VALUES ('r', 't', 1, 'codex', 'running', '', '{}');",
    )
    .unwrap();
    drop(conn);
    let server = Server::start(&home).await;
    assert!(server.log.text().contains("was left as it is"));
    server.stop().await;
}
