use serde_json::json;

use super::*;
use crate::requests::{Decision, File, Reply};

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
    let mut snapshot = json!({"kind": "snapshot", "snapshotSequence": 10, "projection": {
        "runs": [{"id": "run", "status": run, "startedAt": "2026-12-21T10:00:00.000Z"}],
        "turnItems": items, "visibleTurnItems": items.iter().map(row).collect::<Vec<_>>(),
    }});
    for (key, value) in more.as_object().unwrap() {
        snapshot[key] = value.clone();
    }
    item(snapshot)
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
fn a_thread_says_itself_that_it_was_put_away_and_brought_back() {
    let mut fold = ThreadFold::new("t");
    fold.apply(snapshot(&[], "completed", json!({}))).unwrap();
    assert!(!fold.view().put_away);
    for (sequence, kind, away) in [
        (11, "thread.archived", true),
        (12, "thread.unarchived", false),
        (13, "thread.settled", false),
        (14, "thread.deleted", true),
    ] {
        let payload = json!({"id": "t", "activeProviderThreadId": null});
        let event = json!({"type": kind, "payload": payload});
        let said = json!({"kind": "event", "sequence": sequence, "event": event});
        fold.apply(item(said)).unwrap();
        assert_eq!(fold.view().put_away, away, "{kind}");
    }
    // Read whole, its record says so.
    let mut whole = json!({"kind": "snapshot", "snapshotSequence": 20, "projection": {
        "runs": [], "turnItems": [], "visibleTurnItems": [], "thread": {"id": "t"}}});
    fold.apply(item(whole.clone())).unwrap();
    assert!(!fold.view().put_away);
    whole["projection"]["thread"]["archivedAt"] = json!("2026-12-21T10:00:00.000Z");
    fold.apply(item(whole)).unwrap();
    assert!(fold.view().put_away);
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
    assert!(fold.apply(delta(13, 9, "!", false)).is_err());
}

