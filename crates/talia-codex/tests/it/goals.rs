//! `/goal`, and what the person may write next: the goal cases of
//! `CodexAdapter.test.ts`.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_contracts::{OrchestrationV2ProviderGoalStatus as GoalStatus, ServerSettings};
use talia_kernel::{ReadError, Reads, RecordFilter, SettingsReader};
use talia_model::*;
use talia_provider::*;

use crate::codex::{from, policy, selection};
use crate::play::{Done, Play, settle, soon};

const OBJECTIVE: &str = "Keep the tests green";

fn goal(status: &str) -> Value {
    json!({
        "threadId": "native", "objective": OBJECTIVE, "status": status, "tokenBudget": null,
        "tokensUsed": 0, "timeUsedSeconds": 0, "createdAt": 1, "updatedAt": 1,
    })
}

async fn is_now(play: &mut Play, status: &str) {
    let params = json!({ "threadId": "native", "turnId": null, "goal": goal(status) });
    play.says("thread/goal/updated", params).await;
}

/// Codex starts a turn nobody asked for.
async fn goes_on(play: &mut Play, turn: &str) {
    let turn = json!({ "id": turn, "items": [], "status": "inProgress", "startedAt": 1 });
    let params = json!({ "threadId": "native", "turn": turn });
    play.says("turn/started", params).await;
}

async fn completes(play: &mut Play, turn: &str) {
    play.ends("native", turn, "completed", Value::Null).await;
}

/// Codex takes a new state of the goal; which one it was asked for.
async fn sets(play: &mut Play, status: &str) -> Value {
    let answer = json!({ "goal": goal(status) });
    let asked = soon(play.codex.takes("thread/goal/set", answer)).await;
    settle().await;
    asked
}

fn sends(play: &Play, turn: StartTurn) -> Done {
    let runtime = Arc::clone(&play.runtime);
    tokio::spawn(async move { runtime.start_turn(turn).await })
}

/// `/goal …`, up to where its first turn runs and the goal is active.
async fn has_goal(play: &mut Play) {
    let sent = sends(play, play.input(&format!("/goal {OBJECTIVE}")));
    let nothing = json!({ "goal": null });
    soon(play.codex.takes("thread/goal/get", nothing)).await;
    let asked = sets(play, "paused").await;
    assert_eq!(asked["status"], "paused");
    assert_eq!(asked["objective"], OBJECTIVE);
    let asked = play.begins("turn-0").await;
    let text = asked["input"][0]["text"].as_str().unwrap();
    assert!(text.ends_with(&format!("Start working on it now: {OBJECTIVE}")));
    let asked = sets(play, "active").await;
    assert_eq!(asked, json!({ "threadId": "native", "status": "active" }));
    soon(sent).await.unwrap().unwrap();
}

/// The states of the goal the app was told, one after the other.
async fn shown(play: &mut Play) -> Vec<(GoalStatus, bool)> {
    let threads = play.seen().await.iter();
    let goals = threads.filter_map(|event| match event {
        AdapterEvent::ThreadUpdated { thread, .. } => (*thread.goal).clone(),
        _ => None,
    });
    let mut goals: Vec<_> = goals
        .map(|goal| (goal.status, matches!(goal.resume_on_wake, Some(Some(_)))))
        .collect();
    goals.dedup();
    goals
}

/// The turns the app was told of, with the state they are in.
async fn turns(play: &mut Play) -> Vec<(String, i64, String)> {
    let events = play.seen().await.iter();
    let turns = events.filter_map(|event| match event {
        AdapterEvent::TurnUpdated { turn, .. } => {
            let id = turn.id.as_str().rsplit(':').next().unwrap().to_owned();
            Some((
                id,
                i64::try_from(turn.ordinal).unwrap(),
                format!("{:?}", turn.status),
            ))
        }
        _ => None,
    });
    turns.collect()
}

