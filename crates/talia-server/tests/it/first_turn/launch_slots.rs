//! Tasks handed out while their account is at its limit wait for its reset
//! and do not fail, also in a server that has started again in between.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::delegated::runs_of;
use super::resumes::{another, limit_of, until};
use super::*;

const SECOND: &str = "thread-second";

fn child_threads(home: &Home) -> Vec<String> {
    let tasks = delegated::records(&Stored::read(home), &["subagent.updated"]);
    let child = |task: &Value| task["childThreadId"].as_str().map(str::to_owned);
    tasks.iter().filter_map(child).collect()
}

fn run_in(home: &Home, child: &str) -> Value {
    let mut runs = runs_of(&Stored::read(home), child);
    assert_eq!(runs.len(), 1, "{runs:?}");
    runs.remove(0)
}

/// Has another thread hand out `tasks`, which then wait.
async fn hand_out(path: &mut Steps<'_>, tasks: &str) -> Vec<String> {
    another(path, SECOND, &format!("hand out {tasks}")).await;
    let home = path.home;
    until(path, "handed out tasks", || {
        let runs = runs_of(&Stored::read(home), SECOND);
        runs.first().is_some_and(|run| run["status"] == "completed")
    })
    .await;
    let children = child_threads(home);
    assert_eq!(children.len(), tasks.split("; ").count());
    children
}

/// Waits until the child has answered, and not before the reset.
async fn answers_after(path: &Steps<'_>, child: &str, reset_at: &str) {
    until(path, "answer of a task that waited", || {
        run_in(path.home, child)["status"] == "completed"
    })
    .await;
    let run = run_in(path.home, child);
    let completed = run["completedAt"].as_str().expect("when it ended");
    assert!(completed > reset_at, "{run} is over before {reset_at}");
}

#[tokio::test]
async fn tasks_wait_until_the_limit_of_their_account_resets() {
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
    let run = path.send("first", "hit the limit for 8 seconds").await;
    assert_eq!(watch.ended(&mut path.client, &run).await, "failed");
    let (_, reset_at) = limit_of(&home);

    let children = hand_out(&mut path, "Apples; Pears; Plums").await;
    for child in &children {
        let run = run_in(&home, child);
        assert_eq!(run["status"], "starting", "{}", path.trouble());
    }
    // One that waits can be stopped, and the others go on waiting.
    let stopped = run_in(&home, &children[1]);
    path.dispatch(json!({
        "type": "run.interrupt", "commandId": "command-stop",
        "threadId": children[1], "runId": stopped["id"],
    }))
    .await;
    until(&path, "stopped task", || {
        let status = run_in(&home, &children[1])["status"].clone();
        status == "interrupted" || status == "cancelled"
    })
    .await;

    answers_after(&path, &children[0], &reset_at).await;
    answers_after(&path, &children[2], &reset_at).await;
    assert_ne!(run_in(&home, &children[1])["status"], "completed");
    drop(path);
    server.stop().await;
    assert_eq!(processes_in(home.path()), Vec::<String>::new());
}

/// What the account has left, as its check finds it after the restart.
fn spent_until(home: &Home, seconds: u64) {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let reset = now.expect("a time after 1970") + Duration::from_secs(seconds);
    let reset = i64::try_from(reset.as_secs() * 1000).expect("a time");
    let reset = talia_prims::DateTimeUtc::from_millis(reset).expect("a time");
    let usage = json!({"rate_limits_available": true, "rate_limits": {
        "five_hour": {"utilization": 100, "resets_at": reset.format_iso()},
    }});
    let folder = home.path().join(".claude");
    std::fs::create_dir_all(&folder).expect("a folder");
    std::fs::write(folder.join("usage.json"), talia_json::stringify(&usage)).expect("usage");
}

#[tokio::test]
async fn a_server_that_starts_at_a_limit_holds_tasks_back() {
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
    spent_until(&home, 14);
    let run = path.send("first", "hit the limit for 14 seconds").await;
    assert_eq!(watch.ended(&mut path.client, &run).await, "failed");
    let (_, reset_at) = limit_of(&home);
    drop(path);
    server.stop().await;

    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    let children = hand_out(&mut path, "Apples; Pears").await;
    for child in &children {
        answers_after(&path, child, &reset_at).await;
    }
}
