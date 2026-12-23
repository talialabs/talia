//! The agents' tools: the answer or the refusal, and what a call stores.

use std::time::Duration;

use serde_json::{Map, Value, json};
use talia_cmd_delegation::Delegation;
use talia_kernel::{AgentCaller, AgentToolFailure, DelegatedTasks, Write};
use talia_model::*;

use crate::compare::{numbered, rows, same_effects, same_events};
use crate::world::{World, answer};

fn caller(answer: &Value) -> AgentCaller {
    let given = &answer["tool"]["caller"];
    let text = |key: &str, default: &str| given[key].as_str().unwrap_or(default).to_owned();
    AgentCaller {
        thread_id: ThreadId::new(text("threadId", "thread:parent")).unwrap(),
        instance_id: ProviderInstanceId::new(text("providerInstanceId", "claudeAgent")).unwrap(),
        request_namespace: "credential:1".to_owned(),
        may_orchestrate: given["capabilities"] != json!([]),
        environment_id: "environment:here".to_owned(),
    }
}

/// The arguments as the endpoint passes them on.
fn arguments(answer: &Value) -> (String, Map<String, Value>) {
    let tool = &answer["tool"];
    let arguments = tool["arguments"].as_object().unwrap().clone();
    (tool["name"].as_str().unwrap().to_owned(), arguments)
}

async fn call_tool(
    tasks: &Delegation,
    caller: &AgentCaller,
    tool: &str,
    arguments: Map<String, Value>,
) -> Result<Value, AgentToolFailure> {
    match tool {
        "delegate_task" => tasks.delegate(caller, arguments).await,
        "task_status" => {
            let task = NodeId::new(arguments["taskId"].as_str().unwrap()).unwrap();
            tasks.status(caller, &task).await
        }
        "task_cancel" => tasks.cancel(caller, arguments).await,
        _ => panic!("there is no tool {tool}"),
    }
}

fn same_result(answer: &Value, mine: Result<Value, AgentToolFailure>, without: &[&str]) {
    let mut mine = match mine {
        Ok(ok) => json!({ "ok": ok }),
        Err(AgentToolFailure { code, message }) => {
            json!({ "error": { "code": code, "message": message } })
        }
    };
    let mut theirs = answer["result"].clone();
    for key in without {
        for result in [&mut mine, &mut theirs] {
            result["ok"].as_object_mut().map(|ok| ok.remove(*key));
        }
    }
    let known = answer["before"].to_string();
    let shown =
        |result: &Value| numbered(&talia_json::stringify(result), &known).replace(",\"", ",\n\"");
    let name = &answer["name"];
    let (mine, theirs) = (shown(&mine), shown(&theirs));
    assert_eq!(
        mine, theirs,
        "{name}\n--- mine\n{mine}\n--- upstream\n{theirs}"
    );
}

async fn call_matches(name: &str) {
    call_gives(answer(name)).await;
}

/// Nobody has scanned the folder yet, so the call does.
#[tokio::test]
async fn folders_are_scanned_when_asked_about() {
    for name in [
        "tool-capabilities-of-folder",
        "tool-delegate-model-of-folder",
    ] {
        let mut answer = answer(name);
        answer["onScan"] = answer["catalog"].clone();
        for agent in answer["catalog"].as_array_mut().unwrap() {
            agent.as_object_mut().unwrap().remove("workspaceSnapshots");
        }
        call_gives(answer).await;
    }
}

/// A launch takes a model that the config of the folder it will work in adds.
#[tokio::test]
async fn a_launch_takes_a_model_of_its_folder() {
    let mut answer = answer("tool-delegate-model-of-folder");
    answer["onScan"] = answer["catalog"].clone();
    for agent in answer["catalog"].as_array_mut().unwrap() {
        agent.as_object_mut().unwrap().remove("workspaceSnapshots");
    }
    let world = World::of(&answer).await;
    let wanted = json!({ "instanceId": "claudeAgent", "model": "claude-of-the-folder" });
    let wanted: ModelSelection = serde_json::from_value(wanted).unwrap();
    let tasks = &world.services.reactor;
    let launch = |folder| {
        let mode = RuntimeMode::FullAccess;
        tasks.launch_selection(None, mode, wanted.clone(), folder)
    };
    let without = launch(None).await.unwrap_err();
    assert_eq!(without.code, "model_unavailable");
    assert_eq!(launch(Some("/work/tree")).await.unwrap(), wanted);
}