async fn replies(play: &mut Play) -> Vec<String> {
    let events = play.seen().await.iter();
    let said = events.filter_map(|event| match event {
        AdapterEvent::MessageUpdated(message) => Some(message.text.clone()),
        _ => None,
    });
    said.collect()
}

#[tokio::test]
async fn a_run_goes_on_with_its_goal() {
    let mut play = Play::new().await;
    has_goal(&mut play).await;
    is_now(&mut play, "active").await;
    completes(&mut play, "turn-0").await;
    // Nobody hears of this end before it is clear what comes next.
    assert_eq!(play.ended().await, []);
    assert_eq!(turns(&mut play).await.len(), 1);

    goes_on(&mut play, "turn-1").await;
    is_now(&mut play, "complete").await;
    completes(&mut play, "turn-1").await;
    assert_eq!(play.ended().await.len(), 1);
    let turns = turns(&mut play).await;
    let states: Vec<_> = { turns.iter() }
        .map(|(_, ordinal, status)| (*ordinal, status.as_str()))
        .collect();
    assert_eq!(
        states,
        [
            (1, "Running"),
            (1, "Completed"),
            (2, "Running"),
            (2, "Completed")
        ]
    );
    assert_eq!(
        shown(&mut play).await,
        [(GoalStatus::Active, false), (GoalStatus::Complete, false)]
    );
}

#[tokio::test]
async fn a_goal_codex_leaves_lying_pauses_before_its_run_ends() {
    let mut play = Play::new().await;
    has_goal(&mut play).await;
    completes(&mut play, "turn-0").await;
    play.passes(4_999).await;
    assert_eq!(play.ended().await, []);
    play.passes(1).await;
    assert_eq!(play.ended().await, []);
    assert_eq!(sets(&mut play, "paused").await["status"], "paused");
    assert_eq!(
        play.ended().await,
        [TerminalStatus::Completed { reason: None }]
    );
    assert_eq!(
        shown(&mut play).await.last(),
        Some(&(GoalStatus::Paused, false))
    );
}

#[tokio::test]
async fn a_stop_pauses_the_goal_and_ends_the_turn_that_runs_now() {
    let mut play = Play::new().await;
    has_goal(&mut play).await;
    let first = play.seen().await.iter().find_map(|event| match event {
        AdapterEvent::TurnUpdated { turn, .. } => Some(turn.id.clone()),
        _ => None,
    });
    completes(&mut play, "turn-0").await;
    goes_on(&mut play, "turn-1").await;
    let stop = play.stops(&first.unwrap());
    assert_eq!(sets(&mut play, "paused").await["status"], "paused");
    let asked = soon(play.codex.takes("turn/interrupt", json!({}))).await;
    assert_eq!(asked["turnId"], "turn-1");
    play.ends("native", "turn-1", "interrupted", Value::Null)
        .await;
    soon(stop).await.unwrap().unwrap();
    assert_eq!(
        play.ended().await,
        [TerminalStatus::Interrupted { reason: None }]
    );
}

#[tokio::test]
async fn a_stop_between_two_turns_ends_the_run_though_codex_never_answers() {
    let mut play = Play::new().await;
    has_goal(&mut play).await;
    let first = play.seen().await.iter().find_map(|event| match event {
        AdapterEvent::TurnUpdated { turn, .. } => Some(turn.id.clone()),
        _ => None,
    });
    completes(&mut play, "turn-0").await;
    let stop = play.stops(&first.unwrap());
    settle().await;
    play.passes(1_000).await;
    soon(stop).await.unwrap().unwrap();
    assert_eq!(
        play.ended().await,
        [TerminalStatus::Interrupted { reason: None }]
    );
    soon(play.codex.asked("thread/goal/set")).await;
    // The goal is still active, so what Codex starts now is stopped.
    goes_on(&mut play, "turn-1").await;
    assert_eq!(sets(&mut play, "paused").await["status"], "paused");
    let asked = soon(play.codex.takes("turn/interrupt", json!({}))).await;
    assert_eq!(asked["turnId"], "turn-1");
}

