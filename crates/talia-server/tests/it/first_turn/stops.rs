//! Stop, pressed while a turn has only just begun and a message waits behind it.

use super::*;

/// How far the first turn of a session has got when the second message and Stop
/// are sent.
#[derive(Clone, Copy, PartialEq)]
enum Reached {
    Sent,
    Running,
    Tool,
}

async fn stop_behind_a_queued_message(reached: Reached) {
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
    let run = path.send("first", "wait for me").await;
    if reached == Reached::Running {
        watch
            .until(&mut path.client, "the running turn", |items| {
                Watch::run_status(items, &run).as_deref() == Some("running")
            })
            .await;
    }
    path.send_as("queued", "wait for me too", "queue_after_active")
        .await;
    if reached == Reached::Tool {
        watch
            .until(&mut path.client, "the running tool", |items| {
                items.iter().any(|item| {
                    let payload = &item["event"]["payload"];
                    payload["type"] == "command_execution" && payload["status"] == "running"
                })
            })
            .await;
    }
    path.dispatch(json!({"type": "thread.stop", "commandId": "command-stop", "threadId": THREAD}))
        .await;
    let end = watch.ended(&mut path.client, &run).await;
    assert_eq!(end, "interrupted", "{}", path.trouble());
    drop(path);
    server.stop().await;
    assert_eq!(processes_in(home.path()), Vec::<String>::new());
}

#[tokio::test]
async fn an_early_stop_behind_a_queued_message_ends_the_turn() {
    stop_behind_a_queued_message(Reached::Sent).await;
}

#[tokio::test]
async fn a_stop_behind_a_queued_message_ends_a_running_turn() {
    stop_behind_a_queued_message(Reached::Running).await;
}

#[tokio::test]
async fn a_stop_behind_a_queued_message_ends_a_turn_at_work() {
    stop_behind_a_queued_message(Reached::Tool).await;
}

/// Whoever stops early and writes again at once, several times over, is
/// answered in the end. Until the agent has a prompt it keeps no transcript, so
/// most of these turns begin in a new session.
#[tokio::test]
async fn early_stops_one_after_the_other_never_refuse_the_next_message() {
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
    let points = [Reached::Running, Reached::Sent, Reached::Running];
    for (round, reached) in points.iter().cycle().take(9).enumerate() {
        let run = path.send(&format!("early-{round}"), "wait for me").await;
        if *reached == Reached::Running {
            watch
                .until(&mut path.client, "the running turn", |items| {
                    Watch::run_status(items, &run).as_deref() == Some("running")
                })
                .await;
        }
        path.dispatch(json!({
            "type": "run.interrupt", "commandId": format!("command-stop-{round}"),
            "threadId": THREAD, "runId": run,
        }))
        .await;
        let end = watch.ended(&mut path.client, &run).await;
        assert!(
            ["interrupted", "cancelled"].contains(&end.as_str()),
            "round {round}: {end}\n{}",
            path.trouble()
        );
    }
    let last = path.send("last", "hello").await;
    let end = watch.ended(&mut path.client, &last).await;
    assert_eq!(end, "completed", "{}", path.trouble());
    drop(path);
    server.stop().await;
    assert_eq!(processes_in(home.path()), Vec::<String>::new());
}
