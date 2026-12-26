//! What a person sees of work that a turn left running (upstream's tests of
//! the same in `OpenCode2Adapter.test.ts`).

use talia_provider::{AwaitTasks, UnmatchedTasks};

use super::beside::shell_job;
use super::*;

/// What is said of a command: its row, or more of its output.
#[derive(Debug, PartialEq)]
enum Shown {
    Row {
        status: &'static str,
        output: Option<String>,
        exit: Option<i64>,
        run: Option<String>,
        for_the_session: bool,
    },
    Output(String, bool),
}

fn row(status: &'static str, output: Option<&str>, exit: Option<i64>) -> Shown {
    Shown::Row {
        status,
        output: output.map(str::to_owned),
        exit,
        run: Some("run-1".to_owned()),
        for_the_session: false,
    }
}

fn shown(event: AdapterEvent) -> Option<Shown> {
    match event {
        AdapterEvent::TurnItemUpdated {
            item,
            session_scoped,
            ..
        } => {
            let item = serde_json::to_value(&item).unwrap();
            // A row of the launch itself names the call.
            let of_a_shell = item["nativeItemRef"]["nativeId"]
                .as_str()
                .is_some_and(|it| it.starts_with("sh_"));
            (item["type"] == "command_execution" && of_a_shell).then(|| Shown::Row {
                status: match item["status"].as_str().unwrap() {
                    "running" => "running",
                    "completed" => "completed",
                    "failed" => "failed",
                    _ => "interrupted",
                },
                output: item["output"].as_str().map(str::to_owned),
                exit: item["exitCode"].as_i64(),
                run: item["runId"].as_str().map(str::to_owned),
                for_the_session: session_scoped,
            })
        }
        AdapterEvent::CommandOutput { chunk, replace, .. } => Some(Shown::Output(chunk, replace)),
        _ => None,
    }
}

/// The tasks a thread says run beside its turns.
pub(super) fn tasks(event: AdapterEvent) -> Option<Value> {
    match event {
        AdapterEvent::ThreadUpdated { thread, .. } => {
            let thread = serde_json::to_value(&thread).unwrap();
            thread.get("pendingBackgroundTasks").cloned()
        }
        _ => None,
    }
}

impl Second {
    pub(super) fn has_shell(&self, id: &str, status: &str, exit: Option<i64>, output: &str) {
        let shell = json!({"status": status, "exit": exit, "output": output});
        self.server.world().shells.insert(id.to_owned(), shell);
    }

    async fn await_tasks(
        &self,
        ids: &[&str],
        awaited: bool,
        person: bool,
    ) -> Result<Vec<String>, UnmatchedTasks> {
        let input = AwaitTasks {
            provider_thread: self.thread.clone(),
            task_ids: ids.iter().map(|&it| it.to_owned()).collect(),
            awaited,
            needs_user_action: person,
            user_action: person.then(|| json!({"action": "Approve the sign-in"})),
        };
        self.runtime.await_background_tasks(input).await.unwrap()
    }
}

#[tokio::test]
async fn the_row_of_a_shell_goes_on_after_its_turn() {
    let mut second = Second::open().await;
    running(&mut second).await;
    second.has_shell("sh_1", "running", None, "watching\n");
    second.launched("shell", json!({"shellID": "sh_1"}));
    assert_eq!(
        second.event(shown).await,
        row("running", Some("watching\n"), None)
    );
    // From the beginning, whatever was shown before.
    let first = Shown::Output("watching\n".to_owned(), true);
    assert_eq!(second.event(shown).await, first);
    second.over().await;

    second.has_shell("sh_1", "exited", Some(3), "watching\n");
    let ended = json!({"id": "sh_1", "exit": 3, "status": "exited"});
    second.push("shell.exited", ended);
    assert_eq!(
        second.event(shown).await,
        row("failed", Some("watching\n"), Some(3))
    );
    assert_eq!(second.event(tasks).await, json!([]));
    assert!(!second.works_beside().await);
}

