//! Saves, pauses and deletes against what upstream's `ScheduledTaskService`
//! answered and stored (`tests/upstream/regenerate.sh`).

use serde_json::{Value, json};
use talia_contracts_rpc::{
    ScheduledTaskDeleteInput, ScheduledTaskSetEnabledInput, ScheduledTaskUpsertInput,
};
use talia_kernel::ThreadTasks;
use talia_model::ThreadId;
use talia_prims::DateTimeUtc;
use talia_schedules::TaskError;

use crate::support::{Bench, SCRATCH, difference, payload, thread};

fn millis(text: &Value) -> i64 {
    DateTimeUtc::parse(text.as_str().expect("a time"))
        .expect("a time")
        .millis()
}

fn refused(error: TaskError) -> Value {
    let mut answer = json!({ "error": error.message });
    if let Some(task_id) = error.task_id {
        answer["taskId"] = task_id.into();
    }
    answer
}

async fn call(bench: &Bench, step: &Value) -> Value {
    let tasks = &bench.schedules;
    let answer = match step["op"].as_str().expect("an operation") {
        "upsert" => {
            let input: ScheduledTaskUpsertInput = payload("scheduledTasks.upsert", &step["input"]);
            tasks
                .upsert(input)
                .await
                .map(|task| json!({ "task": task }))
        }
        "setEnabled" => {
            let input: ScheduledTaskSetEnabledInput =
                payload("scheduledTasks.setEnabled", &step["input"]);
            let task = tasks.set_enabled(&input.id, input.enabled).await;
            task.map(|task| json!({ "task": task }))
        }
        "delete" => {
            let input: ScheduledTaskDeleteInput = payload("scheduledTasks.delete", &step["input"]);
            let deleted = tasks.delete(&input.id).await;
            deleted.map(|()| json!({ "id": input.id }))
        }
        "deleteForThread" => {
            let thread = ThreadId::new(step["threadId"].as_str().expect("an id")).expect("an id");
            tasks.delete_for_thread(&thread).await.map(|()| Value::Null)
        }
        "list" => {
            let list = tasks.list().await;
            list.map(|list| json!({ "tasks": list.tasks, "timeZone": list.time_zone }))
        }
        other => panic!("no operation {other}"),
    };
    answer.unwrap_or_else(refused)
}

#[tokio::test]
async fn saves_pauses_and_deletes_are_upstreams() {
    let recorded: Value = serde_json::from_str(include_str!("../tasks.json")).expect("JSON");
    for scenario in recorded.as_array().expect("scenarios") {
        let name = scenario["name"].as_str().expect("a name");
        let start = millis(&scenario["start"]);
        let bench = Bench::new(scenario["zone"].as_str().expect("a zone"), start).await;
        for seed in scenario["threads"].as_array().expect("threads") {
            bench.add_thread(thread(seed, scenario["start"].as_str().expect("a time")));
        }
        for (index, step) in scenario["steps"]
            .as_array()
            .expect("steps")
            .iter()
            .enumerate()
        {
            if !step["at"].is_null() {
                bench.clock.set_millis(millis(&step["at"])).await;
            }
            let answer = call(&bench, step).await;
            if let Some(difference) = difference(&answer, &step["answer"]) {
                panic!("{name}, step {index} {}: answer {difference}", step["op"]);
            }
            let rows = json!(bench.rows().await);
            if let Some(difference) = difference(&rows, &step["rows"]) {
                panic!("{name}, step {index} {}: rows {difference}", step["op"]);
            }
        }
    }
}

