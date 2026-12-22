use serde_json::json;

use super::*;

fn item(value: Value) -> ThreadItem {
    serde_json::from_value(value).unwrap()
}

fn turn_item(id: &str, ordinal: i64, kind: &str, more: Value) -> Value {
    let mut item = json!({"id": id, "type": kind, "runId": "run", "nodeId": "node",
        "ordinal": ordinal, "status": "completed"});
    for (key, value) in more.as_object().unwrap() {
        item[key] = value.clone();
    }
    item
}

fn event(sequence: i64, kind: &str, payload: Value) -> ThreadItem {
    item(
        json!({"kind": "event", "sequence": sequence, "event": {"type": kind, "payload": payload}}),
    )
}

fn row(item: &Value) -> Value {
    json!({"position": 0, "visibility": "local", "sourceThreadId": "t", "sourceItemId": item["id"],
        "item": item})
}

fn snapshot(items: &[Value], run: &str, more: Value) -> ThreadItem {
    let mut snapshot = json!({"snapshotSequence": 10, "projection": {
        "runs": [{"id": "run", "status": run, "startedAt": "2026-12-21T10:00:00.000Z"}],
        "turnItems": items, "visibleTurnItems": items.iter().map(row).collect::<Vec<_>>(),
    }});
    for (key, value) in more.as_object().unwrap() {
        snapshot[key] = value.clone();
    }
    item(json!({"kind": "snapshot", "snapshot": snapshot}))
}

fn ids(fold: &ThreadFold) -> Vec<String> {
    fold.view()
        .items
        .iter()
        .map(|item| item.id.clone())
        .collect()
}

fn delta(sequence: i64, offset: usize, chunk: &str, done: bool) -> ThreadItem {
    let mut delta = json!({"kind": "text-delta", "sequence": sequence, "target": "message",
        "id": "message", "mirrorItemId": "answer", "offset": offset, "chunk": chunk});
    if done {
        delta["done"] = json!(true);
    }
    item(delta)
}

#[test]
fn text_grows_by_utf16_offsets_and_a_gap_asks_for_a_snapshot() {
    let answer = turn_item(
        "answer",
        2,
        "assistant_message",
        json!({"text": "Hi 👋", "streaming": true, "status": "running"}),
    );
    let mut fold = ThreadFold::new("t");
    fold.apply(snapshot(&[answer], "running", json!({})))
        .unwrap();
    let before = fold.view();
    assert_eq!(fold.apply(delta(11, 5, " you", false)), Ok(true));
    assert_eq!(fold.apply(delta(11, 5, " you", false)), Ok(false), "seen");
    assert_eq!(fold.apply(delta(12, 9, "!", true)), Ok(true));
    let after = fold.view();
    let text = |view: &ThreadView| match &view.items[0].kind {
        Kind::Assistant { text, streaming } => (text.clone(), *streaming),
        other => panic!("{other:?}"),
    };
    assert_eq!(text(&after), ("Hi 👋 you!".to_owned(), false));
    assert_eq!(
        text(&before),
        ("Hi 👋".to_owned(), true),
        "a view never changes"
    );
    assert_eq!(fold.apply(delta(13, 9, "!", false)), Err(Gap));
}

#[test]
fn items_are_in_order_and_unchanged_ones_stay_the_same() {
    let question = turn_item("question", 1, "user_message", json!({"text": "Do it"}));
    let answer = turn_item("answer", 5, "assistant_message", json!({"text": "Done"}));
    let mut fold = ThreadFold::new("t");
    fold.apply(snapshot(&[question, answer], "running", json!({})))
        .unwrap();
    let before = fold.view();
    let tool = json!({"input": "ls", "output": "a\nb", "exitCode": 0});
    let tool = turn_item("tool", 3, "command_execution", tool);
    fold.apply(event(11, "turn-item.updated", tool)).unwrap();
    assert_eq!(ids(&fold), ["question", "tool", "answer"]);
    let after = fold.view();
    assert!(Arc::ptr_eq(&before.items[0], &after.items[0]));
    assert!(Arc::ptr_eq(&before.items[1], &after.items[2]));
    let checkpoint = turn_item("checkpoint", 9, "checkpoint", json!({}));
    fold.apply(event(12, "turn-item.updated", checkpoint))
        .unwrap();
    assert_eq!(ids(&fold).len(), 3, "it has no row");
}

#[test]
fn a_queued_message_shows_when_its_run_starts() {
    let queued = json!({"text": "Later", "inputIntent": "queued_turn"});
    let queued = turn_item("queued", 1, "user_message", queued);
    let mut fold = ThreadFold::new("t");
    fold.apply(snapshot(&[], "queued", json!({}))).unwrap();
    fold.apply(event(11, "turn-item.updated", queued)).unwrap();
    assert!(ids(&fold).is_empty());
    let run = json!({"id": "run", "status": "running", "startedAt": "2026-12-21T10:00:00.000Z"});
    fold.apply(event(12, "run.updated", run)).unwrap();
    assert_eq!(ids(&fold), ["queued"]);
    let run = json!({"id": "run", "status": "rolled_back"});
    fold.apply(event(13, "run.updated", run)).unwrap();
    assert!(ids(&fold).is_empty());
}

#[test]
fn older_rows_go_before_the_window_once() {
    let answer = turn_item("answer", 20, "assistant_message", json!({"text": "New"}));
    let more = json!({"historyCursor": "c1", "hasMoreHistory": true});
    let mut fold = ThreadFold::new("t");
    fold.apply(snapshot(&[answer], "completed", more)).unwrap();
    assert_eq!(fold.view().older, Older::More);

    // The page this row is on is not loaded.
    let old = turn_item("old", 3, "assistant_message", json!({"text": "Old"}));
    assert_eq!(
        fold.apply(event(11, "turn-item.updated", old.clone())),
        Ok(false)
    );

    assert_eq!(fold.load_older().as_deref(), Some("c1"));
    assert_eq!(fold.load_older(), None, "it is under way");
    let page = |cursor: Option<&str>| -> HistoryPage {
        serde_json::from_value(json!({"snapshotSequence": 10, "items": [row(&old)],
            "nextCursor": cursor, "hasMoreHistory": cursor.is_some()}))
        .unwrap()
    };
    assert!(fold.add_older("c1", page(None)));
    assert!(!fold.add_older("c1", page(None)));
    assert_eq!(ids(&fold), ["old", "answer"]);
    assert_eq!(fold.view().older, Older::None);
}

/// What the contract's types write is what [`crate::wire`] reads.
#[test]
fn a_recorded_item_of_the_contract_is_read() {
    let item = json!({"id": "turn-item:1", "threadId": "thread:1", "runId": "run:1",
        "nodeId": "node:1", "providerThreadId": null, "providerTurnId": null,
        "nativeItemRef": null, "parentItemId": null, "ordinal": 4, "status": "running",
        "title": null, "startedAt": "2026-12-21T10:00:00.000Z", "completedAt": null,
        "updatedAt": "2026-12-21T10:00:00.000Z", "type": "command_execution",
        "input": "cargo test"});
    let typed: talia_contracts_rpc::OrchestrationV2TurnItemCommandExecution =
        serde_json::from_value(item).unwrap();
    let entry = Entry::new(
        serde_json::from_value(serde_json::to_value(typed).unwrap()).unwrap(),
        true,
    );
    let item = entry.item.unwrap();
    assert_eq!(item.status, Status::Running);
    let Kind::Tool(tool) = &item.kind else {
        panic!("{item:?}");
    };
    assert_eq!(
        (tool.title.as_str(), tool.subject.as_str()),
        ("Ran command", "cargo test")
    );
}
