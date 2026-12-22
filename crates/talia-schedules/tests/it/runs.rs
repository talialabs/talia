//! Runs as upstream's service makes them: what it asks of the launch and of the
//! thread, and the rows afterwards (`runs.json`).

use std::time::Duration;

use serde_json::{Value, json};
use talia_contracts_rpc::{ScheduledTaskSetEnabledInput, ScheduledTaskUpsertInput};
use talia_kernel::{EventSink as _, Write};
use talia_model::{
    EventBody, EventDraft, EventId, Run, ThreadId, ThreadRecords, Timestamp, TurnItem,
};

use crate::support::{Bench, difference, millis, payload, settled, thread};

/// The calls of a step by command id: runs of one tick go side by side.
fn sorted(mut calls: Vec<Value>) -> Value {
    calls.sort_by_key(|call| {
        let input = call.get("launch").unwrap_or(&call["send"]);
        input["commandId"].as_str().unwrap_or_default().to_owned()
    });
    calls.into()
}

/// What upstream asked for, without what talia says another way.
fn expected_calls(step: &Value) -> Vec<Value> {
    let calls = step["calls"].as_array().expect("calls");
    calls
        .iter()
        .map(|call| match call.get("launch") {
            Some(launch) => json!({ "launch": launch }),
            None => {
                let mut send = call["send"].clone();
                let object = send.as_object_mut().expect("an object");
                // The command finds the project by its thread.
                object.remove("projectId");
                json!({ "send": send })
            }
        })
        .collect()
}

async fn finish(bench: &Bench, record: &Value) {
    let run: Run = serde_json::from_value(record.clone()).expect("a recorded run");
    {
        let mut threads = bench.reads.threads.lock().expect("the threads");
        let records = threads.get_mut(&run.thread_id).expect("a seeded thread");
        let stored = records.runs.iter_mut().find(|stored| stored.id == run.id);
        *stored.expect("a run that was sent") = run.clone();
    }
    let (thread_id, at) = (run.thread_id.clone(), run.requested_at);
    write(bench, thread_id, at, EventBody::RunUpdated(Box::new(run))).await;
}

/// The agent has read a steered prompt.
async fn read(bench: &Bench, record: &Value) {
    let item: TurnItem = serde_json::from_value(record.clone()).expect("a recorded item");
    let TurnItem::UserMessage(prompt) = &item else {
        panic!("not a prompt: {record}");
    };
    {
        let mut threads = bench.reads.threads.lock().expect("the threads");
        let records = threads.get_mut(&prompt.thread_id).expect("a seeded thread");
        let stored = records.turn_items.iter_mut().find(
            |stored| matches!(stored, TurnItem::UserMessage(stored) if stored.id == prompt.id),
        );
        *stored.expect("an item that was sent") = item.clone();
    }
    let thread_id = prompt.thread_id.clone();
    let at = prompt.updated_at;
    write(
        bench,
        thread_id,
        at,
        EventBody::TurnItemUpdated(Box::new(item)),
    )
    .await;
}

async fn write(bench: &Bench, thread_id: ThreadId, at: Timestamp, body: EventBody) {
    let id = format!("test:{}", bench.sink.events().len());
    let draft = EventDraft::new(thread_id, at, body);
    let write = Write {
        events: vec![draft.with_id(EventId::new(id).expect("an id"))],
        ..Write::default()
    };
    bench.sink.write(write).await.expect("a written event");
}

/// Does the step and returns what to compare with the recorded answer.
async fn step(bench: &Bench, step: &Value) -> Value {
    let tasks = &bench.schedules;
    let told = |error: talia_schedules::TaskError| {
        let wire = error.wire();
        let mut told = json!({ "error": wire["message"] });
        if let Some(task_id) = wire.get("taskId") {
            told["taskId"] = task_id.clone();
        }
        told
    };
    match step["op"].as_str().expect("an op") {
        "upsert" => {
            let input: ScheduledTaskUpsertInput = payload("scheduledTasks.upsert", &step["input"]);
            tasks.upsert(input).await.map_or_else(told, |_| Value::Null)
        }
        "setEnabled" => {
            let input: ScheduledTaskSetEnabledInput =
                payload("scheduledTasks.setEnabled", &step["input"]);
            let set = tasks.set_enabled(&input.id, input.enabled).await;
            set.map_or_else(told, |_| Value::Null)
        }
        "tick" => {
            for run in tasks.tick().await.expect("a tick") {
                run.await.expect("a run");
            }
            Value::Null
        }
        "runNow" => {
            let id = step["id"].as_str().expect("an id");
            let ran = tasks.run_now(id).await;
            ran.map_or_else(told, |ran| json!({ "dispatchFailed": ran.dispatch_failed }))
        }
        "finish" => {
            finish(bench, &step["written"]).await;
            Value::Null
        }
        "read" => {
            read(bench, &step["written"]).await;
            Value::Null
        }
        "advance" => Value::Null,
        other => panic!("no such step: {other}"),
    }
}

#[tokio::test]
async fn runs_as_upstream() {
    let scenarios: Value = serde_json::from_str(include_str!("../runs.json")).expect("runs.json");
    for scenario in scenarios.as_array().expect("scenarios") {
        let name = scenario["name"].as_str().expect("a name");
        let zone = scenario["zone"].as_str().expect("a zone");
        let bench = Bench::new(zone, millis(&scenario["start"])).await;
        for seed in scenario["threads"].as_array().expect("threads") {
            let records = ThreadRecords::of(thread(seed, "2026-05-01T08:00:00.000Z"));
            let mut threads = bench.reads.threads.lock().expect("the threads");
            threads.insert(records.thread.id.clone(), records);
        }
        for (index, recorded) in scenario["steps"]
            .as_array()
            .expect("steps")
            .iter()
            .enumerate()
        {
            let at = format!("{name}, step {index} ({})", recorded["op"]);
            if recorded["at"].is_string() {
                bench.clock.set_millis(millis(&recorded["at"])).await;
            }
            *bench.stage.step.lock().expect("the step") = recorded.clone();
            let mut changes = bench.schedules.changes();
            let answer = step(&bench, recorded).await;
            assert_eq!(difference(&answer, &recorded["answer"]), None, "{at}");

            // A wait that began after the clock moved needs it to move again.
            if recorded["op"] == "advance" {
                for _ in 0..200 {
                    if difference(&bench.rows().await.into(), &recorded["rows"]).is_none() {
                        break;
                    }
                    bench.clock.advance(Duration::from_secs(31)).await;
                    let changed =
                        tokio::time::timeout(Duration::from_millis(20), changes.changed());
                    if let Ok(changed) = changed.await {
                        changed.expect("the tasks");
                    }
                }
            }
            let rows = settled(&bench, &mut changes, &recorded["rows"]).await;
            assert_eq!(rows, Ok(()), "{at}");

            let asked = std::mem::take(&mut *bench.stage.asked.lock().expect("asked"));
            let differs = difference(&sorted(asked), &sorted(expected_calls(recorded)));
            assert_eq!(differs, None, "{at}");
        }
        bench.schedules.shutdown().await;
    }
}