/// `resolveWorkspaceStrategy`: the No project folder, and a plain folder with no
/// repository under it, cannot hold a worktree.
#[tokio::test]
async fn a_worktree_is_saved_only_where_one_can_be_made() {
    let bench = Bench::new("UTC", 0).await;
    let mut named = json!({ "type": "worktree", "baseRef": "main" });
    let plain = named.clone();
    named["repositories"] = json!([{ "path": "app" }]);
    let cases = [
        (SCRATCH, &plain, "root"),
        (SCRATCH, &named, "root"),
        ("project-repository", &plain, "worktree"),
        ("project-plain", &plain, "root"),
        ("project-plain", &named, "worktree"),
        ("project-plain-with-repositories", &plain, "worktree"),
    ];
    for (index, (project, strategy, saved)) in cases.into_iter().enumerate() {
        let input = json!({
            "commandId": format!("save {index}"), "title": "Report", "prompt": "Report.",
            "enabled": true, "schedule": { "type": "interval", "everyMs": 3_600_000 },
            "projectId": project, "workspaceStrategy": strategy,
            "modelSelection": { "instanceId": "codex", "model": "gpt-5" },
            "runtimeMode": "full-access", "interactionMode": "default",
        });
        let task = bench
            .schedules
            .upsert(payload("scheduledTasks.upsert", &input))
            .await
            .expect("saved");
        let task = serde_json::to_value(task).expect("JSON");
        assert_eq!(
            task["workspaceStrategy"]["type"], saved,
            "{project} {strategy}"
        );
    }
}

/// `nextScheduledRunMs`: only an enabled task that continues the session of
/// this thread counts, and one with a run in progress is waited out
/// (`findSettled`).
#[tokio::test]
async fn the_next_run_in_a_thread_is_of_the_task_that_continues_it() {
    let start = "2026-05-01T08:00:00.000Z";
    let bench = Bench::new("UTC", millis(&json!(start))).await;
    bench.add_thread(thread(
        &json!({"id": "thread-a", "projectId": "project-a"}),
        start,
    ));
    let task = |id: &str, mode: &str, enabled: bool| {
        let mut input = json!({
            "commandId": id,
            "title": "Report",
            "prompt": "Summarise.",
            "enabled": enabled,
            "schedule": {"type": "interval", "everyMs": 3_600_000},
            "projectId": "project-a",
            "workspaceStrategy": {"type": "root"},
            "modelSelection": {"instanceId": "codex", "model": "gpt-5"},
            "runtimeMode": "full-access",
            "interactionMode": "default",
            "threadMode": mode,
        });
        if mode == "continue" {
            input["threadId"] = json!("thread-a");
        }
        payload::<ScheduledTaskUpsertInput>("scheduledTasks.upsert", &input)
    };
    for (id, mode, enabled) in [
        ("on", "continue", true),
        ("off", "continue", false),
        ("apart", "new_thread", true),
    ] {
        let saved = bench.schedules.upsert(task(id, mode, enabled)).await;
        saved.expect("the task");
    }
    let here = ThreadId::new("thread-a").expect("an id");
    let elsewhere = ThreadId::new("thread-b").expect("an id");
    let next = async |id: &str, thread_id: &ThreadId| {
        let id = format!("scheduled-task:{id}");
        ThreadTasks::next_run_in(&bench.schedules, &id, thread_id)
            .await
            .expect("an answer")
    };
    let hour = millis(&json!("2026-05-01T09:00:00.000Z"));
    assert_eq!(next("on", &here).await, Some(hour));
    assert_eq!(next("on", &elsewhere).await, None);
    assert_eq!(next("off", &here).await, None);
    assert_eq!(next("apart", &here).await, None);
    assert_eq!(next("gone", &here).await, None);

    // While its run waits for its thread, there is no answer yet.
    bench.stage.holding.send_replace(true);
    *bench.stage.step.lock().expect("the step") = json!({"launch": {"thread": "thread-new"}});
    let mut launched = bench.stage.launched.subscribe();
    let tasks = bench.schedules.clone();
    let run = tokio::spawn(async move { tasks.run_now("scheduled-task:apart").await });
    launched.wait_for(|count| *count == 1).await.expect("a run");
    let tasks = bench.schedules.clone();
    let there = here.clone();
    let asked = tokio::spawn(async move {
        ThreadTasks::next_run_in(&tasks, "scheduled-task:apart", &there).await
    });
    bench.rows().await;
    assert!(!asked.is_finished(), "it waits for the run");
    bench.stage.holding.send_replace(false);
    run.await.expect("the run").expect("it ran");
    assert_eq!(asked.await.expect("asked").expect("an answer"), None);
}
