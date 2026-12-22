//! The first prompt of a process of `agy`: it waits for the MCP servers of the
//! profile, and a message behind it waits until `agy` works on it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use talia_acp::testing::{Agent, Session, settle, soon};
use talia_prims::SeededRandom;
use talia_provider::{SteerTurn, TerminalStatus};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::mpsc;

use crate::session::{flavor, turn};
use crate::steer::{input, release, steering};

const SEED: u32 = 7;

/// The language server of the process: says of `slow` that it is pending until
/// `ready`, and tells of each look.
async fn language_server(ready: Arc<AtomicBool>) -> (u16, mpsc::UnboundedReceiver<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (looked, looks) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut asked = Vec::new();
            let mut part = [0; 1024];
            while !asked.ends_with(b"\r\n\r\n{}") {
                match stream.read(&mut part).await {
                    Ok(0) | Err(_) => break,
                    Ok(read) => asked.extend_from_slice(&part[..read]),
                }
            }
            let asked = String::from_utf8_lossy(&asked);
            assert!(asked.contains("LanguageServerService/GetMcpServerStates"));
            let status = match ready.load(Ordering::SeqCst) {
                true => "MCP_SERVER_STATUS_READY",
                false => "MCP_SERVER_STATUS_PENDING",
            };
            let body = json!({"states": [{"spec": {"serverName": "slow"}, "status": status}]});
            let body = body.to_string();
            let answer = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(answer.as_bytes()).await;
            // The look is over once the other side has read it and let go.
            while matches!(stream.read(&mut part).await, Ok(read) if read > 0) {}
            let _ = looked.send(());
        }
    });
    (port, looks)
}

/// A turn of an `agy` whose profile has a server that is not ready.
struct Starting {
    _folder: tempfile::TempDir,
    agent: Agent,
    session: Session,
    ready: Arc<AtomicBool>,
    looks: mpsc::UnboundedReceiver<()>,
}

async fn starting() -> Starting {
    let folder = tempfile::tempdir().unwrap();
    let ready = Arc::new(AtomicBool::new(false));
    let (port, looks) = language_server(Arc::clone(&ready)).await;
    let mut flavor = flavor(folder.path());
    flavor.random = Arc::new(SeededRandom::from_number(SEED));
    let profile = flavor.instance.profile.clone();
    let log = talia_prims::uuid::v4(&SeededRandom::from_number(SEED));
    let logs = profile.join("antigravity-acp/log");
    std::fs::create_dir_all(&logs).unwrap();
    std::fs::create_dir_all(profile.join("config")).unwrap();
    std::fs::write(
        profile.join("config/mcp_config.json"),
        r#"{"mcpServers": {"slow": {"command": "x"}}}"#,
    )
    .unwrap();
    std::fs::write(
        logs.join(format!("acp-server-t3-{log}.log")),
        format!(
            "I1222 10:00:00.000000  7 server.go:12] Language server listening on random port at {port} for HTTP\n"
        ),
    )
    .unwrap();
    let agent = Agent::new(steering());
    let session = Session::open(&agent, flavor, input("full-access"))
        .await
        .unwrap();
    let mut starting = Starting {
        _folder: folder,
        agent,
        session,
        ready,
        looks,
    };
    let first = turn(&mut starting.session, "A", "antigravity-default");
    starting.session.turn = None;
    soon("the turn", starting.session.runtime.start_turn(first))
        .await
        .unwrap();
    starting.looked().await;
    starting
}

impl Starting {
    async fn looked(&mut self) {
        soon("a look at the servers", self.looks.recv()).await;
    }

    async fn pass(&mut self, millis: u64) {
        settle().await;
        self.session
            .clock
            .advance(Duration::from_millis(millis))
            .await;
    }

    async fn steer(&mut self, text: &str) {
        let events = self.session.rest().await;
        let turn = events
            .iter()
            .find_map(|event| match event {
                talia_provider::AdapterEvent::TurnUpdated { turn, .. } => Some(turn.id.clone()),
                _ => None,
            })
            .expect("the turn has begun");
        let like = self.session.next_turn(text);
        let steer = SteerTurn {
            thread_id: like.thread_id,
            run_id: like.run_id,
            provider_thread: self.session.thread.clone(),
            provider_turn_id: turn.clone(),
            message: self.session.message(text, "steer-1"),
            model_selection: None,
            app_context: Vec::new(),
            requeued_if_unread: false,
        };
        self.session.turn = Some(turn);
        soon("the steer", self.session.runtime.steer_turn(steer))
            .await
            .unwrap();
        settle().await;
    }

    fn prompts(&self) -> usize {
        self.agent.count("session/prompt")
    }
}

fn words(prompt: &Value) -> String {
    prompt["prompt"].to_string()
}

#[tokio::test]
async fn the_first_prompt_waits_for_the_servers_and_a_message_for_the_first() {
    let mut starting = starting().await;
    starting.steer("B").await;
    assert_eq!(starting.prompts(), 0, "with the server pending");
    starting.ready.store(true, Ordering::SeqCst);
    starting.pass(25).await;
    starting.looked().await;
    let first = starting.agent.heard("session/prompt").await;
    assert!(words(first.params()).contains('A'));
    settle().await;
    assert_eq!(starting.prompts(), 1, "agy has not begun on the first");
    let thought = json!({"sessionUpdate": "agent_thought_chunk",
        "content": {"type": "text", "text": "Hm."}});
    starting.agent.update(0, "native-1", thought);
    let second = starting.agent.heard("session/prompt").await;
    assert!(words(second.params()).contains('B'));
}

#[tokio::test]
async fn a_server_that_never_gets_ready_holds_the_prompt_for_ten_seconds() {
    let mut starting = starting().await;
    for _ in 0..3 {
        starting.pass(250).await;
        starting.looked().await;
    }
    assert_eq!(starting.prompts(), 0);
    starting.pass(10_000).await;
    starting.agent.heard("session/prompt").await;
}

#[tokio::test]
async fn a_stop_while_the_servers_start_sends_neither_message() {
    let mut starting = starting().await;
    starting.steer("B").await;
    let stop = starting.session.stop();
    soon("the Stop", stop).await.unwrap().unwrap();
    let status = starting.session.terminal().await;
    assert!(
        matches!(status, TerminalStatus::Interrupted { .. }),
        "{status:?}"
    );
    settle().await;
    assert_eq!(starting.prompts(), 0);
}

#[tokio::test]
async fn an_agy_that_serves_only_other_editors_is_refused() {
    let folder = tempfile::tempdir().unwrap();
    let agent = Agent::new(release("1.5.0"));
    let opened = Session::open(&agent, flavor(folder.path()), input("full-access")).await;
    let refused = format!("{:?}", opened.err().expect("refused"));
    let said = "Antigravity 1.5.0 only serves allowlisted editors, not T3 Code. Update the Antigravity executable at ";
    assert!(refused.contains(said), "{refused}");
    assert_eq!(agent.count("authenticate"), 0);
    assert_eq!(agent.count("session/new"), 0);
}
