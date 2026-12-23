//! Subagents that an agent of version 2 tells of as sessions of their own.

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

fn root(agent: &Agent, update: Value) {
    agent.update(0, "native-1", update);
}

fn child(agent: &Agent, update: Value) {
    agent.update(0, "child-1", update);
}

fn announced(agent: &Agent, state: &str) {
    root(
        agent,
        json!({"sessionUpdate": "subagent_update", "sessionId": "child-1", "title": "Review",
            "state": {"state": state}}),
    );
}

fn delegated(agent: &Agent, id: &str, text: &str) {
    let message = json!({"sessionUpdate": "session_message", "messageId": id,
        "senderSessionId": "native-1", "recipientSessionId": "child-1",
        "content": [{"type": "text", "text": text}]});
    child(agent, message.clone());
    // The parent's session mirrors it.
    root(agent, message);
}

fn says(agent: &Agent, text: &str) {
    let content = json!({"type": "text", "text": text});
    child(
        agent,
        json!({"sessionUpdate": "agent_message_chunk", "messageId": "c", "content": content}),
    );
}

fn finished(agent: &Agent) {
    child(
        agent,
        json!({"sessionUpdate": "state_update", "state": "idle", "stopReason": "end_turn"}),
    );
}

fn idle(agent: &Agent) {
    root(
        agent,
        json!({"sessionUpdate": "state_update", "state": "idle", "stopReason": "end_turn"}),
    );
}

fn accept(agent: &Agent, prompt: &Heard) {
    let message = json!({"sessionUpdate": "user_message_chunk", "messageId": "u",
        "content": {"type": "text", "text": "go"}});
    root(agent, message);
    agent.reply(prompt, json!({}));
}

async fn open(agent: &Agent) -> Session {
    let flavor = Plain {
        follows_work_state: true,
        subagents_outlive_turns: true,
        ..Plain::default()
    };
    let mut session = Session::open(agent, flavor, open_input("full-access", None))
        .await
        .unwrap();
    let turn = session.next_turn("go");
    let prompt = session.start(turn).await;
    accept(agent, &prompt);
    session
}

async fn go_on(agent: &Agent, session: &mut Session) {
    let turn = session.next_turn("go");
    let prompt = session.start(turn).await;
    accept(agent, &prompt);
}

fn over(event: &AdapterEvent) -> bool {
    matches!(event, AdapterEvent::TurnTerminal { .. })
}

/// The subagent's state each time it was written.
fn states(events: &[AdapterEvent]) -> Vec<String> {
    let state = |event: &AdapterEvent| match event {
        AdapterEvent::SubagentUpdated { subagent, .. } => {
            let subagent = serde_json::to_value(subagent).unwrap();
            subagent["status"].as_str().map(str::to_owned)
        }
        _ => None,
    };
    let mut states: Vec<String> = events.iter().filter_map(state).collect();
    states.dedup();
    states
}

/// The last state of each item, as `(type, text)`, of the parent or the child.
fn items(events: &[AdapterEvent], of_child: bool) -> Vec<(String, String)> {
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
    let word = |item: &Value, key: &str| item[key].as_str().unwrap_or("").to_owned();
    items
        .iter()
        .filter(|item| (item["threadId"] != "thread-1") == of_child)
        .map(|item| (word(item, "type"), word(item, "text")))
        .collect()
}

#[tokio::test]
async fn a_child_session_is_a_subagent_with_a_thread_of_its_own() {
    let agent = second_version();
    let mut session = open(&agent).await;
    announced(&agent, "running");
    delegated(&agent, "d1", "Look at it.");
    says(&agent, "It is fine.");
    finished(&agent);
    idle(&agent);
    let events = session.until(over).await;
    assert_eq!(states(&events), ["running", "completed"]);
    let subagent = [("subagent".to_owned(), String::new())];
    assert_eq!(items(&events, false), subagent, "no rows of the mirrors");
    let text = |kind: &str, text: &str| (kind.to_owned(), text.to_owned());
    assert_eq!(
        items(&events, true),
        [
            text("user_message", "Look at it."),
            text("assistant_message", "It is fine."),
        ]
    );
}

