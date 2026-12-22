//! A turn that runs into the usage limit, and the server going on by itself
//! when the limit resets, also after it was stopped in between.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use talia_prims::DateTimeUtc;

use super::{LONGEST_WAIT, PROJECT, Steps, Stored, THREAD, Watch, use_fake_claude};
use crate::client::Client;
use crate::server::{Home, Server};

const GOES_ON: &str = "You said: Continue where you left off.";

/// The run a limit stopped and when it resets, as the thread's error says.
pub(super) fn limit_of(home: &Home) -> (String, String) {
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

pub(super) async fn until(path: &Steps<'_>, what: &str, done: impl Fn() -> bool) {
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

/// A thread beside the first one, told to say `text`.
pub(super) async fn another(path: &mut Steps<'_>, thread: &str, text: &str) {
    path.dispatch(json!({
        "type": "thread.create", "createdBy": "user", "creationSource": "web",
        "commandId": format!("create-{thread}"), "threadId": thread, "projectId": PROJECT,
        "title": thread,
        "modelSelection": {"instanceId": "claudeAgent", "model": "claude-sonnet-4-6"},
        "runtimeMode": "full-access", "interactionMode": "default",
        "branch": null, "worktreePath": null,
    }))
    .await;
    say(path, thread, "first", text).await;
}

async fn say(path: &mut Steps<'_>, thread: &str, name: &str, text: &str) {
    path.dispatch(json!({
        "type": "message.dispatch", "createdBy": "user", "creationSource": "web",
        "commandId": format!("send-{thread}-{name}"), "threadId": thread,
        "messageId": format!("{thread}-{name}"), "text": text, "attachments": [],
        "dispatchMode": {"type": "start_immediately"},
    }))
    .await;
}

/// How many continuations the server sent in the thread.
fn continued(home: &Home, thread: &str) -> usize {
    let stored = Stored::read(home);
    let sent = stored.events.iter().filter(|(kind, payload)| {
        kind == "run.created"
            && payload["threadId"] == thread
            && payload["usageLimitContinuationOfRunId"].is_string()
    });
    sent.count()
}

fn failed(home: &Home) -> usize {
    let stored = Stored::read(home);
    let failures = stored
        .events
        .iter()
        .filter(|(_, payload)| payload["failure"]["class"] == "usage_limit");
    failures.count()
}

/// What `talia import` leaves of a server that goes on running: its threads,
/// listed as shared, with a limit they wait for or one they only stopped at.
/// That server continues them itself, so this one must not.
#[tokio::test]
async fn an_imported_thread_waits_for_the_user_and_not_for_the_reset() {
    let home = Home::new();
    use_fake_claude(&home);
    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    // The first is recorded as waiting, the second only stopped.
    hit_and_ask(&mut path, 8).await;
    another(&mut path, "unarmed", "hit the limit for 8 seconds").await;
    until(&path, "both limits", || failed(&home) >= 2).await;
    drop(path);
    server.stop().await;

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("a time");
    let now = i64::try_from(now.as_millis()).expect("a time");
    let now = DateTimeUtc::from_millis(now).expect("a time").format_iso();
    let imported = json!({
        "source": home.path().join("elsewhere"), "importedAt": now,
        "threads": [THREAD, "unarmed"], "nativeSessions": [], "folders": [],
    });
    let state = home.state_dir();
    std::fs::write(
        state.join("imported.json"),
        talia_json::stringify(&imported),
    )
    .expect("the file");
    let settings = std::fs::read_to_string(state.join("settings.json")).expect("the settings");
    let mut settings = talia_json::parse(&settings).expect("the settings");
    settings["autoResumeLimitedThreads"] = json!(true);
    std::fs::write(
        state.join("settings.json"),
        talia_json::stringify(&settings),
    )
    .expect("the settings");
    // Both limits reset while no server runs.
    tokio::time::sleep(Duration::from_secs(8)).await;

    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    // A thread of this server's own goes on, so the server has looked.
    another(&mut path, "own", "hit the limit for 2 seconds").await;
    until(&path, "continuation", || continued(&home, "own") == 1).await;
    assert_eq!(continued(&home, THREAD), 0, "{}", path.trouble());
    assert_eq!(continued(&home, "unarmed"), 0, "{}", path.trouble());

    // To go on with an imported thread here, the user sends a message; from
    // then on its limits are this server's.
    say(&mut path, "unarmed", "again", "hit the limit for 2 seconds").await;
    until(&path, "continuation", || continued(&home, "unarmed") == 1).await;
    assert_eq!(continued(&home, THREAD), 0, "{}", path.trouble());
}
