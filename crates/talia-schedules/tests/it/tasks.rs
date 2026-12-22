//! Saves, pauses and deletes against what upstream's `ScheduledTaskService`
//! answered and stored (`tests/upstream/regenerate.sh`).

use serde_json::{Value, json};
use talia_contracts_rpc::{
    ScheduledTaskDeleteInput, ScheduledTaskSetEnabledInput, ScheduledTaskUpsertInput,
};
use talia_model::ThreadId;
use talia_prims::DateTimeUtc;
use talia_schedules::TaskError;

use crate::support::{Bench, difference, payload, thread};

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