#[tokio::test]
async fn a_child_works_on_when_the_turn_completes_and_takes_more_on_a_later_one() {
    let agent = second_version();
    let mut session = open(&agent).await;
    announced(&agent, "running");
    delegated(&agent, "d1", "Look at it.");
    idle(&agent);
    let events = session.until(over).await;
    assert_eq!(states(&events), ["running"]);
    assert!(session.runtime.has_background_work(None).await);
    // Between the turns, when nothing would write words that are held back.
    says(&agent, "Still ");
    says(&agent, "looking.");
    settle().await;
    let heard = ("assistant_message".to_owned(), "Still looking.".to_owned());
    assert!(items(&session.rest().await, true).contains(&heard));
    finished(&agent);
    settle().await;
    let events = session.rest().await;
    assert_eq!(states(&events), ["completed"]);
    assert!(!session.runtime.has_background_work(None).await);

    go_on(&agent, &mut session).await;
    delegated(&agent, "d2", "Look again.");
    finished(&agent);
    idle(&agent);
    let events = session.until(over).await;
    assert_eq!(states(&events), ["running", "completed"]);
    let asked = ("user_message".to_owned(), "Look again.".to_owned());
    assert!(items(&events, true).contains(&asked));
}

/// The call that launched the child speaks again when its turn is over: of the
/// same child, on the turn that shows it.
#[tokio::test]
async fn a_launch_call_that_reports_later_makes_no_second_subagent() {
    let agent = second_version();
    let mut session = open(&agent).await;
    let call = |status: &str| {
        root(
            &agent,
            json!({"sessionUpdate": "tool_call_update", "toolCallId": "d1", "title": "Review",
                "status": status, "rawInput": {"subagentSession": "child-1"}}),
        );
    };
    call("in_progress");
    announced(&agent, "running");
    delegated(&agent, "d1", "Look at it.");
    idle(&agent);
    let mut events = session.until(over).await;
    assert_eq!(states(&events), ["running"]);

    go_on(&agent, &mut session).await;
    says(&agent, "It is fine.");
    finished(&agent);
    call("completed");
    call("completed");
    idle(&agent);
    let later = session.until(over).await;
    assert_eq!(states(&later), ["completed"]);
    events.extend(later);
    let threads = events.iter();
    let threads = threads.filter(|it| matches!(it, AdapterEvent::AppThreadCreated { .. }));
    assert_eq!(threads.count(), 1);
    assert!(!session.runtime.has_background_work(None).await);
}

/// A child that is over while one below it works is shown at work, and ends
/// with that one, also when its turn completed before.
#[tokio::test]
async fn a_child_waits_for_the_one_below_it_after_the_turn() {
    for exits in [false, true] {
        let agent = second_version();
        let mut session = open(&agent).await;
        announced(&agent, "running");
        delegated(&agent, "d1", "Look at it.");
        let below = |state: Value| {
            child(
                &agent,
                json!({"sessionUpdate": "subagent_update", "sessionId": "child-2", "state": state}),
            );
        };
        below(json!({"state": "running"}));
        finished(&agent);
        idle(&agent);
        assert_eq!(states(&session.until(over).await), ["running"]);
        if exits {
            agent.die(0);
        } else {
            below(json!({"state": "idle", "stopReason": "end_turn"}));
        }
        settle().await;
        let ended = if exits { "failed" } else { "completed" };
        assert_eq!(states(&session.rest().await), [ended]);
        assert!(!session.runtime.has_background_work(None).await);
    }
}

#[tokio::test]
async fn an_agent_that_exits_fails_the_children_that_work() {
    let agent = second_version();
    let mut session = open(&agent).await;
    announced(&agent, "running");
    delegated(&agent, "d1", "Look at it.");
    idle(&agent);
    session.until(over).await;
    agent.die(0);
    settle().await;
    assert_eq!(states(&session.rest().await), ["failed"]);
    assert!(!session.runtime.has_background_work(None).await);
}

#[tokio::test]
async fn a_child_asks_for_what_it_wants_to_do() {
    let agent = second_version();
    let mut session = open(&agent).await;
    announced(&agent, "running");
    delegated(&agent, "d1", "Look at it.");
    let asked = json!({
        "sessionId": "child-1", "title": "Run ls",
        "subject": {"type": "command", "toolCallId": "c1", "command": "ls"},
        "options": [{"optionId": "yes", "kind": "allow_once", "name": "Allow"}],
    });
    let answer = agent.ask(0, "session/request_permission", asked).await;
    assert_eq!(answer["result"]["outcome"]["optionId"], "yes", "{answer}");
    finished(&agent);
    idle(&agent);
    let TerminalStatus::Completed { .. } = session.terminal().await else {
        panic!("the turn completes");
    };
}

