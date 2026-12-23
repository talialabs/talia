//! An agent of version 2 that says itself how its work goes: a turn ends when
//! it is idle, and it may start work of its own.

use serde_json::{Value, json};
use talia_acp::testing::{Agent, Heard, Plain, Reply, Session, open_input, settle, usual};
use talia_provider::{AdapterEvent, TerminalStatus};

fn second_version() -> Agent {
    let script = usual();
    Agent::new(move |method, params| match method {
        "initialize" => Reply::Result(json!({
            "protocolVersion": 2,
            "info": {"name": "v2", "version": "1"},
            "capabilities": {"session": {}},
        })),
        "session/new" => Reply::Result(json!({"sessionId": "native-1"})),
        _ => script(method, params),
    })
}

fn said(agent: &Agent, update: Value) {
    agent.update(0, "native-1", update);
}

fn text(agent: &Agent, text: &str) {
    let content = json!({"type": "text", "text": text});
    said(
        agent,
        json!({"sessionUpdate": "agent_message_chunk", "messageId": "m", "content": content}),
    );
}

fn state(agent: &Agent, state: &str) {
    said(
        agent,
        json!({"sessionUpdate": "state_update", "state": state}),
    );
}

fn idle(agent: &Agent) {
    said(
        agent,
        json!({"sessionUpdate": "state_update", "state": "idle", "stopReason": "end_turn"}),
    );
}

/// The agent takes the prompt in, as version 2 has it do.
fn accept(agent: &Agent, prompt: &Heard) {
    let message = json!({"sessionUpdate": "user_message_chunk", "messageId": "u",
        "content": {"type": "text", "text": "go"}});
    said(agent, message);
    agent.reply(prompt, json!({}));
}

async fn open(agent: &Agent) -> (Session, Heard) {
    let flavor = Plain {
        follows_work_state: true,
        ..Plain::default()
    };
    let mut session = Session::open(agent, flavor, open_input("full-access", None))
        .await
        .unwrap();
    let turn = session.next_turn("go");
    let prompt = session.start(turn).await;
    (session, prompt)
}

fn over(event: &AdapterEvent) -> bool {
    matches!(event, AdapterEvent::TurnTerminal { .. })
}

fn items(events: &[AdapterEvent]) -> Vec<Value> {
    let mut items: Vec<Value> = Vec::new();
    for event in events {
        let AdapterEvent::TurnItemUpdated { item, .. } = event else {
            continue;
        };
        let item = serde_json::to_value(item).unwrap();
        match items.iter_mut().find(|known| known["id"] == item["id"]) {
            Some(known) => *known = item,
            None => items.push(item),
        }
    }
    items
}

fn texts(events: &[AdapterEvent]) -> Vec<String> {
    let items = items(events);
    let replies = items.iter().filter(|it| it["type"] == "assistant_message");
    replies
        .filter_map(|it| it["text"].as_str().map(str::to_owned))
        .collect()
}

/// What the thread lists as running behind the turns, as it last said.
fn listed(events: &[AdapterEvent]) -> Option<Value> {
    let thread = |event: &AdapterEvent| match event {
        AdapterEvent::ThreadUpdated { thread, .. } => serde_json::to_value(thread).ok(),
        _ => None,
    };
    let thread = events.iter().rev().find_map(thread)?;
    Some(thread["pendingBackgroundTasks"].clone())
}

/// A session whose first turn is over.
async fn settled(agent: &Agent) -> Session {
    let (mut session, prompt) = open(agent).await;
    accept(agent, &prompt);
    idle(agent);
    assert!(matches!(
        session.terminal().await,
        TerminalStatus::Completed { .. }
    ));
    session
}

async fn take_up(session: &mut Session) {
    session.wake().await;
    let turn = session.next_turn("go");
    session.start_woken(turn).await;
}

#[tokio::test]
async fn only_an_idle_after_the_agent_has_taken_the_message_in_ends_the_turn() {
    let agent = second_version();
    let (mut session, prompt) = open(&agent).await;
    idle(&agent);
    settle().await;
    assert!(!session.rest().await.iter().any(over), "an earlier idle");
    // The prompt is answered by now; that does not end the turn either.
    accept(&agent, &prompt);
    text(&agent, "Done.");
    settle().await;
    assert!(!session.rest().await.iter().any(over));
    let usage = json!({"totalTokens": 7, "inputTokens": 4, "outputTokens": 3});
    let end = json!({"sessionUpdate": "state_update", "state": "idle",
        "stopReason": "end_turn", "usage": usage});
    said(&agent, end);
    assert!(matches!(
        session.terminal().await,
        TerminalStatus::Completed { .. }
    ));
}

#[tokio::test]
async fn work_the_agent_begins_by_itself_gets_a_turn_that_lasts_until_it_is_idle() {
    let agent = second_version();
    let mut session = settled(&agent).await;
    assert!(!session.was_woken().await);
    state(&agent, "running");
    text(&agent, "The build ");
    take_up(&mut session).await;
    text(&agent, "is done.");
    settle().await;
    let mut events = session.rest().await;
    assert!(!events.iter().any(over));
    idle(&agent);
    events.extend(session.until(over).await);
    assert_eq!(texts(&events), ["The build is done."]);
    assert_eq!(agent.count("session/prompt"), 1, "nothing is sent for it");
}