/// `refresh` looks again at an agent that was not installed, too.
#[tokio::test]
async fn a_refresh_finds_an_agent_that_has_been_installed() {
    let mut answer = answer("tool-capabilities-of-folder");
    answer["onRefresh"] = answer["catalog"].clone();
    for agent in answer["catalog"].as_array_mut().unwrap() {
        agent["installed"] = json!(false);
    }
    let world = World::of(&answer).await;
    let arguments = json!({ "refresh": true });
    let arguments = arguments.as_object().unwrap().clone();
    let told = capabilities(&world, arguments).await.unwrap().to_string();
    assert!(!told.contains("is not installed"), "{told}");
}

async fn call_gives(answer: Value) {
    let world = World::of(&answer).await;
    let from = world.last_sequence().await;
    let effects_before = world.rows(EFFECTS).await.len();
    let (tool, arguments) = arguments(&answer);
    let reactor = &world.services.reactor;
    let mine = match tool.as_str() {
        "orchestrator_capabilities" => capabilities(&world, arguments).await,
        _ => call_tool(reactor, &caller(&answer), &tool, arguments).await,
    };
    same_result(&answer, mine, &[]);
    same_events(
        &answer,
        &world.events_after(from).await,
        rows(&answer["events"]),
    );
    let effects = world.rows(EFFECTS).await.split_off(effects_before);
    same_effects(&answer, &effects, rows(&answer["effects"]));
}

/// The catalog as the parent thread is told of it.
async fn capabilities(
    world: &World,
    arguments: Map<String, Value>,
) -> Result<Value, AgentToolFailure> {
    let parent = ThreadId::new("thread:parent").unwrap();
    let reads = world.services.own.reads.get();
    let records = reads.thread_records(&parent, &[RecordField::Runs], Default::default());
    let thread = records.await.unwrap().thread;
    let modes = (thread.runtime_mode, thread.interaction_mode);
    let tasks = &world.services.reactor;
    tasks
        .capabilities(Some(&thread), modes.0, modes.1, arguments)
        .await
}

const EFFECTS: &str = "SELECT * FROM orchestration_v2_effect_outbox ORDER BY rowid";

/// A call that waits, while the child's agent reports the first `reported`
/// writes of the answer and `passes` goes by.
async fn wait_matches(name: &str, reported: usize, passes: Duration) {
    let answer = answer(name);
    let world = World::of(&answer).await;
    let from = world.last_sequence().await;
    let (tool, arguments) = arguments(&answer);
    let (this, caller) = (world.services.reactor.clone(), caller(&answer));
    let call = tokio::spawn(async move { call_tool(&this, &caller, &tool, arguments).await });
    world.wait_for(from, 13).await;
    while world.clock.sleepers() == 0 {
        tokio::task::yield_now().await;
    }
    let hooks = world.services.delegation.get().unwrap();
    for write in &rows(&answer["writes"])[..reported] {
        let events: Vec<Event> = serde_json::from_value(write["events"].clone()).unwrap();
        let ended: Vec<Run> = { events.iter() }
            .filter_map(|event| match &event.body {
                EventBody::RunUpdated(run) if run.completed_at.is_some() => Some(run.clone()),
                _ => None,
            })
            .map(|run| *run)
            .collect();
        let write = Write {
            events,
            ..Write::default()
        };
        world.services.sink.get().write(write).await.unwrap();
        for run in &ended {
            hooks.child_run_ended(&run.thread_id, run).await.unwrap();
        }
    }
    world.clock.advance(passes).await;
    // The wait may see the run's end before the parent has its result: here, and
    // in upstream.
    let without = ["resultContextTransferId"];
    same_result(&answer, call.await.unwrap(), &without);
    // What releases the child's session is another reaction's work, and the
    // clock stood still for what the child did.
    let of_call = |rows: &[Value]| -> Vec<Value> {
        let of_call = |row: &&Value| {
            let command = row["command_id"].as_str().unwrap_or_default();
            command.starts_with("command:mcp:")
        };
        rows.iter().filter(of_call).cloned().collect()
    };
    let mine = of_call(&world.events_after(from).await);
    let without_time = |rows: Vec<Value>| -> Vec<(Value, String)> {
        let of = |row: Value| {
            let id = row["command_id"].as_str().unwrap_or_default().to_owned();
            (row["event_type"].clone(), id)
        };
        rows.into_iter().map(of).collect()
    };
    let known = answer["before"].to_string();
    let shown = |rows| numbered(&format!("{:#?}", without_time(rows)), &known);
    assert_eq!(
        shown(mine),
        shown(of_call(rows(&answer["events"]))),
        "{name}"
    );
}

macro_rules! calls {
    ($($test:ident: $case:literal,)*) => {$(
        #[tokio::test]
        async fn $test() {
            call_matches($case).await;
        }
    )*};
}

