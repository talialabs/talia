//! Requests on a webhook task's URL, through the whole service, against what
//! upstream's service does with the same requests (`webhook.json`): the answer,
//! what is launched, and the rows afterwards.

use std::sync::LazyLock;
use std::time::Duration;

use serde_json::{Map, Value, json};
use talia_contracts_rpc::{ScheduledTask, ScheduledTaskUpsertInput};
use talia_kernel::{HookRequest, RelayedDelivery, TaskHooks as _};
use talia_store::rusqlite::types::Value as Column;

use crate::support::{Bench, difference, millis, payload};

const TASK: &str = "scheduled-task:hook";

static FRAME: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new("webhook-data-[0-9a-f]{12}").expect("a pattern"));

/// What is drawn by chance, named by the order it shows up in.
#[derive(Default)]
struct Names {
    ids: Vec<String>,
    tokens: Vec<String>,
}

fn note(list: &mut Vec<String>, value: &Value) {
    if let Some(value) = value.as_str()
        && !list.iter().any(|held| held == value)
    {
        list.push(value.to_owned());
    }
}

impl Names {
    fn named(&self, value: Value) -> Value {
        match value {
            Value::String(text) => {
                let mut text = FRAME
                    .replace_all(&text, "webhook-data-<frame>")
                    .into_owned();
                for (number, id) in self.ids.iter().enumerate() {
                    text = text.replace(id, &format!("delivery:#{number}"));
                }
                for (number, token) in self.tokens.iter().enumerate() {
                    text = text.replace(token, &format!("<token{number}>"));
                }
                // A long text is cut as the recording cuts it.
                if text.encode_utf16().count() > 400 {
                    let head: String = text.chars().take(40).collect();
                    text = format!("{head}…({})", text.encode_utf16().count());
                }
                text.into()
            }
            Value::Array(list) => list.into_iter().map(|v| self.named(v)).collect(),
            Value::Object(object) => object
                .into_iter()
                .map(|(key, value)| (key, self.named(value)))
                .collect::<Map<_, _>>()
                .into(),
            other => other,
        }
    }
}

/// The recording cuts a long body, which is one character repeated.
fn whole(text: &str) -> String {
    let long = text.split_once('…').and_then(|(head, rest)| {
        let times = rest.strip_prefix('(')?.strip_suffix(')')?.parse().ok()?;
        Some(head.chars().next()?.to_string().repeat(times))
    });
    long.unwrap_or_else(|| text.to_owned())
}

async fn select(bench: &Bench, sql: &'static str) -> Vec<Value> {
    bench
        .store
        .read(move |conn| {
            let mut statement = conn.prepare(sql)?;
            let names: Vec<String> = statement.column_names().map(str::to_owned).collect();
            let rows = statement.query_map([], |row| {
                let mut object = Map::new();
                for (index, name) in names.iter().enumerate() {
                    let value = match row.get::<_, Column>(index)? {
                        Column::Null => Value::Null,
                        Column::Integer(number) => number.into(),
                        Column::Text(text) => text.into(),
                        other => json!(format!("{other:?}")),
                    };
                    object.insert(name.clone(), value);
                }
                Ok(Value::Object(object))
            })?;
            Ok::<_, talia_store::Error>(rows.collect::<Result<Vec<_>, _>>()?)
        })
        .await
        .expect("the rows")
}

/// The answer of the step and everything it left behind.
async fn state(bench: &Bench, names: &mut Names, answer: &Value) -> Value {
    let tasks = select(
        bench,
        "SELECT enabled, schedule_json, webhook_token, webhook_secret, last_run_status,
           last_run_error, run_count, last_run_webhook_delivery_id
         FROM scheduled_tasks ORDER BY task_id",
    )
    .await;
    let deliveries = select(
        bench,
        "SELECT delivery_id, received_at, method, query, headers_json, body_bytes,
           body_truncated, outcome, signature_verified, missing_fields_json, error,
           length(body) AS body_length, length(rendered_prompt) AS prompt_length
         FROM scheduled_task_webhook_deliveries ORDER BY received_at, rowid",
    )
    .await;
    let pending = select(
        bench,
        "SELECT delivery_id, state, due_at, request_json, delivery_ids_json
         FROM scheduled_task_webhook_pending ORDER BY due_at, rowid",
    )
    .await;
    let keys = select(
        bench,
        "SELECT replay_key, delivery_id, expires_at
         FROM scheduled_task_webhook_replay_keys ORDER BY expires_at, rowid",
    )
    .await;
    for task in &tasks {
        note(&mut names.tokens, &task["webhook_token"]);
    }
    for row in &deliveries {
        note(&mut names.ids, &row["delivery_id"]);
    }
    note(&mut names.ids, &answer["ok"]["deliveryId"]);
    let asked = bench.stage.asked.lock().expect("asked").clone();
    let calls: Vec<Value> = asked
        .iter()
        .map(|call| {
            let launch = &call["launch"];
            json!({ "launch": {
                "commandId": launch["commandId"],
                "text": launch["initialMessage"]["text"],
            } })
        })
        .collect();
    names.named(json!({
        "answer": answer,
        "calls": calls,
        "tasks": tasks,
        "deliveries": deliveries,
        "pending": pending,
        "keys": keys,
    }))
}