#[tokio::test]
async fn work_that_is_over_before_its_turn_begins_is_shown_whole() {
    let agent = second_version();
    let mut session = settled(&agent).await;
    state(&agent, "running");
    text(&agent, "Built.");
    idle(&agent);
    settle().await;
    take_up(&mut session).await;
    let events = session.until(over).await;
    assert_eq!(texts(&events), ["Built."]);
    assert!(!session.runtime.has_background_work(None).await);
}

#[tokio::test]
async fn an_agent_at_work_or_waiting_keeps_the_session_busy() {
    let agent = second_version();
    let session = settled(&agent).await;
    assert!(!session.runtime.has_background_work(None).await);
    state(&agent, "requires_action");
    settle().await;
    assert!(session.runtime.has_background_work(None).await);
    idle(&agent);
    settle().await;
    assert!(!session.runtime.has_background_work(None).await);
}

#[tokio::test]
async fn stop_closes_the_session_so_that_nothing_goes_on_behind_it() {
    let agent = second_version();
    let mut session = settled(&agent).await;
    state(&agent, "running");
    text(&agent, "Looking.");
    take_up(&mut session).await;
    let begun = session
        .until(|event| matches!(event, AdapterEvent::TurnUpdated { .. }))
        .await;
    if let Some(AdapterEvent::TurnUpdated { turn, .. }) = begun.last() {
        session.turn = Some(turn.id.clone());
    }
    let stop = session.stop();
    agent.heard("session/close").await;
    let status = session.terminal().await;
    assert!(matches!(status, TerminalStatus::Interrupted { .. }));
    stop.await.unwrap().unwrap();
    assert_eq!(agent.count("session/cancel"), 0);
}

#[tokio::test]
async fn an_agent_that_exits_fails_the_turn_it_has_not_said_to_be_over() {
    let agent = second_version();
    let (mut session, prompt) = open(&agent).await;
    accept(&agent, &prompt);
    text(&agent, "Looking.");
    settle().await;
    agent.die(0);
    let status = session.terminal().await;
    assert!(matches!(status, TerminalStatus::Failed(_)), "{status:?}");
}

#[tokio::test]
async fn a_permission_that_comes_with_no_turn_is_settled_by_the_mode() {
    let agent = second_version();
    let _session = settled(&agent).await;
    let asked = json!({
        "sessionId": "native-1", "title": "Run ls",
        "subject": {"type": "command", "toolCallId": "c1", "command": "ls"},
        "options": [{"optionId": "yes", "kind": "allow_once", "name": "Allow"}],
    });
    let answer = agent.ask(0, "session/request_permission", asked).await;
    assert_eq!(answer["result"]["outcome"]["optionId"], "yes", "{answer}");
}

#[tokio::test]
async fn an_agents_terminal_is_shown_as_the_call_that_names_it() {
    let agent = second_version();
    let (mut session, prompt) = open(&agent).await;
    accept(&agent, &prompt);
    let call = json!({"sessionUpdate": "tool_call", "toolCallId": "c1", "kind": "execute",
        "title": "Build", "status": "in_progress",
        "content": [{"type": "terminal", "terminalId": "t1"}]});
    said(&agent, call);
    // "built", with the two bytes of the last letter in two pieces.
    said(
        &agent,
        json!({"sessionUpdate": "terminal_update", "terminalId": "t1",
            "command": "make", "output": {"data": "YnVpbHTD"}}),
    );
    said(
        &agent,
        json!({"sessionUpdate": "terminal_output_chunk", "terminalId": "t1", "data": "qQ=="}),
    );
    // One that no call names.
    said(
        &agent,
        json!({"sessionUpdate": "terminal_update", "terminalId": "t2",
            "command": "serve", "exitStatus": {"exitCode": 1}}),
    );
    idle(&agent);
    let events = session.until(over).await;
    let items = items(&events);
    let commands: Vec<&Value> = items
        .iter()
        .filter(|it| it["type"] == "command_execution")
        .collect();
    assert_eq!(commands.len(), 2, "{commands:?}");
    assert_eq!(commands[0]["input"], "make");
    assert_eq!(commands[0]["output"], "builté");
    assert_eq!(commands[1]["input"], "serve");
    assert_eq!(commands[1]["status"], "failed");
}

#[tokio::test]
async fn a_terminal_the_agent_leaves_running_is_listed_until_it_exits() {
    let agent = second_version();
    let (mut session, prompt) = open(&agent).await;
    accept(&agent, &prompt);
    said(
        &agent,
        json!({"sessionUpdate": "terminal_update", "terminalId": "t1", "command": "serve"}),
    );
    let end = json!({"sessionUpdate": "state_update", "state": "idle", "stopReason": "end_turn",
        "background": [{"type": "terminal", "terminalId": "t1"}]});
    said(&agent, end);
    let events = session.until(over).await;
    let task = json!([{"taskId": "t1", "kind": "command", "description": "serve"}]);
    assert_eq!(listed(&events), Some(task));
    assert!(session.runtime.has_background_work(None).await);
    said(
        &agent,
        json!({"sessionUpdate": "terminal_update", "terminalId": "t1",
            "exitStatus": {"exitCode": 0}}),
    );
    settle().await;
    assert_eq!(listed(&session.rest().await), Some(json!([])));
    assert!(!session.runtime.has_background_work(None).await);
}