/// A child that was over when its turn completed and is given more in a later
/// one: upstream shows the card in that turn, what was asked and what the child
/// says (`tests/oracle/fuzz.mjs`: a card `completed`, "Look again.", "Still fine.").
#[tokio::test]
async fn a_child_that_was_over_shows_what_it_does_in_a_later_turn() {
    let agent = second_version();
    let mut session = open(&agent).await;
    announced(&agent, "running");
    delegated(&agent, "d1", "Look at it.");
    says(&agent, "It is fine.");
    finished(&agent);
    idle(&agent);
    assert_eq!(states(&session.until(over).await), ["running", "completed"]);

    go_on(&agent, &mut session).await;
    announced(&agent, "running");
    delegated(&agent, "d2", "Look again.");
    let content = json!({"type": "text", "text": "Still fine."});
    child(
        &agent,
        json!({"sessionUpdate": "agent_message_chunk", "messageId": "c2", "content": content}),
    );
    finished(&agent);
    idle(&agent);
    let events = session.until(over).await;
    let said = items(&events, true);
    let text = |kind: &str, text: &str| (kind.to_owned(), text.to_owned());
    assert!(
        said.contains(&text("user_message", "Look again."))
            && said.contains(&text("assistant_message", "Still fine.")),
        "the second turn shows of the child: {said:?}, its card: {:?}",
        states(&events)
    );
    assert_eq!(states(&events), ["running", "completed"]);
}

/// Upstream ends what a child has open once the child is over
/// (`publishNativeChildStatus`, `terminalizeSubagentTools`).
#[tokio::test]
async fn a_child_that_is_over_leaves_no_call_running() {
    let agent = second_version();
    let mut session = open(&agent).await;
    announced(&agent, "running");
    delegated(&agent, "d1", "Look at it.");
    child(
        &agent,
        json!({"sessionUpdate": "tool_call_update", "toolCallId": "k1", "title": "ls",
            "kind": "execute", "status": "in_progress"}),
    );
    finished(&agent);
    idle(&agent);
    let mut events = session.until(over).await;
    settle().await;
    events.extend(session.rest().await);
    assert_eq!(states(&events), ["running", "completed"]);
    let call = events.iter().rev().find_map(|event| match event {
        AdapterEvent::TurnItemUpdated { item, .. } => {
            let item = serde_json::to_value(item).unwrap();
            (item["type"] == "dynamic_tool" || item["type"] == "command_execution").then_some(item)
        }
        _ => None,
    });
    let call = call.expect("the call is shown");
    assert_eq!(
        call["status"], "interrupted",
        "the call of a child that is over"
    );
}

/// A message that takes the turn's place cancels the parent's prompt, not its
/// children: upstream leaves the card `running`, and the next turn shows what
/// the child says and that it is over (`tests/oracle/fuzz.mjs`).
#[tokio::test]
async fn a_child_works_on_when_a_message_takes_the_place_of_its_turn() {
    let agent = second_version();
    let mut session = open(&agent).await;
    announced(&agent, "running");
    delegated(&agent, "d1", "Look at it.");
    settle().await;
    let replaced = session.replace();
    agent.heard("session/cancel").await;
    root(
        &agent,
        json!({"sessionUpdate": "state_update", "state": "idle", "stopReason": "cancelled"}),
    );
    let first = session.until(over).await;
    replaced.await.unwrap().unwrap();

    go_on(&agent, &mut session).await;
    says(&agent, "It is fine.");
    finished(&agent);
    idle(&agent);
    let second = session.until(over).await;
    let heard = ("assistant_message".to_owned(), "It is fine.".to_owned());
    assert!(
        items(&second, true).contains(&heard),
        "the child's thread: {:?}, its card: {:?}, then {:?}",
        items(&second, true),
        states(&first),
        states(&second)
    );
    assert_eq!(states(&first), ["running"]);
    assert_eq!(states(&second), ["running", "completed"]);
}
