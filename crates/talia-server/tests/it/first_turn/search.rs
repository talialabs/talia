//! Finding what a turn left, across threads and inside the thread.

use serde_json::json;
use talia_contracts_rpc::{
    OrchestrationSearchThreadRpc, OrchestrationSearchThreadStreamRpc, OrchestrationSearchThreadsRpc,
};

use super::{Steps, Stored, THREAD, Watch, use_fake_claude};
use crate::client::Client;
use crate::server::{Home, Server};

#[tokio::test]
async fn what_a_turn_left_is_found() {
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
    let hello = path.send("hello", "Hello there").await;
    let end = watch.ended(&mut path.client, &hello).await;
    assert_eq!(end, "completed", "{}", path.trouble());

    let found = path
        .client
        .call::<OrchestrationSearchThreadsRpc>(json!({"query": "you said"}))
        .await
        .unwrap_or_else(|| panic!("{}\n{}", path.client.report, path.trouble()));
    let found = serde_json::to_value(&found).expect("JSON");
    assert_eq!(found["matches"][0]["threadId"], THREAD, "{found}");
    assert_eq!(found["matches"][0]["source"], "assistant", "{found}");

    let find = json!({"threadId": THREAD, "query": "hello"});
    let (_, first) = path
        .client
        .open::<OrchestrationSearchThreadStreamRpc>(find.clone())
        .await
        .unwrap_or_else(|| panic!("{}\n{}", path.client.report, path.trouble()));
    assert_eq!(first.first().and_then(|frame| frame.complete), Some(false));
    let counted = path
        .client
        .call::<OrchestrationSearchThreadRpc>(find.clone())
        .await
        .unwrap_or_else(|| panic!("{}\n{}", path.client.report, path.trouble()));
    // The prompt, and the reply that repeats it.
    assert_eq!(counted.total_matches, 2, "{}", path.trouble());
    // What was counted is answered at once, whichever of the two asked.
    let (_, again) = path
        .client
        .open::<OrchestrationSearchThreadStreamRpc>(find)
        .await
        .unwrap_or_else(|| panic!("{}\n{}", path.client.report, path.trouble()));
    let again: Vec<_> = { again.iter() }
        .map(|frame| (frame.complete, frame.total_matches))
        .collect();
    assert_eq!(again, [(None, 2)], "{}", path.trouble());

    let log = server.log.clone();
    drop(path);
    server.stop().await;
    let problems = Stored::read(&home).problems(&log.text());
    assert_eq!(problems, Vec::<String>::new(), "{}", log.text());
}