calls! {
    delegate: "tool-delegate",
    delegate_title: "tool-delegate-title",
    delegate_role: "tool-delegate-role",
    delegate_role_command: "tool-delegate-role-command",
    delegate_again: "tool-delegate-again",
    target_alias: "tool-target-alias",
    target_record: "tool-target-record",
    target_ultracode: "tool-target-ultracode",
    target_text: "tool-target-text",
    target_driver: "tool-target-driver",
    target_own_driver: "tool-target-own-driver",
    target_other_driver: "tool-target-other-driver",
    target_wrong_driver: "tool-target-wrong-driver",
    target_unknown: "tool-target-unknown",
    target_unhealthy: "tool-target-unhealthy",
    target_unhealthy_driver: "tool-target-unhealthy-driver",
    target_switched_off: "tool-target-switched-off",
    target_switched_off_driver: "tool-target-switched-off-driver",
    target_starred: "tool-target-starred",
    target_hidden: "tool-target-hidden",
    target_ordered: "tool-target-ordered",
    target_no_model: "tool-target-no-model",
    target_close_model: "tool-target-close-model",
    target_unlisted_model: "tool-target-unlisted-model",
    target_newer_model: "tool-target-newer-model",
    target_bad_options: "tool-target-bad-options",
    target_no_options: "tool-target-no-options",
    target_suffix: "tool-target-suffix",
    target_switched_catalog: "tool-target-switched-catalog",
    target_project: "tool-target-project",
    target_here: "tool-target-here",
    mode_narrower: "tool-mode-narrower",
    mode_inherited: "tool-mode-inherited",
    mode_broader: "tool-mode-broader",
    mode_broader_interaction: "tool-mode-broader-interaction",
    mode_not_offered: "tool-mode-not-offered",
    mode_steps_down: "tool-mode-steps-down",
    mode_of_agent: "tool-mode-of-agent",
    caller_may_not: "tool-caller-may-not",
    capabilities_of_folder: "tool-capabilities-of-folder",
    delegate_model_of_folder: "tool-delegate-model-of-folder",
    status_starting: "tool-status-starting",
    status_running: "tool-status-running",
    status_question: "tool-status-question",
    status_approval: "tool-status-approval",
    status_done: "tool-status-done",
    status_done_settled_only: "tool-status-done-settled-only",
    status_silent: "tool-status-silent",
    status_failed: "tool-status-failed",
    status_disposed: "tool-status-disposed",
    status_child_works_on: "tool-status-child-works-on",
    status_child_said_more: "tool-status-child-said-more",
    status_waits_for_worker: "tool-status-waits-for-worker",
    status_unknown: "tool-status-unknown",
    status_unknown_only: "tool-status-unknown-only",
    status_foreign: "tool-status-foreign",
    status_remote_running: "tool-status-remote-running",
    status_remote_queued: "tool-status-remote-queued",
    status_remote_options: "tool-status-remote-options",
    status_remote_done: "tool-status-remote-done",
    status_remote_done_settled_only: "tool-status-remote-done-settled-only",
    status_remote_failed: "tool-status-remote-failed",
    status_remote_cancelled: "tool-status-remote-cancelled",
    status_remote_shared: "tool-status-remote-shared",
    cancel_running: "tool-cancel-running",
    cancel_reason: "tool-cancel-reason",
    cancel_starting: "tool-cancel-starting",
    cancel_done: "tool-cancel-done",
    cancel_disposed: "tool-cancel-disposed",
    cancel_working_on: "tool-cancel-working-on",
    cancel_queue: "tool-cancel-queue",
    cancel_worker: "tool-cancel-worker",
    cancel_nested: "tool-cancel-nested",
    cancel_nested_waiting: "tool-cancel-nested-waiting",
    cancel_nested_there: "tool-cancel-nested-there",
    cancel_nested_there_done: "tool-cancel-nested-there-done",
    cancel_above: "tool-cancel-above",
    cancel_unknown: "tool-cancel-unknown",
}

#[tokio::test]
async fn wait_result() {
    wait_matches("tool-wait-result", 7, Duration::ZERO).await;
}

#[tokio::test]
async fn wait_timeout() {
    wait_matches("tool-wait-timeout", 3, Duration::from_secs(5)).await;
}

#[tokio::test]
async fn wait_question() {
    wait_matches("tool-wait-question", 4, Duration::ZERO).await;
}

#[tokio::test]
async fn wait_approval() {
    wait_matches("tool-wait-approval", 4, Duration::ZERO).await;
}
