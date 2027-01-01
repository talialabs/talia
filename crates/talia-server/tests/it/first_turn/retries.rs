//! "Retry" of talia's app: the message of a failed run is sent again and says
//! which run it tries again (`retryOfRunId`), so that a client shows it once.

use talia_contracts_rpc::{OrchestrationSearchThreadRpc, OrchestrationSearchThreadsRpc};

use super::delegated::records;
use super::restarts::{all_done, steps, stored_until};
use super::*;

/// The user's messages of that kind of record: their words, and the run each tries again.
fn said(stored: &Stored, kind: &str) -> Vec<(String, Value)> {
    let mut said = records(stored, &[kind]);
    said.retain(|one| one["role"] == "user" || one["type"] == "user_message");
    let said = said.into_iter().map(|one| {
        let words = one["text"].as_str().expect("words").to_owned();
        (words, one["retryOfRunId"].clone())
    });
    said.collect()
}

/// The user's messages as a client that opens the thread gets them.
fn shown(watch: &Watch<'_>) -> Vec<Value> {
    let rows = { watch.items.iter() }.find_map(|item| find(item, "visibleTurnItems"));
    let rows = rows.and_then(Value::as_array).expect("the thread's rows");
    let items = rows.iter().map(|row| &row["item"]);
    let mine = items.filter(|item| item["type"] == "user_message");
    mine.map(|item| item["retryOfRunId"].clone()).collect()
}

/// How often find has the words in the thread, and which message a search leads to.
async fn found(path: &mut Steps<'_>, words: &str) -> (Value, Vec<Value>) {
    let find = json!({"threadId": THREAD, "query": words});
    let counted = path.client.call::<OrchestrationSearchThreadRpc>(find).await;
    let counted = counted.unwrap_or_else(|| panic!("{}\n{}", path.client.report, path.trouble()));
    let query = json!({"query": words});
    let searched = path
        .client
        .call::<OrchestrationSearchThreadsRpc>(query)
        .await;
    let searched = searched.unwrap_or_else(|| panic!("{}\n{}", path.client.report, path.trouble()));
    let counted = serde_json::to_value(&counted).expect("JSON");
    let searched = serde_json::to_value(&searched).expect("JSON");
    let matches = searched["matches"].as_array().cloned().unwrap_or_default();
    let led_to = matches.iter().map(|one| one["messageId"].clone()).collect();
    (counted["totalMatches"].clone(), led_to)
}

#[tokio::test]
async fn a_message_sent_again_says_which_run_it_tries_again() {
    const WORDS: &str = "break down";
    let home = Home::new();
    use_fake_claude(&home);
    let server = Server::start(&home).await;
    let mut path = steps(&home, &server).await;
    path.create_project_and_thread().await;
    let mut watch = Watch::open(&home, &mut path.client).await;

    let first = path.send("first", WORDS).await;
    let end = watch.ended(&mut path.client, &first).await;
    assert_eq!(end, "failed", "{}", path.trouble());
    stored_until(&mut path, &mut watch, "end of the first try", all_done).await;

    let again = json!({"text": WORDS, "attachments": [], "retryOfRunId": first});
    let again = path.send_message("again", again, "start_immediately").await;
    assert_ne!(again, first);
    let end = watch.ended(&mut path.client, &again).await;
    assert_eq!(end, "failed", "{}", path.trouble());
    let stored = stored_until(&mut path, &mut watch, "end of the second try", all_done).await;

    // Only the second one says so: the first has no such key.
    let both = [
        (WORDS.to_owned(), Value::Null),
        (WORDS.to_owned(), Value::from(first.clone())),
    ];
    assert_eq!(said(&stored, "message.updated"), both, "{}", path.trouble());
    assert_eq!(
        said(&stored, "turn-item.updated"),
        both,
        "{}",
        path.trouble()
    );
    let once = (json!(1), vec![json!("message-first")]);
    assert_eq!(found(&mut path, WORDS).await, once, "{}", path.trouble());
    drop(path);
    server.stop().await;

    // Another client gets it so too, after a restart.
    let server = Server::start(&home).await;
    let mut path = steps(&home, &server).await;
    let watch = Watch::open(&home, &mut path.client).await;
    assert_eq!(shown(&watch), [Value::Null, Value::from(first)]);
    assert_eq!(found(&mut path, WORDS).await, once, "{}", path.trouble());
    drop(path);
    server.stop().await;
}

/// A client hides a message that tries a run again. Edited while it waits, it
/// says something else, and has to be seen.
#[tokio::test]
async fn a_waiting_retry_with_new_words_is_a_message_of_its_own() {
    const WORDS: &str = "break down";
    let home = Home::new();
    use_fake_claude(&home);
    let server = Server::start(&home).await;
    let mut path = steps(&home, &server).await;
    path.create_project_and_thread().await;
    let mut watch = Watch::open(&home, &mut path.client).await;

    let first = path.send("first", WORDS).await;
    let end = watch.ended(&mut path.client, &first).await;
    assert_eq!(end, "failed", "{}", path.trouble());
    stored_until(&mut path, &mut watch, "end of the first try", all_done).await;

    let wait = path.send("wait", "Now wait").await;
    let again = json!({"text": WORDS, "attachments": [], "retryOfRunId": first});
    let again = path
        .send_message("again", again, "queue_after_active")
        .await;
    let now = path.send_as("now", "now", "queue_after_active").await;
    let is_working = |items: &[Value]| {
        items.iter().any(|item| {
            let payload = &item["event"]["payload"];
            payload["type"] == "command_execution" && payload["status"] == "running"
        })
    };
    watch
        .until(&mut path.client, "running tool", is_working)
        .await;
    let marks = |stored: &Stored, kind: &str| {
        let mut said = said(stored, kind);
        said.retain(|(_, run)| !run.is_null());
        said
    };
    let marked = [(WORDS.to_owned(), Value::from(first))];
    let stored = Stored::read(&home);
    assert_eq!(marks(&stored, "message.updated"), marked);

    let edit = |name: &str, text: &str| {
        json!({
            "type": "queued-run.edit", "commandId": format!("command-edit-{name}"),
            "threadId": THREAD, "runId": again, "text": text,
        })
    };
    // The same words are still the same message.
    path.dispatch(edit("same", WORDS)).await;
    let stored = Stored::read(&home);
    assert_eq!(marks(&stored, "message.updated"), marked);
    path.dispatch(edit("other", "better")).await;
    // This one ends what the turn waited for, and the retry gets its turn.
    path.dispatch(json!({
        "type": "queued-message.promote-to-steer", "commandId": "command-now-joins",
        "threadId": THREAD, "queuedRunId": now, "targetRunId": wait,
    }))
    .await;
    for run in [&wait, &again] {
        let end = watch.ended(&mut path.client, run).await;
        assert_eq!(end, "completed", "{}", path.trouble());
    }
    let stored = stored_until(&mut path, &mut watch, "end of the retry", all_done).await;
    for kind in ["message.updated", "turn-item.updated"] {
        let marked = marks(&stored, kind);
        assert!(marked.is_empty(), "{kind}: {marked:?}\n{}", path.trouble());
        let words = said(&stored, kind);
        let better = words.iter().filter(|(words, _)| words == "better");
        assert_eq!(better.count(), 1, "{kind}: {}", path.trouble());
    }
    drop(path);
    server.stop().await;
}
