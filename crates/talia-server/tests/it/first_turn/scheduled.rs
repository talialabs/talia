//! A scheduled task through the whole server: its time comes, the thread
//! answers, and after a restart the run that was missed happens once.

use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use talia_contracts_rpc::{ScheduledTasksRunNowRpc, ScheduledTasksUpsertRpc};
use talia_prims::DateTimeUtc;
use talia_store::rusqlite::Connection;

use super::delegated::records;
use super::worktree::{make_repository, nested_repositories};
use super::{PROJECT, Steps, Stored, THREAD, Watch, use_fake_claude};
use crate::client::Client;
use crate::server::{Home, Server};

const HOURLY: &str = "scheduled-task:hourly";
const SOON: &str = "scheduled-task:soon";

impl Steps<'_> {
    async fn save_task(&mut self, name: &str, schedule: Value) {
        let saved = self
            .client
            .call::<ScheduledTasksUpsertRpc>(json!({
                "commandId": name, "title": name, "prompt": format!("Report {name}"),
                "enabled": true, "schedule": schedule,
                "projectId": PROJECT, "threadId": THREAD,
                "workspaceStrategy": {"type": "root"},
                "modelSelection": {"instanceId": "claudeAgent", "model": "claude-sonnet-4-6"},
                "runtimeMode": "full-access", "interactionMode": "default",
            }))
            .await;
        assert!(
            saved.is_some(),
            "{}\n{}",
            self.client.report,
            self.trouble()
        );
    }

    /// The list once it satisfies `done`.
    async fn tasks(&mut self, what: &str, done: impl Fn(&[Value]) -> bool) -> Vec<Value> {
        let id = self
            .client
            .request("scheduledTasks.subscribe", json!({}))
            .await;
        let wait = async {
            loop {
                let message = self.client.next(&id).await;
                let lists = message["values"].as_array();
                let lists = lists.unwrap_or_else(|| panic!("the list ended: {message}"));
                for list in lists {
                    let tasks = list["tasks"].as_array().expect("tasks");
                    if done(tasks) {
                        return tasks.clone();
                    }
                }
            }
        };
        let tasks = tokio::time::timeout(super::LONGEST_WAIT, wait).await;
        tasks.unwrap_or_else(|_| panic!("no {what}:\n{}", self.trouble()))
    }
}

/// The runs a task's prompts started, and their message ids.
fn runs_of(home: &Home, task: &str) -> Vec<(String, String)> {
    let prefix = format!("scheduled-task-message:{task}:");
    let stored = Stored::read(home);
    let created = stored
        .events
        .iter()
        .filter(|(kind, _)| kind == "run.created");
    created
        .filter_map(|(_, run)| {
            let message = run["userMessageId"].as_str()?;
            let id = run["id"].as_str()?;
            message
                .starts_with(&prefix)
                .then(|| (id.to_owned(), message.to_owned()))
        })
        .collect()
}

/// Waits for the run of a task's prompt and for its end.
async fn answered(path: &mut Steps<'_>, watch: &mut Watch<'_>, task: &str) -> String {
    let prefix = format!("scheduled-task-message:{task}:");
    let started = |items: &[Value]| {
        items.iter().find_map(|item| {
            let event = &item["event"];
            let message = event["payload"]["userMessageId"].as_str()?;
            (event["type"] == "run.created" && message.starts_with(&prefix))
                .then(|| event["payload"]["id"].as_str().expect("an id").to_owned())
        })
    };
    watch
        .until(&mut path.client, &format!("run of {task}"), |items| {
            started(items).is_some()
        })
        .await;
    let run = started(&watch.items).expect("a run");
    watch.ended(&mut path.client, &run).await
}

