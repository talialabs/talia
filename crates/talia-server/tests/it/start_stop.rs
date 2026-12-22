//! How the server starts, answers and stops, against what upstream's did
//! (`tests/upstream/record.sh`).

use rustix::process::Signal;
use serde_json::{Value, json};

use crate::client::Client;
use crate::server::{Home, PATIENCE, Server, command, mode};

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
    let (misfit, mut answer) = step(2);
    client.send(&misfit).await;
    assert_eq!(client.receive().await, Ok(answer.clone()));

    // A one-shot method nobody has built ends as a defect too.
    let mut request = misfit;
    request["tag"] = json!("device.easAccount");
    let defect = "device.easAccount is not available on this server yet";
    answer["exit"]["cause"][0]["defect"] = json!(defect);
    client.send(&request).await;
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
        [
            "refused  orchestration.getThreadTitles: Missing key",
            "missing  device.easAccount (the call fails)",
        ]
    );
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
        assert!(home.base_dir().join(name).is_dir(), "no {name}");
    }
    let runtime = state.join("server-runtime.json");
    assert_eq!(mode(&runtime), recorded["runtimeState"]["mode"]);
    let written = std::fs::read_to_string(&runtime).unwrap();
    let written = talia_json::parse(&written).unwrap();
    assert_eq!(written["origin"], json!(server.origin));
    let keys: Vec<&str> = written
        .as_object()
        .unwrap()
        .keys()
        .map(|key| &**key)
        .collect();
    // `host` is written only when it was given. talia has no version of
    // upstream's to name and no managed policy.
    let upstream_keys: Vec<&str> = texts(&recorded["runtimeState"]["keys"])
        .into_iter()
        .filter(|key| !["host", "serverVersion", "managedPolicy"].contains(key))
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

    let mut again = Server::start(&home).await;
    again.signal(Signal::INT);
    let exit = again.exit_code().await;
    assert_eq!(json!(exit), recorded["again"]["exit"]["code"]);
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
