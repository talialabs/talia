//! An agent that says when it works and is idle, speaks after its turns, and
//! tells of compactions itself: Copilot's ways.

use serde_json::{Value, json};
use talia_acp::testing::{Agent, Heard, Plain, Session, open_input, settle, usual};
use talia_provider::{AdapterEvent, TerminalStatus};

fn waking() -> Plain {
    Plain {
        wakes_after_turn: true,
        ..Plain::default()
    }
}

fn notice(agent: &Agent, said: &str) {
    let params = json!({"sessionId": "native-1", "notice": said});
    agent.send(
        0,
        &json!({"jsonrpc": "2.0", "method": "_plain/notice", "params": params}),
    );
}

fn say(agent: &Agent, text: &str) {
    let content = json!({"type": "text", "text": text});
    let update = json!({"sessionUpdate": "agent_message_chunk", "content": content});
    agent.update(0, "native-1", update);
}

fn answer(agent: &Agent, prompt: &Heard) {
    agent.reply(prompt, json!({"stopReason": "end_turn"}));
}

/// Whether the message went out with the instructions around it.
fn instructed(prompt: &Heard, text: &str) -> bool {
    let sent = prompt.params()["prompt"][0]["text"].as_str().unwrap();
    assert!(sent.contains(text), "{sent}");
    sent != text
}

fn replies(events: &[AdapterEvent]) -> Vec<String> {
    let text = |event: &AdapterEvent| {
        let item = serde_json::to_value(match event {
            AdapterEvent::TurnItemUpdated { item, .. } => item,
            _ => return None,
        });
        let item: Value = item.unwrap();
        let done = item["type"] == "assistant_message" && item["status"] == "completed";
        done.then(|| item["text"].as_str().map(str::to_owned))?
    };
    events.iter().filter_map(text).collect()
}

async fn open(agent: &Agent, flavor: Plain) -> (Session, Heard) {
    let mut session = Session::open(agent, flavor, open_input("full-access", None))
        .await
        .unwrap();
    let turn = session.next_turn("go");
    let prompt = session.start(turn).await;
    (session, prompt)
}

async fn next(session: &mut Session, text: &str) -> Heard {
    let turn = session.next_turn(text);
    session.start(turn).await
}

fn completed(status: &TerminalStatus) -> bool {
    matches!(status, TerminalStatus::Completed { .. })
}

#[tokio::test]
async fn idle_ends_a_turn_whose_prompt_is_held_and_only_after_word_of_work() {
    let agent = Agent::new(usual());
    let (mut session, _held) = open(&agent, waking()).await;
    notice(&agent, "idle");
    say(&agent, "ok");
    settle().await;
    let before = session.rest().await;
    let ended = |event: &AdapterEvent| matches!(event, AdapterEvent::TurnTerminal { .. });
    assert!(!before.iter().any(ended), "an idle of an earlier prompt");
    notice(&agent, "working");
    notice(&agent, "idle");
    assert!(completed(&session.terminal().await));
    // The prompt that is still out does not stand in the way of the next.
    let second = next(&mut session, "again").await;
    notice(&agent, "working");
    answer(&agent, &second);
    assert!(completed(&session.terminal().await));
}

#[tokio::test]
async fn an_answer_that_comes_after_idle_still_counts_the_instructions_as_said() {
    let agent = Agent::new(usual());
    let (mut session, first) = open(&agent, waking()).await;
    assert!(instructed(&first, "go"));
    notice(&agent, "working");
    notice(&agent, "idle");
    session.terminal().await;
    answer(&agent, &first);
    settle().await;
    assert!(!instructed(&next(&mut session, "again").await, "again"));
}

#[tokio::test]
async fn a_compaction_the_agent_tells_of_has_the_instructions_said_again() {
    let agent = Agent::new(usual());
    let (mut session, first) = open(&agent, waking()).await;
    answer(&agent, &first);
    session.terminal().await;
    notice(&agent, "compacted");
    settle().await;
    let second = next(&mut session, "after").await;
    assert!(instructed(&second, "after"));
    // Also one while the prompt that said them is still being answered.
    notice(&agent, "compacted");
    settle().await;
    answer(&agent, &second);
    session.terminal().await;
    assert!(instructed(&next(&mut session, "later").await, "later"));
}

/// A turn that ends while the agent goes on beside it.
async fn settled(agent: &Agent) -> (Session, Heard) {
    let (mut session, held) = open(agent, waking()).await;
    notice(agent, "working");
    say(agent, "Agents are still working.");
    notice(agent, "idle");
    session.terminal().await;
    (session, held)
}