#[tokio::test]
async fn the_command_says_what_the_goal_is() {
    let mut play = Play::new().await;
    for (text, known, reply) in [
        ("/goal", Value::Null, Some("No goal is set.")),
        ("/goal resume", Value::Null, Some("No goal is set.")),
        ("/goal pause", Value::Null, Some("No goal is set.")),
        (
            "/goal",
            goal("usageLimited"),
            Some("Goal usage limited: Keep the tests green"),
        ),
        ("/goal pause", goal("active"), None),
    ] {
        let before = replies(&mut play).await.len();
        let ended = play.ended().await.len();
        let sent = sends(&play, play.input(text));
        soon(
            play.codex
                .takes("thread/goal/get", json!({ "goal": known })),
        )
        .await;
        if reply.is_none() {
            assert_eq!(sets(&mut play, "paused").await["status"], "paused");
        }
        soon(sent).await.unwrap().unwrap();
        let said = replies(&mut play).await;
        assert_eq!(said[before..].first().map(String::as_str), reply);
        assert_eq!(play.ended().await.len(), ended + 1);
    }
}

#[tokio::test]
async fn a_goal_that_is_too_long_changes_nothing() {
    let play = Play::new().await;
    let sent = sends(&play, play.input(&format!("/goal {}", "🦀".repeat(4_001))));
    let refused = soon(sent).await.unwrap().unwrap_err();
    let AdapterError::TurnStart {
        cause: Some(cause), ..
    } = refused
    else {
        panic!("{refused:?}");
    };
    assert_eq!(
        cause.to_string(),
        "The goal objective is 4001 characters; Codex supports at most 4000. Shorten it and send /goal again. The current goal was not changed."
    );
}

#[tokio::test]
async fn a_goal_that_is_blocked_meanwhile_is_not_made_active() {
    let mut play = Play::new().await;
    let sent = sends(&play, play.input("/goal go on with it"));
    soon(play.codex.takes("thread/goal/get", json!({ "goal": null }))).await;
    sets(&mut play, "paused").await;
    soon(play.codex.takes("thread/name/set", json!({}))).await;
    is_now(&mut play, "blocked").await;
    play.begins("turn-0").await;
    soon(sent).await.unwrap().unwrap();
    completes(&mut play, "turn-0").await;
    assert_eq!(play.ended().await.len(), 1);
}

#[tokio::test]
async fn a_message_wakes_a_goal_that_waited_for_one() {
    let mut play = Play::new().await;
    let mut turn = play.input("The task is done.");
    *turn.provider_thread.goal = Some(from(json!({
        "objective": OBJECTIVE, "status": "paused", "resumeOnWake": true,
    })));
    let sent = sends(&play, turn);
    let known = json!({ "goal": goal("paused") });
    soon(play.codex.takes("thread/goal/get", known)).await;
    let asked = play.begins("turn-0").await;
    assert_eq!(asked["input"][0]["text"], "The task is done.");
    assert_eq!(sets(&mut play, "active").await["status"], "active");
    soon(sent).await.unwrap().unwrap();
}

/// The thread is loaded to go on with a run a restart cut off, and Codex goes on
/// with the goal by itself.
async fn loads(play: &mut Play, run: &str) {
    let runtime = Arc::clone(&play.runtime);
    let input = ResumeThread {
        provider_thread: play.thread.clone(),
        thread_id: Some(from(json!("thread"))),
        model_selection: Some(selection()),
        runtime_policy: Some(policy()),
        imported_native_session: false,
        restart_continuation_run: Some(from(json!(run))),
    };
    let resumed = tokio::spawn(async move { runtime.resume_thread(input).await });
    let answer = crate::codex::native();
    soon(play.codex.takes("thread/resume", answer)).await;
    soon(resumed).await.unwrap().unwrap();
    is_now(play, "active").await;
    goes_on(play, "nobody's").await;
    // The goal stays active for the run.
    let asked = soon(play.codex.takes("turn/interrupt", json!({}))).await;
    assert_eq!(asked["turnId"], "nobody's");
}