/// What there is besides where the account service has a part.
async fn relayed(bench: &Bench, url: &Value) -> Value {
    let claims = select(
        bench,
        "SELECT relay_delivery_id, task_id, seen_at
         FROM scheduled_task_webhook_relay_deliveries ORDER BY relay_delivery_id",
    )
    .await;
    let list = bench.schedules.list().await.expect("the tasks").tasks;
    let listed: Vec<Value> = list.iter().map(|task| address(Some(task))).collect();
    json!({ "claims": claims, "url": url, "listed": listed })
}

fn address(task: Option<&ScheduledTask>) -> Value {
    let webhook = task.and_then(|task| task.webhook.as_ref()?.as_ref());
    json!(webhook.and_then(|webhook| webhook.url.as_ref()))
}

fn told(result: Result<Value, talia_schedules::TaskError>) -> Value {
    match result {
        Ok(value) => json!({ "ok": value }),
        Err(error) => json!({ "error": error.message }),
    }
}

/// Upstream's answer to a request, as the sender of one reads it.
fn expected_hook(answer: &Value) -> Value {
    let result = &answer["ok"];
    match result["_tag"].as_str().expect("a tag") {
        "accepted" => json!({
            "status": 202,
            "body": { "deliveryId": result["deliveryId"] },
            "outcome": result["outcome"],
        }),
        "not_found" => json!({
            "status": 404, "body": { "error": "hook_not_found" }, "outcome": "not_found",
        }),
        "rejected_signature" => json!({
            "status": 401,
            "body": { "error": "invalid_signature" },
            "outcome": "rejected_signature",
        }),
        "disabled" => json!({
            "status": 409, "body": { "error": "hook_disabled" }, "outcome": "disabled",
        }),
        "expired" => json!({
            "status": 410, "body": { "error": "delivery_too_old" }, "outcome": "expired",
        }),
        other => panic!("no scenario answers {other}"),
    }
}

