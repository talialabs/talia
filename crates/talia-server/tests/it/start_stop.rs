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
    request["tag"] = json!("server.reclaimDatabaseSpace");
    let defect = "server.reclaimDatabaseSpace is not available on this server yet";
    answer["exit"]["cause"][0]["defect"] = json!(defect);
    client.send(&request).await;
    assert_eq!(client.receive().await, Ok(answer));

    // A stream nobody has built says nothing, until the client ends it. The
    // ping shows that nothing came before.
    let mut request = step(3).0;
    request["tag"] = json!("subscribeResourceTelemetry");
    client.send(&request).await;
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
            "missing  server.reclaimDatabaseSpace (the call fails)",
            "missing  subscribeResourceTelemetry (the stream stays silent)",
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