async fn take_up(session: &mut Session) {
    let asked = session.wake().await;
    assert_eq!(asked.thread_id.as_str(), "thread-1");
    let turn = session.next_turn("go");
    session.start_woken(turn).await;
}

#[tokio::test]
async fn what_the_agent_says_after_its_turn_gets_a_turn_of_its_own() {
    let agent = Agent::new(usual());
    let (mut session, _held) = settled(&agent).await;
    assert!(!session.was_woken().await);
    notice(&agent, "working");
    say(&agent, "Agent 1 finished");
    notice(&agent, "idle");
    settle().await;
    take_up(&mut session).await;
    let events = session
        .until(|event| matches!(event, AdapterEvent::TurnTerminal { .. }))
        .await;
    assert_eq!(replies(&events), ["Agent 1 finished"]);
    assert_eq!(agent.count("session/prompt"), 1, "nothing is sent for it");
}

#[tokio::test]
async fn a_turn_of_the_agents_own_lasts_until_it_is_idle() {
    let agent = Agent::new(usual());
    let (mut session, _held) = settled(&agent).await;
    notice(&agent, "working");
    say(&agent, "Agent 1 ");
    take_up(&mut session).await;
    say(&agent, "finished");
    settle().await;
    let ended = |event: &AdapterEvent| matches!(event, AdapterEvent::TurnTerminal { .. });
    assert!(!session.rest().await.iter().any(ended));
    notice(&agent, "idle");
    let events = session.until(ended).await;
    assert_eq!(replies(&events), ["Agent 1 finished"]);
}

#[tokio::test]
async fn stop_ends_a_turn_of_the_agents_own_while_an_earlier_prompt_is_held() {
    let agent = Agent::new(usual());
    let (mut session, held) = settled(&agent).await;
    notice(&agent, "working");
    say(&agent, "Looking.");
    take_up(&mut session).await;
    let begun = session
        .until(|event| matches!(event, AdapterEvent::TurnUpdated { .. }))
        .await;
    if let Some(AdapterEvent::TurnUpdated { turn, .. }) = begun.last() {
        session.turn = Some(turn.id.clone());
    }
    let stop = session.stop();
    agent.heard("session/cancel").await;
    agent.reply(&held, json!({"stopReason": "cancelled"}));
    let status = session.terminal().await;
    assert!(matches!(status, TerminalStatus::Interrupted { .. }));
    stop.await.unwrap().unwrap();
}

#[tokio::test]
async fn an_agent_that_exits_fails_the_turn_of_its_own() {
    let agent = Agent::new(usual());
    let (mut session, _held) = settled(&agent).await;
    notice(&agent, "working");
    say(&agent, "Looking.");
    take_up(&mut session).await;
    agent.die(0);
    let status = session.terminal().await;
    assert!(matches!(status, TerminalStatus::Failed(_)), "{status:?}");
}

fn subagent_states(events: &[AdapterEvent]) -> Vec<String> {
    let state = |event: &AdapterEvent| match event {
        AdapterEvent::SubagentUpdated { subagent, .. } => {
            let subagent = serde_json::to_value(subagent).unwrap();
            subagent["status"].as_str().map(str::to_owned)
        }
        _ => None,
    };
    events.iter().filter_map(state).collect()
}

/// A turn that leaves a background subagent running.
async fn leaves_a_subagent(agent: &Agent) -> Session {
    let flavor = Plain {
        subagents_outlive_turns: true,
        ..waking()
    };
    let (mut session, prompt) = open(agent, flavor).await;
    let call = json!({
        "sessionUpdate": "tool_call", "toolCallId": "task-1", "title": "Review",
        "kind": "other", "status": "in_progress",
        "rawInput": {"subagentSession": "child-1"},
    });
    agent.update(0, "native-1", call);
    answer(agent, &prompt);
    session.terminal().await;
    session
}

#[tokio::test]
async fn a_subagent_left_running_fails_with_the_agents_process() {
    let agent = Agent::new(usual());
    let mut session = leaves_a_subagent(&agent).await;
    assert!(session.runtime.has_background_work(None).await);
    agent.die(0);
    settle().await;
    assert_eq!(subagent_states(&session.rest().await), ["failed"]);
    assert!(!session.runtime.has_background_work(None).await);
}

#[tokio::test]
async fn stop_after_the_turn_ends_a_subagent_left_running() {
    let agent = Agent::new(usual());
    let mut session = leaves_a_subagent(&agent).await;
    session.stop().await.unwrap().unwrap();
    assert_eq!(subagent_states(&session.rest().await), ["interrupted"]);
    assert!(agent.is_killed(0));
}
