//! When the person is called: the courses of events that upstream's own relay
//! went through (`tests/upstream/record.mjs`), and what a restart does.

use std::time::Duration;

use serde_json::{Value, json};

use crate::support::{Machine, START, asks, at, base, ends, runs};

fn kind(phase: &str) -> &'static str {
    match phase {
        "waiting_for_approval" => "approval",
        "waiting_for_input" => "input",
        "completed" => "finished",
        "failed" => "failed",
        other => panic!("{other}"),
    }
}

#[tokio::test]
async fn a_phone_is_called_when_upstream_calls_one() {
    let recorded = include_str!("../upstream/expected/courses.json");
    let recorded: Value = serde_json::from_str(recorded).unwrap();
    assert_eq!(recorded["start"], json!(START));
    let rest = recorded["rest"].as_i64().unwrap();
    let courses = recorded["courses"].as_array().unwrap();
    assert!(courses.len() > 25);
    for course in courses {
        let name = course["name"].as_str().unwrap();
        let alerts = course["alerts"].as_array().unwrap();
        let steps = course["steps"].as_array().unwrap();
        let machine = Machine::new().await;
        // Takes the first second.
        machine.on("phone").await;
        let end = steps.last().unwrap()["at"].as_i64().unwrap() + rest;
        for now in 1..=end {
            if now > 1 {
                machine.passes(1).await;
            }
            // So that a slow machine keeps their order.
            let before = alerts
                .iter()
                .filter(|alert| alert["at"].as_i64().unwrap() < now - 1);
            machine.push.hears(before.count(), name).await;
            for step in steps.iter().filter(|step| step["at"] == json!(now)) {
                let changes = step
                    .as_object()
                    .unwrap()
                    .iter()
                    .filter(|(id, _)| *id != "at");
                for (id, said) in changes {
                    machine.thread(id, said).await;
                }
            }
        }
        let got = machine.push.hears_only(alerts.len(), name).await;
        for (got, alert) in got.iter().zip(alerts) {
            let expected = json!({
                "v": 1,
                "environmentId": recorded["environmentId"],
                "threadId": alert["thread"],
                "kind": kind(alert["phase"].as_str().unwrap()),
                "title": alert["title"],
                "line": alert["line"],
            });
            assert_eq!(got.message, expected, "{name}");
        }
    }
}

/// Puts into the database what the first look finds.
async fn waits_in_the_database(machine: &Machine, thread: &str, request: &str) {
    let (thread, request) = (thread.to_owned(), request.to_owned());
    let written = machine.store.write(move |tx| {
        tx.execute(
            "INSERT INTO orchestration_v2_projection_runtime_requests
               (runtime_request_id, thread_id, node_id, kind, status, created_at, payload_json)
             VALUES (?1, ?2, 'node', 'command', 'pending', ?3, '{}')",
            [request, thread, at(0)],
        )?;
        Ok::<_, talia_store::Error>(())
    });
    written.await.unwrap();
}

async fn ended_in_the_database(machine: &Machine, thread: &str, run: &str, seconds: i64) {
    let (thread, run) = (thread.to_owned(), run.to_owned());
    let written = machine.store.write(move |tx| {
        tx.execute(
            "INSERT INTO orchestration_v2_projection_runs
               (run_id, thread_id, ordinal, provider, status, requested_at, completed_at,
                payload_json)
             VALUES (?1, ?2, 1, 'codex', 'completed', ?3, ?3, '{}')",
            [run, thread, at(seconds)],
        )?;
        Ok::<_, talia_store::Error>(())
    });
    written.await.unwrap();
}

fn set(machine: &Machine, id: &str, said: &Value) {
    set_in(&machine.world, id, said);
}

fn set_in(world: &crate::support::World, id: &str, said: &Value) {
    let mut thread = base();
    let all = thread.as_object_mut().unwrap();
    all.insert("id".to_owned(), id.into());
    all.extend(said.as_object().unwrap().clone());
    world.threads.lock().unwrap().insert(id.to_owned(), thread);
}

#[tokio::test]
async fn what_waited_when_notices_were_turned_on_is_not_news() {
    let machine = Machine::new().await;
    waits_in_the_database(&machine, "one", "a1").await;
    set(&machine, "one", &asks(0, "a1"));
    machine.on("phone").await;
    machine.passes(10).await;
    // It is still the same wait.
    machine.thread("one", &asks(0, "a1")).await;
    machine.passes(1).await;
    machine.push.hears_only(0, "the same wait").await;
    machine.thread("one", &asks(12, "a2")).await;
    machine.passes(1).await;
    machine.push.hears_only(1, "another wait").await;
}

#[tokio::test]
async fn a_restart_tells_nothing_twice_and_what_came_meanwhile_once() {
    let machine = Machine::new().await;
    machine.on("phone").await;
    machine.thread("told", &asks(1, "a1")).await;
    machine.thread("works", &runs(1)).await;
    machine.passes(1).await;
    machine.push.hears_only(1, "before").await;
    waits_in_the_database(&machine, "told", "a1").await;
    waits_in_the_database(&machine, "new", "a2").await;
    ended_in_the_database(&machine, "works", "r1", 30).await;
    ended_in_the_database(&machine, "old", "r2", -300).await;

    let machine = machine.restarts(Duration::from_secs(60), |world| {
        set_in(world, "new", &asks(20, "a2"));
        set_in(world, "works", &ends(30, "r1", "completed"));
        set_in(world, "old", &ends(-300, "r2", "completed"));
    });
    let machine = machine.await;
    machine.passes(10).await;
    let got = machine.push.hears_only(3, "after the first restart").await;
    let mut told: Vec<_> = got[1..]
        .iter()
        .map(|it| (it.message["threadId"].as_str().unwrap(), it.kind()))
        .collect();
    told.sort_unstable();
    assert_eq!(told, [("new", "approval"), ("works", "finished")]);

    let machine = machine.restarts(Duration::from_secs(5), |_| {}).await;
    machine.passes(10).await;
    machine.push.hears_only(3, "after the second restart").await;
}

#[tokio::test]
async fn what_ended_long_before_a_start_is_not_news() {
    let machine = Machine::new().await;
    machine.on("phone").await;
    ended_in_the_database(&machine, "works", "r1", 30).await;
    let machine = machine.restarts(Duration::from_secs(3600), |world| {
        set_in(world, "works", &ends(30, "r1", "completed"));
    });
    let machine = machine.await;
    machine.passes(10).await;
    machine.push.hears_only(0, "an hour ago").await;
}

#[tokio::test]
async fn what_cannot_be_read_is_read_again() {
    let machine = Machine::new().await;
    machine.on("phone").await;
    *machine.world.are_threads_read.lock().unwrap() = false;
    machine.thread("one", &asks(1, "a1")).await;
    machine.passes(5).await;
    machine.push.hears_only(0, "not readable").await;
    *machine.world.are_threads_read.lock().unwrap() = true;
    machine.passes(30).await;
    machine.push.hears_only(1, "readable").await;
}

#[tokio::test]
async fn a_project_that_is_gone_has_no_notices() {
    let machine = Machine::new().await;
    machine.on("phone").await;
    let mut thread = asks(1, "a1");
    thread["projectId"] = "another-project".into();
    machine.thread("one", &thread).await;
    machine.passes(2).await;
    machine.push.hears_only(0, "no project").await;
}