fn continuation(play: &Play) -> StartTurn {
    let mut turn = play.input("again");
    turn.restart_continuation_of = Some(from(json!("run before")));
    turn.message.text = "The server was restarted.".to_owned();
    turn
}

#[tokio::test]
async fn a_run_a_restart_cut_off_takes_its_goal_back() {
    let mut play = Play::new().await;
    loads(&mut play, "run again").await;
    let sent = sends(&play, continuation(&play));
    settle().await;
    // Codex would add the prompt to the turn that still ends.
    play.ends("native", "nobody's", "interrupted", Value::Null)
        .await;
    let asked = play.begins("turn-0").await;
    assert_eq!(
        asked["input"][0]["text"],
        format!(
            "The server was restarted.\n\nThis thread's goal was not paused or changed, and it is still active. Do not call create_goal. For context, the goal is: {OBJECTIVE}"
        )
    );
    soon(sent).await.unwrap().unwrap();
    completes(&mut play, "turn-0").await;
    assert_eq!(play.ended().await, []);
    goes_on(&mut play, "turn-1").await;
    assert_eq!(turns(&mut play).await.last().unwrap().1, 2);
}

#[tokio::test]
async fn a_goal_nobody_takes_back_pauses() {
    let mut play = Play::new().await;
    loads(&mut play, "run first").await;
    let (first, retry) = (from(json!("run first")), from(json!("run retry")));
    { &play.runtime }.retry_restart_load(&play.thread, &first, &retry);
    // The load is another run's by now.
    soon(play.runtime.end_restart_load(&play.thread, &first)).await;
    let (runtime, thread) = (Arc::clone(&play.runtime), play.thread.clone());
    let ended = tokio::spawn(async move { runtime.end_restart_load(&thread, &retry).await });
    assert_eq!(sets(&mut play, "paused").await["status"], "paused");
    soon(ended).await.unwrap();
    assert_eq!(
        shown(&mut play).await,
        [(GoalStatus::Active, false), (GoalStatus::Paused, false)]
    );
}

struct Suggests;

impl SettingsReader for Suggests {
    fn current(&self) -> Arc<ServerSettings> {
        Arc::new(from(json!({ "promptSuggestionsEnabled": true })))
    }
}

#[tokio::test]
async fn codex_predicts_the_next_message_of_a_person() {
    let home = tempfile::tempdir().unwrap();
    let settings: Arc<dyn SettingsReader> = Arc::new(Suggests);
    let mut play = Play::with(home.path(), |host| host.settings = Some(settings)).await;
    play.start("Fix it.", "turn-0").await;
    completes(&mut play, "turn-0").await;
    let answer = json!({
        "text": "\n Run the tests ", "responseId": "response",
        "inputTokens": 100, "cachedInputTokens": 40, "outputTokens": 7,
    });
    let asked = soon(play.codex.takes("thread/sample", answer)).await;
    assert_eq!(asked["expectedTurnId"], "turn-0");
    assert_eq!(asked["turnTrigger"], "automation");
    let mut said = String::new();
    play.until(|event| match event {
        AdapterEvent::PromptSuggestion { text, .. } => {
            said.clone_from(text);
            true
        }
        _ => false,
    })
    .await;
    assert_eq!(said, "Run the tests");
    let receipts = home.path().join("state/usage/codex-samples/636f646578");
    let written = std::fs::read_to_string(receipts.join("native.jsonl")).unwrap();
    let last: Value = serde_json::from_str(written.lines().last().unwrap()).unwrap();
    assert_eq!(written.lines().count(), 4);
    assert_eq!(last["payload"]["usage"]["cached_input_tokens"], 40);

    // An agent's message is nobody's to go on with.
    let mut turn = play.input("From an agent.");
    turn.message.created_by = "agent".to_owned();
    play.start_with(turn, "turn-1").await;
    completes(&mut play, "turn-1").await;
    // The next thing Codex is asked is the next turn.
    play.start("More.", "turn-2").await;
}