#[tokio::test]
async fn a_shell_is_marked_as_waited_for() {
    let mut second = Second::open().await;
    running(&mut second).await;
    second.launched("shell", json!({"shellID": "sh_1"}));
    second.until_beside(true).await;
    let ids = ["sh_1", "sh_1", "sh_other"];
    let matched = second.await_tasks(&ids, true, true).await;
    assert_eq!(matched.unwrap(), ["sh_1"]);
    let marked = second
        .event(|event| tasks(event).filter(|it| it[0]["awaited"] == true))
        .await;
    assert_eq!(marked[0]["needsUserAction"], true);
    assert_eq!(marked[0]["userAction"]["action"], "Approve the sign-in");

    // "Done" starts a turn, which may have read the thread before the mark
    // was gone.
    let mut stale = serde_json::to_value(&second.thread).unwrap();
    stale["pendingBackgroundTasks"] = marked;
    second.await_tasks(&["sh_1"], true, false).await.unwrap();
    let left = second.event(tasks).await;
    assert_eq!(left[0]["awaited"], true);
    assert_eq!(left[0].get("needsUserAction"), None);
    second.thread = serde_json::from_value(stale).unwrap();
    second.load().await;
    let loaded = serde_json::to_value(&second.thread).unwrap();
    assert_eq!(loaded["pendingBackgroundTasks"], left);

    second.await_tasks(&ids, false, true).await.unwrap();
    let unmarked = second.event(tasks).await;
    assert_eq!(unmarked[0].get("awaited"), None);
    assert_eq!(unmarked[0].get("needsUserAction"), None);
    assert_eq!(unmarked[0].get("userAction"), None);
    assert_eq!(
        second.await_tasks(&["sh_other"], true, false).await,
        Err(UnmatchedTasks::Unknown)
    );
}

#[tokio::test]
async fn a_person_stops_one_task() {
    let mut second = Second::open().await;
    running(&mut second).await;
    second.has_shell("sh_1", "running", None, "watching\n");
    second.launched("shell", json!({"shellID": "sh_1"}));
    second.launched("execute", json!({"jobID": "job_1"}));
    second.over().await;
    let stop = |id: &str| second.runtime.stop_task(&second.thread, id.to_owned());
    stop("sh_other").await.unwrap();
    stop("sh_1").await.unwrap();
    assert_eq!(second.requests("DELETE /api/shell/sh_1"), 1);
    assert_eq!(second.requests("/cancel"), 0);
    let stopped = |event| {
        shown(event).filter(|it| matches!(it, Shown::Row { status, .. } if *status != "running"))
    };
    let last = second.event(stopped).await;
    assert_eq!(last, row("interrupted", Some("watching\n"), None));
    assert!(second.works_beside().await);
    let stop = |id: &str| second.runtime.stop_task(&second.thread, id.to_owned());
    stop("job_1").await.unwrap();
    assert_eq!(second.requests("/api/experimental/job/job_1/cancel"), 1);
    assert!(!second.works_beside().await);
}

#[tokio::test]
async fn a_shell_found_running_has_a_row_of_the_thread() {
    let mut second = Second::open().await;
    let tasks_before = json!([{"taskId": "sh_1", "kind": "command", "awaited": true}]);
    let mut thread = serde_json::to_value(&second.thread).unwrap();
    thread["lastRunOrdinal"] = 7.into();
    thread["pendingBackgroundTasks"] = tasks_before;
    second.thread = serde_json::from_value(thread).unwrap();
    second.server.world().jobs = vec![shell_job("sh_1", "running")];
    second.has_shell("sh_1", "running", None, "watching\n");
    second.reopen().await;
    let run = Some("run:thread:thread:ordinal:7".to_owned());
    let found = |status, exit| Shown::Row {
        status,
        output: Some("watching\n".to_owned()),
        exit,
        run: run.clone(),
        for_the_session: true,
    };
    assert_eq!(second.event(shown).await, found("running", None));
    let marked = second
        .event(|event| tasks(event).filter(|it| it[0]["taskId"] == "sh_1"))
        .await;
    assert_eq!(marked[0]["awaited"], true);

    second.push(
        "shell.exited",
        json!({"id": "sh_1", "exit": 0, "status": "exited"}),
    );
    assert_eq!(second.event(shown).await, found("completed", Some(0)));
    second.until_beside(false).await;
}

