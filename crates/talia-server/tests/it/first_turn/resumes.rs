//! A turn that runs into the usage limit, and the server going on by itself
//! when the limit resets, also after it was stopped in between.

use std::time::Duration;

use serde_json::{Value, json};

use super::{LONGEST_WAIT, Steps, Stored, THREAD, Watch, use_fake_claude};
use crate::client::Client;
use crate::server::{Home, Server};

const GOES_ON: &str = "You said: Continue where you left off.";

/// The run a limit stopped and when it resets, as the thread's error says.
fn limit_of(home: &Home) -> (String, String) {
    let stored = Stored::read(home);
    let failure = stored
        .events
        .iter()
        .rev()
        .find(|(_, payload)| payload["failure"]["class"] == "usage_limit")
        .map(|(_, payload)| payload.clone())
        .expect("the error of the limit");
    let text = |value: &Value| value.as_str().expect("a text").to_owned();
    (
        text(&failure["runId"]),
        text(&failure["failure"]["resetAt"]),
    )
}

fn thread_row(home: &Home) -> Value {
    let stored = Stored::read(home);
    stored
        .events
        .iter()
        .rev()
        .find(|(kind, payload)| kind.starts_with("thread.") && payload["id"] == THREAD)
        .map(|(_, payload)| payload.clone())
        .expect("the thread")
}

fn went_on(home: &Home) -> bool {
    let stored = Stored::read(home);
    stored
        .events
        .iter()
        .any(|(_, payload)| payload["text"] == GOES_ON)
}

async fn until(path: &Steps<'_>, what: &str, done: impl Fn() -> bool) {
    let wait = async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let waited = tokio::time::timeout(LONGEST_WAIT, wait).await;
    assert!(waited.is_ok(), "no {what}:\n{}", path.trouble());
}

/// A turn that hits a limit resetting in `seconds`, and the user's asking to go
/// on by itself then, as the web app sends it.
async fn hit_and_ask(path: &mut Steps<'_>, seconds: u64) {
    path.create_project_and_thread().await;
    let mut watch = Watch::open(path.home, &mut path.client).await;
    let text = format!("hit the limit for {seconds} seconds");
    let run = path.send("first", &text).await;
    assert_eq!(watch.ended(&mut path.client, &run).await, "failed");
    let (run, reset_at) = limit_of(path.home);
    path.dispatch(json!({
        "type": "thread.metadata.update", "commandId": "command-resume", "threadId": THREAD,
        "limitRecovery": {"runId": run, "resetAt": reset_at, "autoResume": true},
    }))
    .await;
    let recovery = &thread_row(path.home)["limitRecovery"];
    assert_eq!(recovery["autoResume"], json!(true), "{}", path.trouble());
}

#[tokio::test]
async fn a_thread_goes_on_by_itself_when_its_limit_resets() {
    let home = Home::new();
    use_fake_claude(&home);
    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    hit_and_ask(&mut path, 3).await;
    assert!(!went_on(&home), "{}", path.trouble());
    until(&path, "continuation", || went_on(&home)).await;
    let stored = Stored::read(&home);
    assert_eq!(stored.refused, [], "{}", path.trouble());
    let sent = stored.events.iter().filter(|(kind, payload)| {
        kind == "run.created" && payload["usageLimitContinuationOfRunId"].is_string()
    });
    assert_eq!(sent.count(), 1, "{}", path.trouble());
}

#[tokio::test]
async fn a_server_that_starts_again_goes_on_where_the_limit_stopped() {
    let home = Home::new();
    use_fake_claude(&home);
    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    hit_and_ask(&mut path, 6).await;
    drop(path);
    server.stop().await;
    assert!(!went_on(&home));
    // The limit resets while no server runs.
    tokio::time::sleep(Duration::from_secs(6)).await;

    let server = Server::start(&home).await;
    let path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    until(&path, "continuation", || went_on(&home)).await;
    assert_eq!(Stored::read(&home).refused, [], "{}", path.trouble());
}
