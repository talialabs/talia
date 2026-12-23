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

/// Another call that names the session of a child that is over launches it
/// anew, in the turn that runs (`carryoverSubagents` holds what still works).
/// What the call before it says late is of the card it has.
#[tokio::test]
async fn a_new_launch_of_a_child_that_is_over_has_a_card_of_its_own() {
    let agent = second_version();
    let mut session = open(&agent).await;
    let call = |id: &str, status: &str| {
        root(
            &agent,
            json!({"sessionUpdate": "tool_call_update", "toolCallId": id, "title": "Review",
                "status": status, "rawInput": {"subagentSession": "child-1"}}),
        );
    };
    call("d1", "in_progress");
    announced(&agent, "running");
    delegated(&agent, "d1", "Look at it.");
    finished(&agent);
    call("d1", "completed");
    idle(&agent);
    assert_eq!(states(&session.until(over).await), ["running", "completed"]);

    go_on(&agent, &mut session).await;
    call("d2", "in_progress");
    call("d1", "completed");
    settle().await;
    let mut later = session.rest().await;
    assert_eq!(states(&later), ["running"]);
    call("d2", "completed");
    call("d1", "completed");
    idle(&agent);
    let ended = session.until(over).await;
    assert_eq!(states(&ended), ["completed"]);
    later.extend(ended);
    let threads = later.iter();
    let threads = threads.filter(|it| matches!(it, AdapterEvent::AppThreadCreated { .. }));
    assert_eq!(threads.count(), 1);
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

/// The end of an earlier launch of a child, told again while the next one
/// works after its turn, is not the next one's end.
#[tokio::test]
async fn an_end_told_again_is_of_the_card_of_its_own_call() {
    let agent = second_version();
    let mut session = open(&agent).await;
    let call = |id: &str, status: &str| {
        root(
            &agent,
            json!({"sessionUpdate": "tool_call_update", "toolCallId": id, "title": "Review",
                "status": status, "rawInput": {"subagentSession": "child-1"}}),
        );
    };
    call("d1", "in_progress");
    announced(&agent, "running");
    delegated(&agent, "d1", "Look at it.");
    finished(&agent);
    call("d1", "completed");
    idle(&agent);
    assert_eq!(states(&session.until(over).await), ["running", "completed"]);
    go_on(&agent, &mut session).await;
    call("d2", "in_progress");
    idle(&agent);
    assert_eq!(states(&session.until(over).await), ["running"]);

    call("d1", "completed");
    settle().await;
    assert!(states(&session.rest().await).is_empty(), "d2 works on");
    call("d2", "completed");
    settle().await;
    assert_eq!(states(&session.rest().await), ["completed"]);
}

/// A child launched anew that then takes up its work: what it says is on the
/// card the child has had (`child.subagent`, set once by `syncNativeChildren`).
#[tokio::test]
async fn a_child_launched_anew_speaks_on_its_own_card() {
    let agent = second_version();
    let mut session = open(&agent).await;
    let call = |id: &str, status: &str| {
        root(
            &agent,
            json!({"sessionUpdate": "tool_call_update", "toolCallId": id, "title": "Review",
                "status": status, "rawInput": {"subagentSession": "child-1"}}),
        );
    };
    let threads = |events: &[AdapterEvent]| {
        let id = |event: &AdapterEvent| match event {
            AdapterEvent::AppThreadCreated { thread, .. } => {
                Some(serde_json::to_value(thread).unwrap()["id"].clone())
            }
            _ => None,
        };
        events.iter().filter_map(id).collect::<Vec<_>>()
    };
    call("d1", "in_progress");
    announced(&agent, "running");
    delegated(&agent, "d1", "Look at it.");
    finished(&agent);
    call("d1", "completed");
    idle(&agent);
    let first = threads(&session.until(over).await);
    go_on(&agent, &mut session).await;
    call("d2", "in_progress");
    announced(&agent, "running");
    says(&agent, "Still fine.");
    finished(&agent);
    idle(&agent);
    let events = session.until(over).await;
    let said = events.iter().rev().find_map(|event| match event {
        AdapterEvent::TurnItemUpdated { item, .. } => {
            let item = serde_json::to_value(item).unwrap();
            (item["text"] == "Still fine.").then(|| item["threadId"].clone())
        }
        _ => None,
    });
    assert_eq!(said.as_ref(), first.first());

    // The new launch still worked when its turn ended: its end is told.
    call("d2", "completed");
    settle().await;
    assert_eq!(states(&session.rest().await), ["completed"]);
}

/// What a child calls is named as the thread's own calls are
/// (`normalizeToolCall` in `projectNativeChildFrame`).
#[tokio::test]
async fn a_childs_call_is_named_as_the_agents_calls_are() {
    let agent = second_version();
    let mut session = open(&agent).await;
    announced(&agent, "running");
    delegated(&agent, "d1", "Look at it.");
    child(
        &agent,
        json!({"sessionUpdate": "tool_call_update", "toolCallId": "k1", "title": "Tool",
            "kind": "other", "status": "completed", "_meta": {"tool": "find_file"}}),
    );
    finished(&agent);
    idle(&agent);
    let events = session.until(over).await;
    let mut titles = events.iter().filter_map(|event| match event {
        AdapterEvent::TurnItemUpdated { item, .. } => {
            let item = serde_json::to_value(item).unwrap();
            (item["type"] == "dynamic_tool").then(|| item["title"].clone())
        }
        _ => None,
    });
    assert_eq!(titles.next_back(), Some(json!("find_file")));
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

async fn take_up(session: &mut Session) {
    session.wake().await;
    let turn = session.next_turn("go");
    session.start_woken(turn).await;
}

/// How often a card was written as over.
fn ends(events: &[AdapterEvent]) -> usize {
    let over = |event: &&AdapterEvent| match event {
        AdapterEvent::SubagentUpdated { subagent, .. } => {
            serde_json::to_value(subagent).unwrap()["status"] != "running"
        }
        _ => false,
    };
    events.iter().filter(over).count()
}

/// The status the parent's call or the child's was last written with.
fn call_status(events: &[AdapterEvent]) -> Option<String> {
    events.iter().rev().find_map(|event| match event {
        AdapterEvent::TurnItemUpdated { item, .. } => {
            let item = serde_json::to_value(item).unwrap();
            let call = item["type"] == "dynamic_tool" || item["type"] == "command_execution";
            call.then(|| item["status"].as_str().unwrap().to_owned())
        }
        _ => None,
    })
}

fn opens_call(agent: &Agent) {
    child(
        agent,
        json!({"sessionUpdate": "tool_call_update", "toolCallId": "k1", "title": "ls",
            "kind": "execute", "status": "in_progress"}),
    );
}

/// A message takes the place of the turn, which the agent answers as cancelled.
async fn replaced(agent: &Agent, session: &mut Session) -> Vec<AdapterEvent> {
    let replaced = session.replace();
    agent.heard("session/cancel").await;
    root(
        agent,
        json!({"sessionUpdate": "state_update", "state": "idle", "stopReason": "cancelled"}),
    );
    let events = session.until(over).await;
    replaced.await.unwrap().unwrap();
    events
}

#[tokio::test]
async fn two_children_that_were_over_are_both_given_more() {
    let agent = second_version();
    let mut session = open(&agent).await;
    let other = |state: &str| {
        root(
            &agent,
            json!({"sessionUpdate": "subagent_update", "sessionId": "child-2", "title": "Build",
                "state": {"state": state}}),
        );
    };
    let ask = |id: &str, text: &str| {
        agent.update(
            0,
            "child-2",
            json!({"sessionUpdate": "session_message", "messageId": id,
                "senderSessionId": "native-1", "recipientSessionId": "child-2",
                "content": [{"type": "text", "text": text}]}),
        );
    };
    let done = || {
        agent.update(
            0,
            "child-2",
            json!({"sessionUpdate": "state_update", "state": "idle", "stopReason": "end_turn"}),
        );
    };
    announced(&agent, "running");
    delegated(&agent, "d1", "Look at it.");
    other("running");
    ask("e1", "Build it.");
    finished(&agent);
    done();
    idle(&agent);
    session.until(over).await;

    go_on(&agent, &mut session).await;
    announced(&agent, "running");
    delegated(&agent, "d2", "Look again.");
    other("running");
    ask("e2", "Build again.");
    finished(&agent);
    done();
    idle(&agent);
    let events = session.until(over).await;
    let told: Vec<_> = items(&events, true)
        .into_iter()
        .filter(|(kind, _)| kind == "user_message")
        .map(|(_, text)| text)
        .collect();
    assert_eq!(told, ["Look again.", "Build again."]);
    assert_eq!(ends(&events), 2);
}

#[tokio::test]
async fn a_child_that_was_cancelled_shows_what_it_is_given_later() {
    let agent = second_version();
    let mut session = open(&agent).await;
    announced(&agent, "running");
    delegated(&agent, "d1", "Look at it.");
    child(
        &agent,
        json!({"sessionUpdate": "state_update", "state": "idle", "stopReason": "cancelled"}),
    );
    idle(&agent);
    assert_eq!(states(&session.until(over).await), ["running", "cancelled"]);

    go_on(&agent, &mut session).await;
    announced(&agent, "running");
    delegated(&agent, "d2", "Look again.");
    says(&agent, "It is fine.");
    finished(&agent);
    idle(&agent);
    let events = session.until(over).await;
    let heard = ("assistant_message".to_owned(), "It is fine.".to_owned());
    assert!(items(&events, true).contains(&heard));
    assert_eq!(states(&events), ["running", "completed"]);
}

#[tokio::test]
async fn stop_ends_a_child_and_its_call_once() {
    let agent = second_version();
    let mut session = open(&agent).await;
    announced(&agent, "running");
    delegated(&agent, "d1", "Look at it.");
    opens_call(&agent);
    settle().await;
    let stopped = session.stop();
    let mut events = session.until(over).await;
    stopped.await.unwrap().unwrap();
    says(&agent, "Too late.");
    finished(&agent);
    events.extend(session.rest().await);
    assert_eq!(states(&events), ["running", "interrupted"]);
    assert_eq!(ends(&events), 1);
    assert_eq!(call_status(&events).as_deref(), Some("interrupted"));
    assert!(!session.was_woken().await);
    assert!(!session.runtime.has_background_work(None).await);
}

#[tokio::test]
async fn stop_ends_a_child_that_works_on_after_its_turn_was_replaced() {
    let agent = second_version();
    let mut session = open(&agent).await;
    announced(&agent, "running");
    delegated(&agent, "d1", "Look at it.");
    opens_call(&agent);
    settle().await;
    let first = replaced(&agent, &mut session).await;
    assert_eq!(states(&first), ["running"]);
    assert_eq!(call_status(&first).as_deref(), Some("running"));
    assert!(session.runtime.has_background_work(None).await);
    let stopped = session.stop();
    stopped.await.unwrap().unwrap();
    let events = session.rest().await;
    assert_eq!(states(&events), ["interrupted"]);
    assert_eq!(ends(&events), 1);
    assert_eq!(call_status(&events).as_deref(), Some("interrupted"));
    assert!(!session.runtime.has_background_work(None).await);
}

#[tokio::test]
async fn a_child_that_goes_on_between_turns_asks_for_one_that_shows_it() {
    for cut_short in [false, true] {
        let agent = second_version();
        let mut session = open(&agent).await;
        announced(&agent, "running");
        delegated(&agent, "d1", "Look at it.");
        if cut_short {
            settle().await;
            replaced(&agent, &mut session).await;
        } else {
            finished(&agent);
            idle(&agent);
            session.until(over).await;
            // What is said of it once it is over is written where it belongs.
            says(&agent, "One thing more.");
            let late = session.rest().await;
            let heard = ("assistant_message".to_owned(), "One thing more.".to_owned());
            assert!(items(&late, true).contains(&heard), "{late:?}");
            assert!(!session.was_woken().await, "nothing new for a turn to show");
            announced(&agent, "running");
            delegated(&agent, "d2", "Look again.");
        }
        says(&agent, " It is fine.");
        take_up(&mut session).await;
        finished(&agent);
        idle(&agent);
        let mut events = session.until(over).await;
        // The turn can end before the child does, which keeps its card there.
        events.extend(session.rest().await);
        let shown = items(&events, true);
        assert!(
            shown.iter().any(|(_, text)| text.ends_with("It is fine.")),
            "cut short: {cut_short}: {shown:?}"
        );
        assert_eq!(
            states(&events),
            ["running", "completed"],
            "cut short: {cut_short}"
        );
        // Behind a turn that was stopped short, what the agent last said of
        // itself is `cancelled`, and ends the turn it asked for as such: what
        // the child says after it then asks for one more, as upstream does.
        if !cut_short {
            assert!(!session.was_woken().await);
        }
    }
}

#[tokio::test]
async fn a_child_that_ends_between_turns_is_over_on_its_card_at_once() {
    let agent = second_version();
    let mut session = open(&agent).await;
    announced(&agent, "running");
    delegated(&agent, "d1", "Look at it.");
    opens_call(&agent);
    settle().await;
    replaced(&agent, &mut session).await;
    says(&agent, "It is fine.");
    finished(&agent);
    let between = session.rest().await;
    assert_eq!(states(&between), ["completed"]);
    assert_eq!(call_status(&between).as_deref(), Some("interrupted"));

    take_up(&mut session).await;
    idle(&agent);
    let events = session.until(over).await;
    let heard = ("assistant_message".to_owned(), "It is fine.".to_owned());
    assert!(items(&events, true).contains(&heard));
    assert_eq!(states(&events), ["running", "completed"]);
    assert!(!session.was_woken().await);
    assert!(!session.runtime.has_background_work(None).await);
}

#[tokio::test]
async fn a_new_process_shows_a_child_of_the_old_one_when_it_is_given_more() {
    for cut_short in [false, true] {
        let agent = second_version();
        let mut session = open(&agent).await;
        announced(&agent, "running");
        delegated(&agent, "d1", "Look at it.");
        let mut events = if cut_short {
            settle().await;
            replaced(&agent, &mut session).await
        } else {
            finished(&agent);
            idle(&agent);
            session.until(over).await
        };
        agent.die(0);
        settle().await;
        events.extend(session.rest().await);
        // As upstream says it of a child whose turn was stopped short.
        let ended = if cut_short {
            "interrupted"
        } else {
            "completed"
        };
        assert_eq!(states(&events), ["running", ended]);
        assert!(!session.runtime.has_background_work(None).await);

        let turn = session.next_turn("go");
        let prompt = session.start(turn).await;
        let root = |update| agent.update(1, "native-1", update);
        let child = |update| agent.update(1, "child-1", update);
        root(
            json!({"sessionUpdate": "user_message_chunk", "messageId": "u",
            "content": {"type": "text", "text": "go"}}),
        );
        agent.reply(&prompt, json!({}));
        root(
            json!({"sessionUpdate": "subagent_update", "sessionId": "child-1",
            "title": "Review", "state": {"state": "running"}}),
        );
        child(
            json!({"sessionUpdate": "session_message", "messageId": "d2",
            "senderSessionId": "native-1", "recipientSessionId": "child-1",
            "content": [{"type": "text", "text": "Look again."}]}),
        );
        child(json!({"sessionUpdate": "state_update", "state": "idle",
            "stopReason": "end_turn"}));
        root(json!({"sessionUpdate": "state_update", "state": "idle", "stopReason": "end_turn"}));
        let events = session.until(over).await;
        let told = ("user_message".to_owned(), "Look again.".to_owned());
        assert!(items(&events, true).contains(&told));
        assert_eq!(states(&events), ["running", "completed"]);
    }
}

#[tokio::test]
async fn a_child_that_takes_up_work_again_starts_its_words_anew() {
    let agent = second_version();
    let mut session = open(&agent).await;
    announced(&agent, "running");
    delegated(&agent, "d1", "Look at it.");
    says(&agent, "It is fine.");
    finished(&agent);
    idle(&agent);
    session.until(over).await;

    go_on(&agent, &mut session).await;
    announced(&agent, "running");
    delegated(&agent, "d2", "Look again.");
    // Under the id of the first one, as an agent may.
    says(&agent, "Still fine.");
    finished(&agent);
    idle(&agent);
    let events = session.until(over).await;
    let heard = ("assistant_message".to_owned(), "Still fine.".to_owned());
    assert!(
        items(&events, true).contains(&heard),
        "{:?}",
        items(&events, true)
    );
}

#[tokio::test]
async fn what_a_child_said_is_written_when_a_message_takes_the_place_of_the_turn() {
    let agent = second_version();
    let mut session = open(&agent).await;
    announced(&agent, "running");
    delegated(&agent, "d1", "Look at it.");
    says(&agent, "It is ");
    says(&agent, "fine.");
    settle().await;
    let events = replaced(&agent, &mut session).await;
    let heard = ("assistant_message".to_owned(), "It is fine.".to_owned());
    assert!(
        items(&events, true).contains(&heard),
        "{:?}",
        items(&events, true)
    );
}

#[tokio::test]
async fn a_child_that_changes_turns_has_its_open_call_written_again() {
    let agent = second_version();
    let mut session = open(&agent).await;
    announced(&agent, "running");
    delegated(&agent, "d1", "Look at it.");
    opens_call(&agent);
    settle().await;
    replaced(&agent, &mut session).await;
    let turn = session.next_turn("go");
    let prompt = session.start(turn).await;
    let events = session.rest().await;
    assert_eq!(call_status(&events).as_deref(), Some("running"));
    accept(&agent, &prompt);
}