#[test]
fn an_answers_pictures_have_the_sizes_the_server_says() {
    let answer = json!({"text": "![a](charts/a%20b.png)", "mediaSizes": {
        "charts/a b.png": {"width": 640, "height": 400},
        "charts/odd.png": {"width": "wide", "height": 0},
    }});
    let answer = turn_item("answer", 1, "assistant_message", answer);
    let plain = turn_item("plain", 2, "assistant_message", json!({"text": "Done"}));
    let mut fold = ThreadFold::new("t");
    fold.apply(snapshot(&[answer, plain], "completed", json!({})))
        .unwrap();
    let view = fold.view();
    let size = |item, source| view.picture_size(item, source);
    assert_eq!(size("answer", "charts/a%20b.png"), Some((640, 400)));
    assert_eq!(size("answer", "charts/odd.png"), None);
    assert_eq!(size("plain", "charts/a%20b.png"), None);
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
fn a_message_queued_behind_a_checkpoint_does_not_wait() {
    let time = |second: u8| format!("2026-12-21T10:00:0{second}.000Z");
    let first = json!({"id": "run", "status": "completed", "startedAt": time(1),
        "completedAt": time(2)});
    let next = |requested: u8, held: bool| {
        json!({"id": "next", "status": "queued", "userMessageId": "m",
            "requestedAt": time(requested), "queueHeld": held})
    };
    let said = json!({"id": "m", "role": "user", "text": "Later", "attachments": []});
    let words = json!({"text": "Later", "inputIntent": "queued_turn", "runId": "next"});
    let mut fold = ThreadFold::new("t");
    fold.apply(snapshot(&[], "completed", json!({}))).unwrap();
    fold.apply(event(11, "run.updated", first)).unwrap();
    fold.apply(event(12, "message.updated", said)).unwrap();
    fold.apply(event(13, "run.created", next(3, false)))
        .unwrap();
    let item = turn_item("queued", 2, "user_message", words);
    fold.apply(event(14, "turn-item.updated", item)).unwrap();
    assert!(fold.view().queued.is_empty(), "{:?}", fold.view().queued);
    assert_eq!(ids(&fold), ["queued"]);

    // One that Stop holds, and one asked for while the turn still ran, wait.
    for (sequence, waits) in [(15, next(3, true)), (16, next(1, false))] {
        fold.apply(event(sequence, "run.updated", waits)).unwrap();
        assert_eq!(fold.view().queued.len(), 1);
        assert!(ids(&fold).is_empty());
    }
}

/// A message that was sent to a turn before that was ready goes into it once the agent is at it. It
/// only waits where the user held it, and where that turn is over.
#[test]
fn a_message_that_came_before_its_turn_says_when_it_goes_there() {
    let to = |status: &str| {
        json!({"id": "run", "status": status, "activeAttemptId": "attempt",
            "startedAt": "2026-12-21T10:00:00.000Z"})
    };
    let next = |held: bool, joins: Value| {
        json!({"id": "next", "status": "queued", "userMessageId": "m", "queueHeld": held,
            "requestedAt": "2026-12-21T10:00:01.000Z", "steerWhenReadyRunId": joins})
    };
    let turn = |status: &str| json!({"id": "turn", "ordinal": 1, "runAttemptId": "attempt", "status": status});
    let said = json!({"id": "m", "role": "user", "text": "And this", "attachments": []});
    let mut fold = ThreadFold::new("t");
    fold.apply(snapshot(&[], "preparing", json!({}))).unwrap();
    fold.apply(event(11, "message.updated", said)).unwrap();
    let steps = [
        ("run.created", next(false, json!("run")), Some(Joins::Later)),
        ("run.updated", to("starting"), Some(Joins::Later)),
        ("run.updated", to("running"), Some(Joins::Later)),
        ("provider-turn.updated", turn("pending"), Some(Joins::Later)),
        ("provider-turn.updated", turn("running"), Some(Joins::Now)),
        ("run.updated", next(true, json!("run")), None),
        ("run.updated", next(false, json!("another")), None),
        ("run.updated", next(false, Value::Null), None),
        ("run.updated", next(false, json!("run")), Some(Joins::Now)),
        ("provider-turn.updated", turn("completed"), None),
        ("run.updated", to("waiting"), None),
        ("run.updated", to("completed"), None),
    ];
    for (at, (kind, payload, joins)) in steps.into_iter().enumerate() {
        let sequence = 12 + i64::try_from(at).unwrap();
        fold.apply(event(sequence, kind, payload)).unwrap();
        let view = fold.view();
        let [one] = &*view.queued else {
            panic!("step {at}: {:?}", view.queued);
        };
        assert_eq!(one.joins, joins, "step {at}");
    }
}

/// The queue leaves it out and it has no row yet: whoever sent it keeps showing it.
#[test]
fn a_run_that_is_about_to_start_names_its_message() {
    let time = |second: u8| format!("2026-12-21T10:00:0{second}.000Z");
    let first = json!({"id": "run", "status": "completed", "startedAt": time(1),
        "completedAt": time(2)});
    let next = |status: &str, requested: u8| {
        json!({"id": "next", "status": status, "userMessageId": "m",
            "requestedAt": time(requested)})
    };
    let mut fold = ThreadFold::new("t");
    fold.apply(snapshot(&[], "completed", json!({}))).unwrap();
    fold.apply(event(11, "run.updated", first)).unwrap();
    fold.apply(event(12, "run.created", next("queued", 3)))
        .unwrap();
    assert_eq!(fold.view().rewind.starting_messages, ["m"]);
    let steps = [
        (13, next("preparing", 3), true),
        (14, next("starting", 3), true),
        (15, next("running", 3), false),
        // Asked for while the turn before still ran: it waits, and the queue has it.
        (16, next("queued", 1), false),
    ];
    for (sequence, run, named) in steps {
        fold.apply(event(sequence, "run.updated", run)).unwrap();
        assert_eq!(!fold.view().rewind.starting_messages.is_empty(), named);
    }
}

fn fold_why(why: &str) -> Unloaded {
    Unloaded {
        why: why.to_owned(),
        again: true,
    }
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
    // What failed says why, also while it is asked for again and after the connection was gone.
    let why = || fold_why("The server did not answer in time.");
    fold.older_failed(why());
    assert_eq!(fold.view().older_why.as_deref(), Some(&why()));
    assert_eq!(fold.load_older().as_deref(), Some("c1"));
    assert_eq!(fold.view().older, Older::Loading);
    assert_eq!(fold.view().older_why.as_deref(), Some(&why()));
    assert!(fold.older_lost());
    assert!(!fold.older_lost());
    assert_eq!(fold.view().older, Older::More);
    assert_eq!(fold.view().older_why.as_deref(), Some(&why()));
    assert_eq!(fold.load_older().as_deref(), Some("c1"));
    let page = |cursor: Option<&str>| -> HistoryPage {
        serde_json::from_value(json!({"snapshotSequence": 10, "items": [row(&old)],
            "nextCursor": cursor, "hasMoreHistory": cursor.is_some()}))
        .unwrap()
    };
    assert!(fold.add_older("c1", page(None)));
    assert!(!fold.add_older("c1", page(None)));
    assert_eq!(ids(&fold), ["old", "answer"]);
    assert_eq!(fold.view().older, Older::None);
    assert_eq!(fold.view().older_why, None);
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

fn approval(id: &str, ordinal: i64, what: &str, more: Value) -> Value {
    let mut item = turn_item(
        id,
        ordinal,
        "approval_request",
        json!({"requestId": "ask", "requestKind": what, "prompt": "rm -r data", "status": "pending"}),
    );
    for (key, value) in more.as_object().unwrap() {
        item[key] = value.clone();
    }
    item
}

fn request(status: &str, more: Value) -> Value {
    let mut request = json!({"id": "ask", "kind": "command", "status": status,
        "createdAt": "2026-12-21T10:00:12.000Z",
        "responseCapability": {"type": "live", "supportsFeedback": true}});
    for (key, value) in more.as_object().unwrap() {
        request[key] = value.clone();
    }
    request
}

fn waiting(fold: &ThreadFold) -> (bool, Reply, Option<Decision>) {
    let view = fold.view();
    let approval = view.items.iter().find_map(|item| match &item.kind {
        Kind::Approval(approval) => Some(approval.clone()),
        _ => None,
    });
    let waiting = approval.expect("an approval").waiting;
    (waiting.pending, waiting.reply, waiting.decision)
}

#[test]
fn what_an_approval_asks_to_run_is_kept_whole() {
    for bytes in [30_000, 200_000] {
        let command = format!("{}\nrm -rf build", "x".repeat(bytes));
        let mut fold = ThreadFold::new("t1");
        let asked = approval("asked", 1, "command", json!({"prompt": command}));
        fold.apply(snapshot(&[asked], "running", json!({})))
            .expect("applied");
        let view = fold.view();
        let kept = view.items.iter().find_map(|item| match &item.kind {
            Kind::Approval(approval) => Some(approval.prompt.clone()),
            _ => None,
        });
        assert_eq!(kept, Some(command), "{bytes}");
    }
}

#[test]
fn an_approval_follows_its_request() {
    let mut fold = ThreadFold::new("t");
    let asked = approval("a", 1, "command", json!({}));
    let more = json!({});
    fold.apply(snapshot(&[asked], "waiting", more)).unwrap();
    // Without the request nothing can be answered.
    assert_eq!(waiting(&fold), (false, Reply::Live, None));
    let pending = event(11, "runtime-request.updated", request("pending", json!({})));
    assert!(fold.apply(pending).unwrap());
    assert_eq!(waiting(&fold), (true, Reply::LiveFeedback, None));
    let before = fold.view();

    // Answered on another device.
    let done = request("resolved", json!({"decision": "decline"}));
    fold.apply(event(12, "runtime-request.updated", done))
        .unwrap();
    assert_eq!(
        waiting(&fold),
        (false, Reply::LiveFeedback, Some(Decision::Decline))
    );
    assert!(!Arc::ptr_eq(&before.items[0], &fold.view().items[0]));
}

#[test]
fn an_approval_of_a_change_lists_its_files() {
    let native = json!({"providerTurnId": "turn", "nativeItemRef": {"driver": "claudeAgent", "nativeId": "n"}});
    let change = |id: &str, ordinal: i64, more: Value| {
        let mut item = turn_item(id, ordinal, "file_change", more);
        for (key, value) in native.as_object().unwrap() {
            item[key] = value.clone();
        }
        item
    };
    let one = change(
        "c",
        1,
        json!({"fileName": "src/a.rs", "additions": 3, "deletions": 1, "operation": "update"}),
    );
    let mut asked = approval("a", 2, "file-change", native.clone());
    asked["prompt"] = json!("Edit two files");
    let mut fold = ThreadFold::new("t");
    let requests = json!({"projection": {"runs": [], "turnItems": [one, asked],
        "visibleTurnItems": [row(&one), row(&asked)],
        "runtimeRequests": [request("pending", json!({"kind": "file-change"}))]}});
    fold.apply(snapshot(&[], "waiting", requests)).unwrap();
    let files = |fold: &ThreadFold| {
        let view = fold.view();
        let approval = view.items.iter().find_map(|item| match &item.kind {
            Kind::Approval(approval) => Some(approval.clone()),
            _ => None,
        });
        let approval = approval.expect("an approval");
        let file = |file: &File| (file.path.clone(), file.added, file.operation.clone());
        approval.files.iter().map(file).collect::<Vec<_>>()
    };
    assert_eq!(
        files(&fold),
        [("src/a.rs".to_owned(), Some(3), "update".to_owned())]
    );

    // Another change of the same call comes after the approval.
    let two = change(
        "d",
        3,
        json!({"changes": [{"path": "b", "operation": "add"}, {"path": "c"}]}),
    );
    fold.apply(event(11, "turn-item.updated", two)).unwrap();
    let paths: Vec<String> = files(&fold).into_iter().map(|file| file.0).collect();
    assert_eq!(paths, ["src/a.rs", "b", "c"]);
}

#[test]
fn a_question_has_what_was_answered() {
    let asked = turn_item(
        "q",
        1,
        "user_input_request",
        json!({"requestId": "ask", "responseMode": "message",
            "questions": [{"id": "one", "header": "H", "question": "Which station?",
                "options": [{"label": "Fog", "description": "", "value": "fog-1"}]}],
            "questionAnswer": {"requestId": "ask", "answers": {"one": "fog-1"},
                "attachmentsByQuestionId": {}}}),
    );
    let mut fold = ThreadFold::new("t");
    fold.apply(snapshot(&[asked], "completed", json!({})))
        .unwrap();
    let view = fold.view();
    let Kind::Question(asked) = &view.items[0].kind else {
        panic!("{:?}", view.items);
    };
    assert!(asked.message);
    assert_eq!(
        asked.given,
        [("Which station?".to_owned(), "Fog".to_owned())]
    );
}

#[test]
fn an_open_row_asks_for_what_the_server_left_out() {
    let command = turn_item(
        "c",
        1,
        "command_execution",
        json!({"input": "ls", "outputOmitted": true}),
    );
    let call = turn_item(
        "d",
        2,
        "dynamic_tool",
        json!({"toolName": "list", "input": {"truncated": true, "summary": "…"}, "status": "running"}),
    );
    let read = turn_item(
        "r",
        3,
        "dynamic_tool",
        json!({"toolName": "read", "input": {"path": "a"}}),
    );
    let mut fold = ThreadFold::new("t");
    fold.apply(snapshot(&[command, call, read], "running", json!({})))
        .unwrap();
    let of = |id: &str| {
        let what = fold.fetchable(id).expect("a tool");
        (what.command, what.omitted, what.revision == "live")
    };
    assert_eq!(of("c"), (true, true, false));
    assert_eq!(of("d"), (false, true, true));
    // The lines it read are only in a whole answer.
    assert_eq!(of("r"), (false, true, false));
    assert!(fold.fetchable("nothing").is_none());
}

#[test]
fn rows_that_the_server_sends_once_are_the_same_rows() {
    let rows = [
        turn_item("q", 1, "user_message", json!({"text": "Do it"})),
        turn_item("c", 2, "command_execution", json!({"input": "ls"})),
        turn_item("a", 3, "assistant_message", json!({"text": "Done."})),
    ];
    let waits = turn_item(
        "w",
        4,
        "user_message",
        json!({"text": "And then", "inputIntent": "queued_turn"}),
    );
    let row = |item: &Value| {
        json!({"position": 0, "visibility": "local", "sourceThreadId": "t",
            "sourceItemId": item["id"], "item": item})
    };
    let shown = |turn_items: Vec<Value>, omits: bool| {
        let mut fold = ThreadFold::new("t");
        let item = json!({"kind": "snapshot", "snapshotSequence": 1,
            "turnItemsOmitLocalVisible": omits, "projection": {
                "runs": [{"id": "run", "status": "completed"}], "turnItems": turn_items,
                "visibleTurnItems": rows.iter().map(row).collect::<Vec<_>>()}});
        fold.apply(serde_json::from_value(item).unwrap()).unwrap();
        fold.view()
    };
    let all = shown(rows.iter().chain([&waits]).cloned().collect(), false);
    // Only what is not among the rows.
    let once = shown(vec![waits.clone()], true);
    assert!(all.items.len() >= 3, "{:?}", all.items);
    assert_eq!(all.items, once.items);
    assert_eq!(all.queued.len(), once.queued.len());
}

#[test]
fn a_thought_that_was_written_out_stays_whole_and_its_row_asks_for_the_rest() {
    let whole = "**Plan**\n\nFirst the boats,\nthen the nets.";
    let ended = |before: &str, sent: &str| {
        let more = json!({"text": before, "streaming": true, "status": "running"});
        let mut fold = ThreadFold::new("t");
        let thinks = turn_item("r", 1, "reasoning", more);
        fold.apply(snapshot(&[thinks], "running", json!({})))
            .unwrap();
        let more = json!({"text": sent, "textOmitted": true, "streaming": false});
        let event = json!({"kind": "event", "sequence": 1_000_000, "event": {
            "type": "turn-item.updated", "payload": turn_item("r", 1, "reasoning", more)}});
        fold.apply(serde_json::from_value(event).unwrap()).unwrap();
        assert!(fold.fetchable("r").unwrap().omitted);
        let view = fold.view();
        let Kind::Reasoning {
            text,
            streaming,
            cut,
        } = &view.items[0].kind
        else {
            panic!("{:?}", view.items);
        };
        assert!(!streaming);
        // What stayed whole lacks nothing.
        assert_eq!(*cut, text == sent);
        text.clone()
    };
    assert_eq!(ended(whole, "**Plan**\nFirst the boats, th…"), whole);
    // It was corrected at its end, or less of it had come.
    assert_eq!(ended(whole, "First the nets…"), "First the nets…");
    assert_eq!(ended("**Pl", "**Plan**\nFirst…"), "**Plan**\nFirst…");
}

/// As a page of the short form has it, and as one of a server that does not know that form.
#[test]
fn a_thought_of_an_earlier_page_asks_for_its_rest_where_that_was_left_out() {
    for omitted in [true, false] {
        let answer = turn_item("answer", 20, "assistant_message", json!({"text": "New"}));
        let more = json!({"historyCursor": "c1", "hasMoreHistory": true});
        let mut fold = ThreadFold::new("t");
        fold.apply(snapshot(&[answer], "completed", more)).unwrap();
        let mut more = json!({"text": "First the boats…"});
        if omitted {
            more["textOmitted"] = json!(true);
        }
        let thought = turn_item("thought", 3, "reasoning", more);
        let page = json!({"snapshotSequence": 10, "items": [row(&thought)],
            "nextCursor": null, "hasMoreHistory": false});
        assert_eq!(fold.load_older().as_deref(), Some("c1"));
        assert!(fold.add_older("c1", serde_json::from_value(page).unwrap()));
        assert_eq!(fold.fetchable("thought").unwrap().omitted, omitted);
        let view = fold.view();
        let Kind::Reasoning { cut, .. } = &view.items[0].kind else {
            panic!("{:?}", view.items);
        };
        assert_eq!(*cut, omitted);
    }
}

#[test]
fn a_turn_that_a_notification_woke_counts_for_going_back() {
    let said = |id: &str, run: &str, ordinal: i64| {
        let more = json!({"runId": run, "text": "Do it", "inputIntent": "turn_start"});
        turn_item(id, ordinal, "user_message", more)
    };
    let woke = turn_item(
        "woke",
        2,
        "notification",
        json!({"runId": "r2", "summary": "Done"}),
    );
    // A reply that was taken back counts for nothing.
    let gone = json!({"runId": "r2", "text": "", "status": "cancelled"});
    let gone = turn_item("gone", 2, "assistant_message", gone);
    for (between, target) in [(woke, 2), (gone, 1)] {
        let items = [said("ask", "r1", 1), between, said("again", "r3", 3)];
        let run = |n: u32| {
            json!({"id": format!("r{n}"), "status": "completed", "ordinal": n,
                "activeAttemptId": format!("a{n}")})
        };
        let turn = |n: u32| {
            json!({"id": format!("p{n}"), "providerThreadId": "agent",
                "runAttemptId": format!("a{n}"), "ordinal": n})
        };
        let mark = |n: u32| {
            json!({"id": format!("c{n}"), "scopeId": "scope", "runId": format!("r{n}"),
                "appRunOrdinal": n, "ordinalWithinScope": n, "status": "ready"})
        };
        let start =
            json!({"id": "c0", "scopeId": "scope", "ordinalWithinScope": 0, "status": "ready"});
        let projection = json!({
            "thread": {"id": "t", "activeProviderThreadId": "agent",
                "modelSelection": {"instanceId": "claudeAgent"}},
            "runs": [run(1), run(2), run(3)],
            "turnItems": items,
            "visibleTurnItems": items.iter().map(row).collect::<Vec<_>>(),
            "providerThreads": [{"id": "agent", "providerSessionId": "s",
                "providerInstanceId": "claudeAgent", "updatedAt": "x"}],
            "providerTurns": [turn(1), turn(2), turn(3)],
            "checkpoints": [start, mark(1), mark(2), mark(3)],
        });
        let mut fold = ThreadFold::new("t");
        fold.apply(snapshot(
            &[],
            "completed",
            json!({"projection": projection}),
        ))
        .unwrap();
        let facts = fold.view().rewind;
        assert_eq!(facts.targets.get("again"), Some(&target));
        assert_eq!(facts.targets.get("ask"), Some(&0));
        assert_eq!(facts.sequence, 10);
    }
}

#[test]
fn a_card_and_a_kind_of_tomorrow_have_a_row_and_a_failed_card_keeps_the_thread_readable() {
    let kinds = [
        (
            "secret_request",
            json!({"secretStatus": "pending", "status": "waiting"}),
        ),
        (
            "link_request",
            json!({"linkStatus": "failed", "failure": "No answer there."}),
        ),
        (
            "handoff_request",
            json!({"handoffStatus": "accepted", "failure": "Gone."}),
        ),
        ("feedback_request", json!({"preview": {}})),
        ("something_of_tomorrow", json!({"status": "waiting"})),
        ("checkpoint", json!({"files": []})),
    ];
    let items: Vec<Value> = { kinds.iter().zip(1..) }
        .map(|((kind, more), ordinal)| turn_item(kind, ordinal, kind, more.clone()))
        .collect();
    let mut fold = ThreadFold::new("t");
    fold.apply(snapshot(&items, "running", json!({}))).unwrap();
    let view = fold.view();
    let shown: Vec<(String, bool)> = { view.items.iter() }
        .map(|item| (item.id.clone(), item.kind == Kind::Unshown))
        .collect();
    // A secret, a link and a handoff have cards of their own.
    let cards = ["secret_request", "link_request", "handoff_request"];
    let expected = kinds
        .iter()
        .take(5)
        .map(|(kind, _)| ((*kind).to_owned(), !cards.contains(kind)));
    assert_eq!(shown, expected.collect::<Vec<_>>());
    assert!(matches!(view.items[0].kind, Kind::Secret(_)));
}

/// What the conversation shows of a turn that was asked to compact by itself.
fn idle_turn(why: &str, run: &str, compaction: Option<(&str, Value)>) -> Vec<String> {
    let command = json!({"text": "/compact", "idleCompaction": why});
    let mut items = vec![turn_item("command", 1, "user_message", command)];
    if let Some((status, mut more)) = compaction {
        more["status"] = json!(status);
        items.push(turn_item("compaction", 2, "compaction", more));
    }
    let mut fold = ThreadFold::new("t");
    fold.apply(snapshot(&items, run, json!({}))).unwrap();
    let said = |item: &Arc<Item>| match &item.kind {
        Kind::Compaction { words, ahead, .. } if *ahead => format!("{words} (ahead)"),
        Kind::Compaction { words, .. } => words.clone(),
        other => format!("{other:?}"),
    };
    fold.view().items.iter().map(said).collect()
}

#[test]
fn a_compaction_nobody_typed_is_named_for_why_it_was_made() {
    let sizes = || json!({"beforeTokenCount": 212_000, "afterTokenCount": 24_000});
    let counts = " 212K \u{2192} 24K tokens";
    assert_eq!(
        idle_turn("onReturn", "completed", Some(("completed", sizes()))),
        [format!("Context compacted before sending{counts}")]
    );
    assert_eq!(
        idle_turn(
            "beforeCacheExpires",
            "completed",
            Some(("completed", sizes()))
        ),
        [format!("Auto-compacted before cache expiry{counts}")]
    );
    // Before the server has a row of its own, the request itself stands for it.
    assert_eq!(
        idle_turn("onReturn", "running", None),
        ["Compacting\u{2026}"]
    );
    assert_eq!(
        idle_turn("beforeCacheExpires", "running", None),
        ["Compacting before the cache expires\u{2026} (ahead)"]
    );
    assert_eq!(
        idle_turn("onReturn", "failed", None),
        ["Context compaction failed"]
    );
}

#[test]
fn a_later_word_of_a_turn_keeps_what_it_said_about_the_context() {
    let mut fold = ThreadFold::new("t");
    fold.apply(snapshot(&[], "running", json!({}))).unwrap();
    let usage = json!({"usedTokens": 250_000, "maxTokens": 1_000_000,
        "updatedAt": "2026-12-21T10:00:00.000Z"});
    let turn = |more: Value| {
        let mut turn = json!({"id": "turn", "ordinal": 1});
        for (key, value) in more.as_object().unwrap() {
            turn[key] = value.clone();
        }
        turn
    };
    let mut send = |sequence, more| {
        fold.apply(event(sequence, "provider-turn.updated", turn(more)))
            .unwrap();
        fold.context().map(|context| context.used_tokens)
    };
    assert_eq!(send(11, json!({"tokenUsage": usage})), Some(250_000));
    assert_eq!(
        send(12, json!({"completedAt": "2026-12-21T10:01:00.000Z"})),
        Some(250_000)
    );
    // OpenCode compacted after its last step: the size before is no longer true.
    let finished = json!({"completedAt": "2026-12-21T10:01:00.000Z", "turnTokenUsage": {},
        "nativeTurnRef": {"driver": "opencode"}});
    assert_eq!(send(13, finished), None);
}

#[test]
fn a_run_in_which_a_stop_was_asked_for_says_so() {
    let ask = turn_item("ask", 1, "user_message", json!({"text": "Watch the horn"}));
    let stop = turn_item("stop", 2, "run_interrupt_request", json!({}));
    let mut fold = ThreadFold::new("t");
    let items = std::slice::from_ref(&ask);
    fold.apply(snapshot(items, "completed", json!({}))).unwrap();
    assert!(!fold.view().runs[0].stop_asked);
    fold.apply(snapshot(&[ask, stop], "completed", json!({})))
        .unwrap();
    assert!(fold.view().runs[0].stop_asked);
}

/// The made-up threads of `tests/upstream/limit_rows.mjs`, with what upstream's own rules leave
/// out of each.
#[test]
fn a_usage_limit_is_said_once_as_upstreams_own_rules_say() {
    let cases: Value = serde_json::from_str(include_str!(
        "../../tests/upstream/expected/limit_rows.json"
    ))
    .unwrap();
    let cases = cases.as_array().unwrap();
    assert!(cases.len() > 15);
    for case in cases {
        let projection = &case["projection"];
        let mut fold = ThreadFold::new("t");
        fold.apply(item(json!({"kind": "snapshot", "snapshotSequence": 10,
            "projection": projection})))
            .unwrap();
        let all = projection["turnItems"].as_array().unwrap();
        let hidden = case["hidden"].as_array().unwrap();
        let shown: Vec<_> = all
            .iter()
            .filter(|one| !hidden.contains(&one["id"]))
            .map(|one| one["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids(&fold), shown, "{}", case["name"]);
    }
}

#[test]
fn a_workspaces_preparation_has_no_row_and_keeps_what_it_says_of_its_run() {
    let user = turn_item("u", 1, "user_message", json!({"text": "Water the beds."}));
    let preparation = |status: &str| {
        let more = json!({"input": "Preparing workspace", "status": status});
        turn_item("p", 2, "command_execution", more)
    };
    let cancelled = |id: &str, kind: &str| turn_item(id, 3, kind, json!({"status": "cancelled"}));
    let failure = |status: &str| {
        let failure = json!({"code": "workspace_preparation_failed", "message": "No room."});
        let more = json!({"status": status, "failure": failure});
        turn_item("x", 5, "error", more)
    };
    let thread = |status: &str, items: &[Value]| {
        let mut fold = ThreadFold::new("thread");
        let run = json!({"id": "run", "status": status,
            "workspacePreparation": {"type": "worktree"}});
        let items_of = json!({"kind": "snapshot", "snapshotSequence": 10, "projection": {
            "runs": [run], "turnItems": items,
            "visibleTurnItems": items.iter().map(row).collect::<Vec<_>>(),
        }});
        fold.apply(item(items_of)).unwrap();
        fold
    };

    // Stopped while it prepared: nothing of that is a row or says that the turn was stopped, and
    // the preparation can still be started again.
    let stopped = [
        user.clone(),
        preparation("interrupted"),
        cancelled("q", "run_interrupt_request"),
        cancelled("s", "run_interrupt_result"),
        failure("cancelled"),
    ];
    let fold = thread("interrupted", &stopped);
    assert_eq!(ids(&fold), ["u"]);
    let run = &fold.view().runs[0];
    assert!(run.retry_preparation && !run.stop_asked);

    // A failure stays, with its Retry.
    let fold = thread(
        "failed",
        &[user.clone(), preparation("failed"), failure("failed")],
    );
    assert_eq!(ids(&fold), ["u", "x"]);
    assert!(fold.view().runs[0].retry_preparation);

    // As it goes on and ends while the thread is open.
    let mut fold = thread("preparing", &[user, preparation("running")]);
    assert_eq!(ids(&fold), ["u"]);
    fold.apply(event(11, "turn-item.updated", preparation("completed")))
        .unwrap();
    assert_eq!(ids(&fold), ["u"]);
}

#[test]
fn resume_is_offered_where_upstream_offers_it() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../../tests/upstream/expected/resume.json")).unwrap();
    for case in &cases {
        let mut projection = case["projection"].clone();
        let items = projection["turnItems"].as_array().unwrap().clone();
        projection["visibleTurnItems"] = items.iter().map(row).collect();
        let mut fold = ThreadFold::new("t");
        fold.apply(item(json!({"kind": "snapshot", "snapshotSequence": 10,
            "projection": projection})))
            .unwrap();
        let offered = fold.view().continuation.map_or(
            Value::Null,
            |continuation| json!({"run": continuation.run, "held": continuation.held}),
        );
        assert_eq!(offered, case["resume"], "{}", case["name"]);
    }
}

#[test]
fn a_context_handoff_says_where_it_came_from_and_where_it_went() {
    let ran = |id: &str, ordinal: i64, instance: &str, model: &str| {
        json!({"id": id, "ordinal": ordinal, "status": "completed", "providerInstanceId": instance,
            "modelSelection": {"instanceId": instance, "model": model}})
    };
    let written = turn_item(
        "written",
        1,
        "handoff",
        json!({"fromProviderInstanceIds": ["claudeAgent"], "toProviderInstanceId": "codex",
            "fromModelSelections": [{"instanceId": "claudeAgent", "model": "claude-haiku-4-5"}],
            "toModel": "gpt-5.4-mini"}),
    );
    // An older item names the agents only: the runs tell their models.
    let bare = turn_item(
        "bare",
        2,
        "handoff",
        json!({"fromProviderInstanceIds": ["claudeAgent", "grok"], "toProviderInstanceId": "codex",
            "status": "failed"}),
    );
    let items = [written, bare];
    let mut fold = ThreadFold::new("t");
    let all = json!({"runs": [
            ran("one", 1, "claudeAgent", "claude-sonnet-4-6"),
            ran("two", 2, "claudeAgent", "claude-opus-4-6"),
            ran("run", 3, "codex", "gpt-5.4"),
            // What ran after the handoff does not say what it came from.
            ran("later", 4, "claudeAgent", "claude-fable-5"),
        ],
        "turnItems": items, "visibleTurnItems": items.iter().map(row).collect::<Vec<_>>()});
    fold.apply(snapshot(&[], "completed", json!({ "projection": all })))
        .unwrap();
    let view = fold.view();
    let said: Vec<_> = (view.items.iter())
        .map(|item| {
            let Kind::ContextHandoff(line) = &item.kind else {
                panic!("not a handoff: {:?}", item.kind);
            };
            let end = |end: &crate::context_handoff::End| {
                let model = end.model.as_deref().unwrap_or("-");
                format!("{}:{model}", end.instance)
            };
            let from: Vec<_> = line.from.iter().map(end).collect();
            (from.join(", "), end(&line.to), item.status)
        })
        .collect();
    assert_eq!(
        said,
        [
            (
                "claudeAgent:claude-haiku-4-5".to_owned(),
                "codex:gpt-5.4-mini".to_owned(),
                Status::Done
            ),
            (
                "claudeAgent:claude-opus-4-6, grok:-".to_owned(),
                "codex:gpt-5.4".to_owned(),
                Status::Failed
            ),
        ]
    );
}

/// What the row of a subagent that has ended says, from the thread's record of it.
#[test]
fn an_ended_subagents_row_tells_what_it_came_to_until_it_is_started_again() {
    let shown = |status: &str, started: &str, source: Value| {
        let woke = turn_item(
            "woke",
            1,
            "notification",
            json!({"summary": "Done", "outcome": "failed", "source": source,
                "startedAt": "2026-12-21T10:05:00.000Z"}),
        );
        let record = |id: &str, title: &str| {
            json!({"id": id, "threadId": "t", "status": status, "childThreadId": "c",
                "origin": "app_owned", "driver": "claudeAgent", "title": title,
                "result": format!("{title}: no tide."), "startedAt": started})
        };
        let records = [record("s1", "First"), record("s2", "Second")];
        let mut fold = ThreadFold::new("t");
        let mut whole = snapshot(std::slice::from_ref(&woke), "completed", json!({}));
        if let ThreadItem::Snapshot(read) = &mut whole {
            read.projection.subagents = serde_json::from_value(json!(records)).unwrap();
        }
        fold.apply(whole).unwrap();
        let view = fold.view();
        let Kind::Wake(wake) = &view.items[0].kind else {
            panic!("no wake: {:?}", view.items);
        };
        wake.report.as_deref().map(|report| {
            let outcome = report.outcome.map(|outcome| outcome.label);
            (report.agent.title.clone(), report.detail(), outcome)
        })
    };
    let before = "2026-12-21T10:01:00.000Z";
    let subagent = json!({"kind": "subagent", "childThreadId": "c"});
    let first = ("First".to_owned(), Some("First: no tide.".to_owned()));
    assert_eq!(
        shown("completed", before, subagent.clone()),
        Some((first.0.clone(), first.1.clone(), Some("Failed")))
    );
    // It works again: then the row is that of one at work.
    let again = shown("running", "2026-12-21T10:09:00.000Z", subagent);
    assert_eq!(again.map(|(_, _, outcome)| outcome), Some(None));
    // Of several tasks in one conversation, the one that is told of.
    let task = json!({"kind": "delegated_task", "childThreadId": "c", "taskIds": ["s2"]});
    let told = shown("completed", before, task).map(|(title, ..)| title);
    assert_eq!(told.as_deref(), Some("Second"));
}

/// What refurnish's own code gives (`tests/upstream/account.mjs`).
#[test]
fn a_thread_can_be_handed_over_where_refurnish_says_so() {
    let text = include_str!("../../tests/upstream/expected/hands-over.json");
    let cases: Vec<(Value, bool)> = serde_json::from_str(text).unwrap();
    assert!(cases.len() > 500, "{}", cases.len());
    for (mut projection, can) in cases {
        let whole = projection.as_object_mut().unwrap();
        whole.insert("turnItems".into(), json!([]));
        whole.insert("visibleTurnItems".into(), json!([]));
        let snapshot = json!({"kind": "snapshot", "snapshotSequence": 1, "projection": projection});
        let mut fold = ThreadFold::new("lamp");
        fold.apply(serde_json::from_value(snapshot).unwrap())
            .unwrap();
        assert_eq!(fold.view().origins.hands_over, can, "{projection}");
    }
}

#[test]
fn the_servers_own_words_name_talia_and_a_persons_stay() {
    let theirs = "T3 Code restarted and stopped background work";
    let ours = "talia restarted and stopped background work";
    let items = [
        turn_item(
            "asked",
            1,
            "user_message",
            json!({"text": theirs, "inputIntent": "turn_start"}),
        ),
        turn_item("answer", 2, "assistant_message", json!({"text": theirs})),
        turn_item("woke", 3, "notification", json!({"summary": theirs})),
        turn_item(
            "broke",
            4,
            "error",
            json!({"status": "failed",
            "failure": {"message": "T3 Code could not read the OpenCode Go usage response."}}),
        ),
    ];
    let mut fold = ThreadFold::new("t");
    fold.apply(snapshot(&items, "completed", json!({})))
        .unwrap();
    let view = fold.view();
    let kind = |id: &str| {
        let found = view.items.iter().find(|item| &*item.id == id);
        &found.unwrap_or_else(|| panic!("{id} is not shown")).kind
    };
    assert!(matches!(kind("asked"), Kind::User { text, .. } if text == theirs));
    assert!(matches!(kind("answer"), Kind::Assistant { text, .. } if text == theirs));
    assert!(matches!(kind("woke"), Kind::Wake(wake) if wake.summary == ours));
    assert!(matches!(kind("broke"), Kind::Error(failure)
        if failure.detail == "talia could not read the OpenCode Go usage response."));
}

#[test]
fn a_lost_subagent_says_talia_by_its_item_and_by_its_record() {
    let theirs = "T3 Code lost its connection to OpenCode while this subagent ran, so its result \
                  is not shown.";
    let ours = theirs.replace("T3 Code", "talia");
    for (status, shown) in [("failed", ours.as_str()), ("completed", theirs)] {
        let item = turn_item(
            "child",
            1,
            "subagent",
            json!({"status": status, "subagentId": "s", "result": theirs}),
        );
        let record = json!({"id": "s", "status": status, "result": theirs});
        let mut whole = snapshot(&[item], "completed", json!({}));
        let ThreadItem::Snapshot(read) = &mut whole else {
            panic!("no snapshot");
        };
        read.projection.subagents = serde_json::from_value(json!([record])).unwrap();
        let mut fold = ThreadFold::new("t");
        fold.apply(whole).unwrap();
        // And when the record alone comes again.
        for again in [false, true] {
            if again {
                fold.apply(event(11, "subagent.updated", record.clone()))
                    .unwrap();
            }
            let view = fold.view();
            let Kind::Agent(agent) = &view.items[0].kind else {
                panic!("no subagent");
            };
            assert_eq!(agent.result, shown, "{status}");
            assert_eq!(view.subagents[0].result.as_deref(), Some(shown), "{status}");
        }
    }
}