/// A thread with one task of another agent.
struct Delegated(ThreadRecords);

#[async_trait]
impl Reads for Delegated {
    async fn find_thread(&self, _: &ThreadId) -> Result<Option<Thread>, ReadError> {
        unreachable!()
    }
    async fn thread_records(
        &self,
        _: &ThreadId,
        _: &[RecordField],
        _: RecordFilter,
    ) -> Result<ThreadRecords, ReadError> {
        Ok(self.0.clone())
    }
    async fn turn_item(&self, _: &ThreadId, _: &TurnItemId) -> Result<Option<TurnItem>, ReadError> {
        unreachable!()
    }
    async fn threads_to_recover(&self) -> Result<Vec<ThreadId>, ReadError> {
        unreachable!()
    }
    async fn recovery_records(&self, _: &ThreadId) -> Result<ThreadRecords, ReadError> {
        unreachable!()
    }
}

/// A thread whose run gave a task to another agent, which is in this state.
async fn with_a_task(status: &str) -> Play {
    const AT: &str = "1970-01-01T00:00:00.000Z";
    let thread = Play::new().await.input("").app_thread;
    let mut records = ThreadRecords::of(thread);
    records.runs = vec![from(json!({
        "id": "run", "threadId": "thread", "ordinal": 1, "providerInstanceId": "codex",
        "modelSelection": selection(), "providerThreadId": null, "userMessageId": "message",
        "rootNodeId": null, "activeAttemptId": null, "status": "running", "requestedAt": AT,
        "startedAt": AT, "completedAt": null, "checkpointId": null, "contextHandoffId": null,
    }))];
    records.subagents = vec![from(json!({
        "id": "task", "threadId": "thread", "runId": "run", "parentNodeId": "node",
        "origin": "app_owned", "createdBy": "agent", "driver": "codex",
        "providerInstanceId": "codex", "providerThreadId": null, "childThreadId": "child",
        "nativeTaskRef": null, "prompt": "Look around", "title": null, "model": null,
        "status": status, "result": null, "startedAt": AT, "completedAt": null, "updatedAt": AT,
    }))];
    Play::with(std::path::Path::new("/nowhere"), |host| {
        host.reads = Some(Arc::new(Delegated(records)));
        host.mcp = crate::managed::mcp();
    })
    .await
}

/// Codex's next turn could only say that the task still runs.
#[tokio::test]
async fn a_goal_waits_for_a_delegated_task_and_wakes_with_its_end() {
    let mut play = with_a_task("running").await;
    has_goal(&mut play).await;
    is_now(&mut play, "active").await;
    completes(&mut play, "turn-0").await;
    // At once, not after the time Codex has to go on.
    assert_eq!(sets(&mut play, "paused").await["status"], "paused");
    assert_eq!(
        play.ended().await,
        [TerminalStatus::Completed { reason: None }]
    );
    assert_eq!(
        shown(&mut play).await.last(),
        Some(&(GoalStatus::Paused, true))
    );

    // The end of the task is a message, and the goal goes on with it.
    let mut turn = play.input("The task is done.");
    turn.run_ordinal = 2;
    turn.provider_turn_ordinal = 2;
    turn.message.created_by = "agent".to_owned();
    let sent = sends(&play, turn);
    let asked = play.begins("turn-1").await;
    assert_eq!(asked["input"][0]["text"], "The task is done.");
    assert_eq!(sets(&mut play, "active").await["status"], "active");
    soon(sent).await.unwrap().unwrap();
    // Shown once Codex says so itself.
    is_now(&mut play, "active").await;
    assert_eq!(
        shown(&mut play).await.last(),
        Some(&(GoalStatus::Active, false))
    );
}