/// So the run that comes next is stored after it, not before.
#[tokio::test]
async fn what_was_found_running_can_be_read_once_the_thread_is_loaded() {
    let mut second = Second::open().await;
    // Nothing is asked of OpenCode after this list, as its rules are written.
    second.server.world().jobs =
        vec![json!({"kind": "codemode", "id": "job_1", "sessionID": SESSION, "status": "running"})];
    second.reopen().await;
    let mut found = Vec::new();
    while let Ok(event) = second.events.try_recv() {
        found.extend(tasks(event.unwrap()));
    }
    assert_eq!(found.last().unwrap()[0]["taskId"], "job_1");
}

/// `pendingScriptDiscovery`: nobody knows yet that nothing runs.
#[tokio::test]
async fn a_thread_whose_scripts_could_not_be_listed_counts_as_at_work() {
    let mut second = Second::open().await;
    second.server.world().deaf = 2;
    second.server.world().jobs =
        vec![json!({"kind": "codemode", "id": "job_1", "sessionID": SESSION, "status": "running"})];
    second.reopen().await;
    assert!(second.works_beside().await);
    let said = second
        .event(|event| match event {
            AdapterEvent::ThreadUpdated {
                thread,
                pending_background_work: Some(true),
                session_scoped: true,
                ..
            } => Some(serde_json::to_value(&thread).unwrap()),
            _ => None,
        })
        .await;
    assert_ne!(said["pendingBackgroundTasks"][0]["taskId"], "job_1");

    // One that reports meanwhile is over, whatever a later list says.
    let ended = json!({"source": "codemode", "jobID": "job_1", "state": "completed"});
    second.reported("inbox_1", ended);
    let read = json!({"sessionID": SESSION, "inboxID": "inbox_1"});
    second.push("session.inbox.delivered", read);
    second.load().await;
    second.until_beside(false).await;
}

#[tokio::test]
async fn stop_asks_again_for_scripts_that_could_not_be_listed() {
    let mut second = Second::open().await;
    second.server.world().deaf = 2;
    second.server.world().jobs =
        vec![json!({"kind": "codemode", "id": "job_1", "sessionID": SESSION, "status": "running"})];
    second.reopen().await;
    let turn = running(&mut second).await;
    second.stop(turn, true).await;
    assert_eq!(second.requests("/api/experimental/job/job_1/cancel"), 1);
}

#[tokio::test]
async fn a_subagents_question_outlasts_the_turn_that_called_it() {
    let mut second = Second::open().await;
    running(&mut second).await;
    second.delegated("call_a", "ses_a");
    let asked = |id: &str| {
        json!({
            "sessionID": "ses_a", "id": id, "action": "shell",
            "resources": ["ls"], "save": [],
        })
    };
    let of_child = |kind: &str| (kind.to_owned(), json!({"sessionID": "ses_a"}));
    let (kind, data) = of_child("session.execution.started");
    second.push(&kind, data);
    second.push("permission.asked", asked("per_1"));
    let waiting = |event| match event {
        AdapterEvent::RuntimeRequestUpdated { request, .. } => Some(*request),
        _ => None,
    };
    let first = second.event(waiting).await;
    second.execution("session.execution.succeeded");
    let kept = second
        .event(|event| match event {
            AdapterEvent::TurnTerminal {
                retained_requests, ..
            } => Some(retained_requests),
            _ => None,
        })
        .await;
    assert_eq!(kept.unwrap(), std::slice::from_ref(&first.id));

    // What it asks later belongs to the same turn.
    second.push("permission.asked", asked("per_2"));
    let next = second.event(waiting).await;
    assert_eq!(next.provider_turn_id, first.provider_turn_id);
    assert_ne!(next.id, first.id);
}