#[tokio::test]
async fn requests_run_tasks_as_upstreams_service_does() {
    let recorded: Value =
        talia_json::parse(include_str!("../webhook.json")).expect("the recording");
    for scenario in recorded["service"].as_array().expect("scenarios") {
        let name = scenario["name"].as_str().expect("a name");
        let bench = Bench::new("UTC", millis(&scenario["start"])).await;
        let mut names = Names::default();
        let (mut first, mut current) = (String::new(), String::new());
        let mut listed: Vec<String> = Vec::new();
        for (at, recorded) in scenario["steps"]
            .as_array()
            .expect("steps")
            .iter()
            .enumerate()
        {
            let step = &recorded["step"];
            if let Some(time) = step.get("at").filter(|at| !at.is_null()) {
                bench.clock.set_millis(millis(time)).await;
            }
            *bench.stage.step.lock().expect("the step") = step.clone();
            bench.stage.asked.lock().expect("asked").clear();
            let tasks = &bench.schedules;
            let mut url = Value::Null;
            let mut answer = match step["op"].as_str().expect("an op") {
                "upsert" => {
                    let input: ScheduledTaskUpsertInput =
                        payload("scheduledTasks.upsert", &step["input"]);
                    let saved = tasks.upsert(input).await;
                    if let Ok(task) = &saved
                        && let Some(Some(webhook)) = &task.webhook
                    {
                        current = webhook.path.rsplit('/').next().unwrap_or_default().into();
                        if first.is_empty() {
                            first.clone_from(&current);
                        }
                    }
                    url = address(saved.as_ref().ok());
                    told(saved.map(|_| Value::Null))
                }
                "link" => {
                    let base = step["base"].as_str().map(str::to_owned);
                    *bench.stage.hooks.lock().expect("the address") = base;
                    json!({ "ok": null })
                }
                "hook" => {
                    let body = match &step["body"] {
                        Value::String(text) => whole(text),
                        other => talia_json::stringify(other),
                    };
                    let headers = step
                        .get("headers")
                        .cloned()
                        .unwrap_or_else(|| json!({ "content-type": "application/json" }));
                    let request = HookRequest {
                        hook_id: step["hookId"].as_str().unwrap_or(TASK).to_owned(),
                        token: match step["token"].as_str() {
                            Some("wrong") => "wrong".to_owned(),
                            Some("first") => first.clone(),
                            _ => current.clone(),
                        },
                        method: step["method"].as_str().unwrap_or("POST").to_owned(),
                        query: step["query"].as_str().unwrap_or_default().to_owned(),
                        headers: headers
                            .as_object()
                            .expect("headers")
                            .iter()
                            .map(|(k, v)| (k.clone(), v.as_str().expect("a value").into()))
                            .collect(),
                        body: body.into_bytes(),
                        relayed: step.get("relay").map(|relay| RelayedDelivery {
                            id: relay["id"].as_str().expect("an id").to_owned(),
                            received_at: relay["receivedAt"].as_str().expect("a time").to_owned(),
                        }),
                    };
                    let answered = tasks.deliver(request).await;
                    json!({
                        "status": answered.status,
                        "body": answered.body,
                        "outcome": answered.outcome,
                    })
                }
                "rotate" => {
                    let rotated = tasks.rotate_webhook_token(TASK).await;
                    if let Ok(task) = &rotated
                        && let Some(Some(webhook)) = &task.webhook
                    {
                        current = webhook.path.rsplit('/').next().unwrap_or_default().into();
                    }
                    url = address(rotated.as_ref().ok());
                    told(rotated.map(|_| Value::Null))
                }
                "list" => {
                    let any = step["acceptAnyOutcome"] == json!(true);
                    let found = tasks.webhook_deliveries(TASK, any).await;
                    if let Ok(found) = &found {
                        listed = found.iter().map(|d| d.id.to_string()).collect();
                    }
                    told(found.map(|found| json!({ "deliveries": found })))
                }
                "get" => {
                    let number = usize::try_from(step["n"].as_u64().expect("n")).expect("n");
                    let id = listed.get(number).map_or("delivery:none", String::as_str);
                    let any = step["acceptAnyOutcome"] == json!(true);
                    let found = tasks.webhook_delivery(TASK, id, any).await;
                    told(found.map(|found| json!({ "delivery": found })))
                }
                "dispatch" => {
                    for sending in tasks.send_held().await.expect("the held deliveries") {
                        sending.await.expect("a sender");
                    }
                    json!({ "ok": null })
                }
                "runNow" => told(tasks.run_now(TASK).await.map(|_| Value::Null)),
                "pause" => told(tasks.set_enabled(TASK, false).await.map(|_| Value::Null)),
                "setEnabled" => {
                    let enabled = step["enabled"] == json!(true);
                    let set = tasks.set_enabled(TASK, enabled).await;
                    url = address(set.as_ref().ok());
                    told(set.map(|_| Value::Null))
                }
                "delete" => told(tasks.delete(TASK).await.map(|_| Value::Null)),
                other => panic!("no {other}"),
            };
            let mut expected = recorded.clone();
            let expected = expected.as_object_mut().expect("a step");
            expected.remove("step");
            let theirs = expected.get_mut("answer").expect("an answer");
            match step["op"].as_str().expect("an op") {
                "hook" => *theirs = expected_hook(theirs),
                // The tasks themselves are compared in `tasks.rs`.
                "upsert" | "rotate" | "runNow" | "pause" | "setEnabled" | "delete"
                    if theirs.get("ok").is_some() =>
                {
                    *theirs = json!({ "ok": null });
                }
                _ => {}
            }
            let expected = Value::Object(expected.clone());
            // A delivery's run goes on beside its answer.
            let mut tries = 0;
            loop {
                if let Some(id) = answer["body"]["deliveryId"].as_str() {
                    note(&mut names.ids, &id.into());
                }
                let mut ours = state(&bench, &mut names, &answer).await;
                if expected.get("claims").is_some() {
                    let part = names.named(relayed(&bench, &url).await);
                    let part = part.as_object().expect("an object").clone();
                    ours.as_object_mut().expect("an object").extend(part);
                }
                let Some(differs) = difference(&ours, &expected) else {
                    answer = Value::Null;
                    break;
                };
                tries += 1;
                assert!(tries < 500, "{name}, step {at} ({}): {differs}", step["op"]);
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(answer.is_null());
        }
    }
}
