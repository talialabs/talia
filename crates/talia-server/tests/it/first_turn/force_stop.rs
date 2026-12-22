//! The way out when Claude answers nothing any more.

use talia_contracts_rpc::OrchestrationForceStopThreadRpc as ForceStop;

use super::delegated::said;
use super::*;

#[tokio::test]
async fn an_agent_that_hangs_is_force_stopped() {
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
    let run = path.send("first", "Please stop listening").await;
    watch
        .until(&mut path.client, "the text before it", |items| {
            said(items) == ["Not listening."]
        })
        .await;
    let left = |home: &Home| {
        let all = processes_in(home.path());
        all.iter().filter(|line| line.contains("sleep 600")).count()
    };
    assert_eq!(left(&home), 1, "{:?}", processes_in(home.path()));
    let queued = path.send_as("queued", "Then this", "queue_after_active");
    let queued = queued.await;

    let stopped = json!({"threadId": THREAD, "runId": run});
    let stopped = path.client.call::<ForceStop>(stopped).await;
    let stopped = json!(stopped.expect("an answer"));
    assert_eq!(
        stopped,
        json!({"outcome": "released", "sharedWithThreadIds": []})
    );
    assert_eq!(left(&home), 0, "{:?}", processes_in(home.path()));
    let end = watch.ended(&mut path.client, &run).await;
    assert_eq!(end, "interrupted", "{}", path.trouble());
    let end = watch.ended(&mut path.client, &queued).await;
    assert_eq!(end, "completed", "{}", path.trouble());
    let after = path.send("after", "Are you there?").await;
    let end = watch.ended(&mut path.client, &after).await;
    assert_eq!(end, "completed", "{}", path.trouble());
    let said = said(&watch.items);
    assert_eq!(
        said[1..],
        ["You said: Then this", "You said: Are you there?"]
    );
    drop(path);
    server.stop().await;
    assert_eq!(processes_in(home.path()), Vec::<String>::new());
}