#[tokio::test]
async fn an_image_is_shown_in_the_row_of_the_call_that_asked_for_it() {
    let mut second = Second::open().await;
    running(&mut second).await;
    let path = second.home.path().join("made");
    let saved = second.home.path().join("made.png");
    std::fs::write(&saved, b"not really").unwrap();
    let metadata = json!({"jobID": "job_1", "path": path, "model": "painter"});
    second.launched("experimental_image_generate", metadata);
    let rows = |event| match event {
        AdapterEvent::TurnItemUpdated { item, .. } => {
            let item = serde_json::to_value(&item).unwrap();
            (item["type"] == "dynamic_tool").then_some(item)
        }
        _ => None,
    };
    assert_eq!(second.event(rows).await["status"], "running");
    second.over().await;
    assert!(second.works_beside().await);

    let text = format!("Saved image: {} (10 bytes).", saved.display());
    let source = "experimental_image_generate";
    let metadata = json!({"source": source, "jobID": "job_1", "state": "completed"});
    let payload = json!({"text": text, "metadata": metadata});
    let item = json!({"type": "synthetic", "payload": payload});
    let data = json!({"sessionID": SESSION, "inboxID": "inbox_1", "item": item});
    second.push("session.inbox.enqueued", data);
    let last = second
        .event(|event| rows(event).filter(|it| it["status"] != "running"))
        .await;
    assert_eq!(last["status"], "completed");
    assert!(
        last["output"].to_string().contains("bm90IHJlYWxseQ=="),
        "{last}"
    );
    second.until_beside(false).await;
}

#[tokio::test]
async fn a_steer_lets_the_shell_before_it_go_on_beside_the_turn() {
    let mut second = Second::open().await;
    let turn = running(&mut second).await;
    let steer = |id: &str| {
        let mut steer = quick(&second, &turn);
        steer.message.message_id = serde_json::from_value(json!(id)).unwrap();
        steer
    };
    let (first, next) = (steer("one"), steer("two"));
    second.runtime.steer_turn(first).await.unwrap();
    assert_eq!(second.requests("/background"), 0);

    let of = json!({"sessionID": SESSION, "id": "call_1", "name": "shell"});
    second.push("session.tool.input.started", of);
    let input = json!({"command": "sleep 60"});
    let called = json!({"sessionID": SESSION, "id": "call_1", "input": input});
    second.push("session.tool.called", called);
    second
        .event(|event| match event {
            AdapterEvent::TurnItemUpdated { item, .. } => {
                let item = serde_json::to_value(&item).unwrap();
                (item["input"] == "sleep 60").then_some(())
            }
            _ => None,
        })
        .await;
    second.runtime.steer_turn(next).await.unwrap();
    second.until_requested("/background", 1).await;
}

#[tokio::test]
async fn a_thread_is_forgotten_only_when_it_rests() {
    let mut second = Second::open().await;
    running(&mut second).await;
    second.launched("shell", json!({"shellID": "sh_1"}));
    second.over().await;
    let unload = || second.runtime.unload_thread(&second.thread, false);
    unload().await.unwrap();
    assert!(second.works_beside().await);
    second.push("shell.exited", json!({"id": "sh_1", "exit": 0}));
    second.until_beside(false).await;
    let unload = || second.runtime.unload_thread(&second.thread, false);
    unload().await.unwrap();
    let turn = start_turn(&second.thread, 2, "two");
    second.runtime.start_turn(turn).await.unwrap_err();
}

#[tokio::test]
async fn a_run_that_begins_is_told_the_state_the_session_is_in() {
    let mut second = Second::open().await;
    let state = |second: &Second| second.runtime.shown_session().status;
    let before = state(&second);
    running(&mut second).await;
    assert_ne!(state(&second), before);
    second.over().await;
    second.ended().await;
    assert_eq!(state(&second), before);
}