#[tokio::test]
async fn a_goal_does_not_wait_for_a_task_that_is_done() {
    let mut play = with_a_task("completed").await;
    has_goal(&mut play).await;
    is_now(&mut play, "active").await;
    completes(&mut play, "turn-0").await;
    goes_on(&mut play, "turn-1").await;
    assert_eq!(play.ended().await, []);
    assert_eq!(
        shown(&mut play).await.last(),
        Some(&(GoalStatus::Active, false))
    );
}

/// The thread is loaded for a run a restart cut off, and Codex says nothing of a
/// goal by itself.
async fn loads_quietly(play: &mut Play, run: &str) {
    let mut input = crate::codex::resume(&play.thread);
    input.thread_id = Some(from(json!("thread")));
    input.restart_continuation_run = Some(from(json!(run)));
    let runtime = Arc::clone(&play.runtime);
    let resumed = tokio::spawn(async move { runtime.resume_thread(input).await });
    soon(play.codex.takes("thread/resume", crate::codex::native())).await;
    soon(resumed).await.unwrap().unwrap();
}

/// 7341: a goal that Codex cannot tell, does not know or does not pause.
#[tokio::test]
async fn a_continuation_waits_until_codex_can_say_what_the_goal_is() {
    let mut play = Play::new().await;
    loads_quietly(&mut play, "run first").await;
    let mut turn = continuation(&play);
    turn.run_id = from(json!("run first"));
    let sent = sends(&play, turn);
    {
        play.codex
            .refuses_with("thread/goal/get", -32600, "Internal error")
    }
    .await;
    soon(sent).await.unwrap().unwrap_err();
    let (first, retry) = (from(json!("run first")), from(json!("run retry")));
    { &play.runtime }.retry_restart_load(&play.thread, &first, &retry);
    let mut turn = continuation(&play);
    turn.run_id = retry;
    let sent = sends(&play, turn);
    let answer = json!({ "goal": goal("active") });
    soon(play.codex.takes("thread/goal/get", answer)).await;
    play.begins("turn-0").await;
    soon(sent).await.unwrap().unwrap();
    completes(&mut play, "turn-0").await;
    goes_on(&mut play, "turn-1").await;
    is_now(&mut play, "complete").await;
    completes(&mut play, "turn-1").await;
    assert_eq!(play.ended().await.len(), 1);
    let last = shown(&mut play).await.pop();
    assert_eq!(last, Some((GoalStatus::Complete, false)));
}

#[tokio::test]
async fn a_continuation_goes_on_where_codex_knows_no_goals() {
    let mut play = Play::new().await;
    loads_quietly(&mut play, "run first").await;
    let mut turn = continuation(&play);
    turn.run_id = from(json!("run first"));
    let sent = sends(&play, turn);
    let refusal = "goals feature is disabled";
    { play.codex.refuses_with("thread/goal/get", -32600, refusal) }.await;
    play.begins("turn-0").await;
    soon(sent).await.unwrap().unwrap();
    completes(&mut play, "turn-0").await;
    assert_eq!(play.ended().await.len(), 1);
    assert_eq!(shown(&mut play).await, []);
}

#[tokio::test]
async fn a_goal_that_did_not_pause_does_so_before_the_next_turn() {
    let mut play = Play::new().await;
    loads(&mut play, "run first").await;
    play.ends("native", "nobody's", "interrupted", Value::Null)
        .await;
    let (runtime, thread) = (Arc::clone(&play.runtime), play.thread.clone());
    let run = from(json!("run first"));
    let ended = tokio::spawn(async move { runtime.end_restart_load(&thread, &run).await });
    {
        play.codex
            .refuses_with("thread/goal/set", -32600, "Internal error")
    }
    .await;
    soon(ended).await.unwrap();
    let sent = sends(&play, play.input("What is the status?"));
    assert_eq!(sets(&mut play, "paused").await["status"], "paused");
    play.begins("turn-0").await;
    soon(sent).await.unwrap().unwrap();
    completes(&mut play, "turn-0").await;
    let last = shown(&mut play).await.pop();
    assert_eq!(last, Some((GoalStatus::Paused, false)));
}