#[tokio::test]
async fn a_task_runs_when_due_and_once_after_a_restart() {
    let home = Home::new();
    use_fake_claude(&home);
    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    path.create_project_and_thread().await;
    let mut watch = Watch::open(&home, &mut path.client).await;

    let now = SystemTime::now().duration_since(UNIX_EPOCH).expect("now");
    let soon = i64::try_from(now.as_millis()).expect("millis") + 1_500;
    let soon = DateTimeUtc::from_millis(soon).expect("a time").format_iso();
    path.save_task("hourly", json!({"type": "interval", "everyMs": 3_600_000}))
        .await;
    path.save_task("soon", json!({"type": "once", "runAt": soon}))
        .await;

    let end = answered(&mut path, &mut watch, SOON).await;
    assert_eq!(end, "completed", "{}", path.trouble());
    // A one-time task whose turn completed is spent.
    path.tasks("removal of the one-time task", |tasks| {
        tasks.len() == 1 && tasks[0]["id"] == HOURLY
    })
    .await;
    assert_eq!(runs_of(&home, SOON).len(), 1, "{}", path.trouble());
    assert_eq!(runs_of(&home, HOURLY), [], "{}", path.trouble());

    let first = server.log.clone();
    drop(watch);
    drop(path);
    server.stop().await;

    // The hourly time passes while the server is off.
    let database = Connection::open(home.state_dir().join("statev2.sqlite")).expect("the database");
    let changed = database
        .execute(
            "UPDATE scheduled_tasks SET next_run_at = '2020-01-01T00:00:00.000Z' WHERE task_id = ?",
            [HOURLY],
        )
        .expect("an update");
    assert_eq!(changed, 1);
    drop(database);

    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    let mut watch = Watch::open(&home, &mut path.client).await;
    let end = answered(&mut path, &mut watch, HOURLY).await;
    assert_eq!(end, "completed", "{}", path.trouble());
    let tasks = path
        .tasks("end of the hourly run", |tasks| {
            tasks[0]["runCount"] == 1 && tasks[0].get("lastRunInProgress").is_none()
        })
        .await;
    assert_eq!(tasks[0]["lastRunStatus"], "succeeded", "{}", tasks[0]);
    // Once: the next run is an hour from now.
    let next = tasks[0]["nextRunAt"].as_str().expect("a next run");
    assert!(next > soon.as_str(), "{next}");
    assert_eq!(runs_of(&home, HOURLY).len(), 1, "{}", path.trouble());
    assert_eq!(runs_of(&home, SOON).len(), 1, "{}", path.trouble());

    path.dispatch(json!({
        "type": "thread.delete", "commandId": "command-delete", "threadId": THREAD,
    }))
    .await;
    path.tasks("cleanup of the deleted thread's task", |tasks| {
        tasks.is_empty()
    })
    .await;

    let second = server.log.clone();
    drop(watch);
    drop(path);
    server.stop().await;
    let log = format!("{}\n{}", first.text(), second.text());
    let mut problems = Stored::read(&home).problems(&log);
    // Deleting a thread queues work of other features too: previews are not
    // built, and the purge of the content waits.
    problems
        .retain(|line| !line.contains("preview.cleanup") && !line.contains("thread-content.purge"));
    assert_eq!(problems, Vec::<String>::new(), "{log}");
}

/// Nobody is there to choose repositories for a scheduled run, so it takes all
/// of them, also more than a worktree takes by default.
#[tokio::test]
async fn a_scheduled_run_in_a_new_worktree_takes_every_repository() {
    let home = Home::new();
    use_fake_claude(&home);
    make_repository(&home);
    nested_repositories(&home, 9);
    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    path.create_project().await;
    let saved = path
        .client
        .call::<ScheduledTasksUpsertRpc>(json!({
            "commandId": "nightly", "title": "nightly", "prompt": "Report",
            "enabled": true, "schedule": {"type": "interval", "everyMs": 3_600_000},
            "projectId": PROJECT,
            "workspaceStrategy": {"type": "worktree", "baseRef": "main"},
            "modelSelection": {"instanceId": "claudeAgent", "model": "claude-sonnet-4-6"},
            "runtimeMode": "full-access", "interactionMode": "default",
        }))
        .await;
    assert!(saved.is_some(), "{}", path.trouble());
    let started = path
        .client
        .call::<ScheduledTasksRunNowRpc>(json!({"id": "scheduled-task:nightly"}))
        .await;
    assert!(started.is_some(), "{}", path.trouble());

    // The thread it launched, once its run has ended.
    let begun = Instant::now();
    let folder = loop {
        let stored = Stored::read(&home);
        let runs = records(&stored, &["run.created", "run.updated"]);
        if let Some(run) = runs.iter().find(|run| run["status"] == "completed") {
            let mut threads = stored.events.iter().rev().map(|(_, payload)| payload);
            let thread =
                threads.find(|it| it["id"] == run["threadId"] && !it["worktreePath"].is_null());
            let thread = thread.expect("a thread in a worktree");
            break thread["worktreePath"].as_str().expect("a path").to_owned();
        }
        assert!(begun.elapsed() < super::LONGEST_WAIT, "{}", path.trouble());
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert!(Path::new(&folder).join("r9/.git").is_file(), "{folder}");

    drop(path);
    server.stop().await;
}
