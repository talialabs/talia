use serde_json::{Value, json};

use super::disk::{DISK, perform};
use super::*;
use crate::routes::{Found, MOST_FOUND};
use crate::store::GivenBy;
use crate::thread::{Ending, Kind, ThreadView};
use crate::wire::{ShellItem, ThreadItem};

fn raw(value: Value) -> Box<RawValue> {
    serde_json::value::to_raw_value(&value).unwrap()
}

fn session(id: &str, token: &str) -> Session {
    Session {
        origin: "http://127.0.0.1:1".into(),
        environment_id: id.into(),
        label: "A machine".into(),
        token: token.into(),
    }
}

/// A folder with one saved session.
fn saved() -> (tempfile::TempDir, Store, Session) {
    let folder = tempfile::tempdir().unwrap();
    let store = Store::new(folder.path().join("app"));
    let session = session("environment", "made-up token");
    store.save(&session).unwrap();
    (folder, store, session)
}

fn thread(id: &str, title: &str) -> Value {
    json!({"id": id, "projectId": "p", "title": title, "status": "idle",
        "createdAt": "2026-12-21T09:00:00.000Z"})
}

fn list_items() -> Vec<Value> {
    vec![
        json!({"kind": "snapshot", "snapshot": {"snapshotSequence": 5,
            "projects": [{"id": "p", "title": "A project"}],
            "threads": [thread("one", "First"), thread("two", "Second"), thread("old", "Old")]}}),
        json!({"kind": "thread.updated", "sequence": 6, "location": "active",
            "thread": thread("one", "Renamed")}),
        // Seen before: it changes nothing.
        json!({"kind": "thread.updated", "sequence": 6, "location": "active",
            "thread": thread("one", "Late")}),
        json!({"kind": "thread.removed", "sequence": 7, "location": "active",
            "threadId": "two"}),
        json!({"kind": "thread.updated", "sequence": 8, "location": "archive",
            "thread": thread("old", "Old")}),
        json!({"kind": "project.updated", "sequence": 9,
            "project": {"id": "p", "title": "Renamed project"}}),
    ]
}

fn titles(fold: &ShellFold) -> Vec<(String, String)> {
    let view = fold.view();
    let mut titles: Vec<_> = { view.threads.iter() }
        .map(|row| (row.title.clone(), row.project.clone()))
        .collect();
    titles.sort();
    titles
}

/// The list the copy would be written from, on the disk.
fn keep_list(place: &Place, items: &[Value]) {
    let mut copy = ListCopy::default();
    for item in items {
        copy.hear(&raw(item.clone()));
    }
    place.prepare();
    perform(place, copy.job().unwrap()).unwrap();
}

#[test]
fn the_kept_list_reads_as_the_live_one_and_goes_when_the_server_sends_all() {
    let (_folder, store, session) = saved();
    let place = Place::new(store, &session);
    let mut live = ShellFold::default();
    for item in list_items() {
        live.apply(serde_json::from_value::<ShellItem>(item).unwrap());
    }
    keep_list(&place, &list_items());
    let kept = list::read(&place).unwrap().fold;
    assert_eq!(titles(&kept), titles(&live));
    assert_eq!(
        titles(&kept),
        [("Renamed".to_owned(), "Renamed project".to_owned())]
    );
    assert!(kept.view().loaded);
    assert_eq!(kept.resume_after(), None, "a whole snapshot is asked for");

    // The snapshot that follows leaves nothing of the copy.
    let mut kept = kept;
    kept.apply(
        serde_json::from_value(json!({"kind": "snapshot", "snapshot":
            {"snapshotSequence": 2, "projects": [], "threads": [thread("new", "New")]}}))
        .unwrap(),
    );
    assert_eq!(titles(&kept), [("New".to_owned(), String::new())]);
    assert_eq!(kept.resume_after(), Some(2));
}

const HOUR: Millis = 3_600_000;
/// The first start of the tests of the kept list.
const NOON: Millis = 1_797_854_400_000;

/// One run of the app: what was kept is shown, then this release of the server is reached at this
/// time, and what it says is kept. What the list goes on from, and how it is then.
fn start(
    store: &Store,
    session: &Session,
    release: Option<&str>,
    now: Millis,
    says: &[Value],
) -> (Option<i64>, ShellFold) {
    let mut keeper = Keeper::new(store.clone(), session);
    let kept = list::read(&keeper.place).map(|kept| keeper.go_on_with_list(kept));
    let mut fold = kept.unwrap_or_default();
    keeper.reached(release.map(str::to_owned));
    fold.can_go_on(keeper.list_goes_on(now));
    let from = fold.resume_after();
    for one in says {
        fold.apply(serde_json::from_value::<ShellItem>(one.clone()).unwrap());
        keeper.list_item(&raw(one.clone()), now);
    }
    written(&mut keeper);
    (from, fold)
}

/// What was wrong in it, and what changed without an event, is not kept for longer.
#[test]
fn the_kept_list_is_gone_on_from_for_half_a_day_after_the_last_whole_one() {
    let (_folder, store, session) = saved();
    let from = |now: Millis, says: &[Value]| start(&store, &session, Some("1"), now, says).0;
    assert_eq!(from(NOON, &list_items()), None);
    // What is written later makes the whole list no newer.
    let news = json!({"kind": "thread.updated", "sequence": 11, "location": "active",
        "thread": thread("new", "New")});
    assert_eq!(from(NOON + 11 * HOUR, &[news]), Some(9));
    assert_eq!(from(NOON + 12 * HOUR - 1, &[]), Some(11));
    assert_eq!(from(NOON + 12 * HOUR, &[]), None);
    assert_eq!(from(NOON - 1, &[]), None, "it is of the future");
    // A new whole list begins anew.
    assert_eq!(from(NOON + 13 * HOUR, &list_items()), None);
    assert_eq!(from(NOON + 24 * HOUR, &[]), Some(9));

    let place = Place::new(store.clone(), &session);
    let mut file: Value = serde_json::from_slice(&std::fs::read(place.list()).unwrap()).unwrap();
    assert!(file.as_object_mut().unwrap().remove("wholeAt").is_some());
    std::fs::write(place.list(), file.to_string()).unwrap();
    assert_eq!(from(NOON + 13 * HOUR, &[]), None, "it is not known when");
}

/// The numbers after it go past it, and a later version may read it.
#[test]
fn a_list_with_something_unknown_in_it_is_not_gone_on_from() {
    let (_folder, store, session) = saved();
    let from = |says: &[Value]| start(&store, &session, Some("1"), NOON, says).0;
    let mut whole = list_items();
    whole.push(json!({"kind": "cursor", "sequence": 10}));
    from(&whole);
    let news = json!({"kind": "thread.updated", "sequence": 12, "location": "active",
        "thread": thread("new", "New")});
    assert!(from(&[json!({"kind": "something.new", "sequence": 11}), news]).is_some());
    assert_eq!(from(&[]), None);
}

/// A start asks for what is different only: to read the whole list of thousands of threads takes the
/// server seconds.
#[test]
fn the_kept_list_is_gone_on_from_with_the_server_that_sent_it() {
    let (_folder, store, session) = saved();
    let run = |release: Option<&str>, says: &[Value]| start(&store, &session, release, NOON, says);
    let done = json!({"kind": "synchronized", "throughSequence": 12});
    let mut whole = list_items();
    whole.push(done.clone());
    assert_eq!(run(Some("1"), &whole).0, None, "nothing was kept");

    // While the app was closed one came and one went.
    let news = [
        json!({"kind": "thread.updated", "sequence": 11, "location": "active",
            "thread": thread("new", "New")}),
        json!({"kind": "thread.removed", "sequence": 12, "location": "active", "threadId": "one"}),
        done.clone(),
    ];
    let (from, fold) = run(Some("1"), &news);
    assert_eq!(from, Some(9));
    let view = fold.view();
    assert_eq!(
        titles(&fold),
        [("New".to_owned(), "Renamed project".to_owned())]
    );
    assert!(!view.copied, "it is the server's now");
    // As after a whole list: what was asked beside the one before is asked again.
    assert_eq!(view.lists, 2);
    assert_eq!(fold.resume_after(), Some(12));

    // It was written on from there, and the next start goes on from that.
    let (from, fold) = run(Some("1"), &[]);
    assert_eq!(from, Some(12));
    assert_eq!(
        titles(&fold),
        [("New".to_owned(), "Renamed project".to_owned())]
    );
    assert!(fold.view().copied, "the server has not spoken yet");

    // Another release may tell more of each row, and one that does not say which it is too.
    assert_eq!(run(Some("2"), &[]).0, None);
    assert_eq!(run(None, &[]).0, None);
    // Nor from a list that such a one sent.
    run(None, &whole);
    assert_eq!(run(None, &[]).0, None);
    assert_eq!(run(Some("1"), &[]).0, None);
}

/// By the name the server knows its log again, also after a backup of it was put back. The number and
/// the name of the run that it is of are in the copy together.
#[test]
fn the_kept_list_names_the_run_of_the_server_that_its_place_is_of() {
    let (_folder, store, session) = saved();
    let run = |says: &[Value]| {
        let (from, fold) = start(&store, &session, Some("1"), NOON, says);
        (from, fold.log().map(str::to_owned))
    };
    let of = |name: &str| Some(name.to_owned());
    let mut whole = list_items();
    whole.insert(
        0,
        json!({"kind": "snapshot", "snapshot": {"snapshotSequence": 1,
            "eventLogId": "first", "projects": [], "threads": []}}),
    );
    assert_eq!(run(&whole), (None, of("first")));
    let news = |sequence: i64| {
        json!({"kind": "thread.updated", "sequence": sequence, "location": "active",
            "thread": thread("new", "New")})
    };
    // The link broke before the server had said that this is all: what came is of another run, but the
    // server knows where the first one ended.
    assert_eq!(run(&[news(11)]), (Some(9), of("first")));
    // A marker without a name says that the one it was asked with is the one of now.
    let done = json!({"kind": "synchronized"});
    assert_eq!(run(&[done]), (Some(11), of("first")));
    let done = json!({"kind": "synchronized", "eventLogId": "second"});
    assert_eq!(run(&[news(12), done.clone()]), (Some(11), of("second")));
    assert_eq!(run(&[]), (Some(12), of("second")));
    // Also where nothing else was new.
    let done = json!({"kind": "synchronized", "eventLogId": "third"});
    assert_eq!(run(&[done]), (Some(12), of("third")));
    assert_eq!(run(&[]), (Some(12), of("third")));
}

#[test]
fn a_kept_thread_names_the_run_of_the_server_that_its_place_is_of() {
    let (_folder, store, session) = saved();
    let place = Place::new(store, &session);
    keep_of(&place, Some("one"), &long_stream());
    let kept = record::read(&place, "t").unwrap();
    assert_eq!(kept.fold.log(), None, "an older server");
    assert!(kept.fold.sequence().is_some());

    let (mut fold, mut record) = (kept.fold, kept.record);
    apply(
        &mut fold,
        &json!({"kind": "synchronized", "eventLogId": "second"}),
    );
    record.is_of(fold.log().unwrap());
    perform(&place, record.take().unwrap()).unwrap();
    let kept = record::read(&place, "t").unwrap();
    assert_eq!(kept.fold.log(), Some("second"));
    assert_eq!(kept.fold.sequence(), fold.sequence());
    // And in what is written after that.
    let mut record = kept.record;
    record.changed(true, Instant::now());
    perform(&place, record.take().unwrap()).unwrap();
    assert_eq!(
        record::read(&place, "t").unwrap().fold.log(),
        Some("second")
    );
}

/// The Keychain did not give the token by which the copy is named.
#[test]
fn without_its_token_a_server_goes_on_with_the_copy_there_is() {
    let (_folder, store, session) = saved();
    keep_list(&Place::new(store.clone(), &session), &list_items());
    let locked = Session {
        token: "".into(),
        ..session.clone()
    };
    let place = Place::new(store.clone(), &locked);
    assert!(list::read(&place).is_some());
    assert!(place.prepare());
    // The next start has the token again.
    assert!(list::read(&Place::new(store.clone(), &session)).is_some());

    // Where there is none, one is made.
    std::fs::remove_dir_all(store.folder().join("servers")).unwrap();
    let place = Place::new(store, &locked);
    assert!(list::read(&place).is_none());
    keep_list(&place, &list_items());
    assert!(list::read(&place).is_some());
}

#[test]
fn a_list_with_a_hole_is_not_written() {
    let mut copy = ListCopy::default();
    for item in list_items() {
        copy.hear(&raw(item));
    }
    copy.unread();
    assert!(copy.job().is_none());
}

fn answer(text: &str, streaming: bool) -> Value {
    json!({"id": "answer", "type": "assistant_message", "runId": "run", "ordinal": 2,
        "status": if streaming { "running" } else { "completed" }, "text": text,
        "streaming": streaming})
}

fn event(sequence: i64, kind: &str, payload: Value) -> Value {
    json!({"kind": "event", "sequence": sequence, "event": {"type": kind, "payload": payload}})
}

fn run(status: &str) -> Value {
    json!({"id": "run", "status": status, "startedAt": "2026-12-21T10:00:00.000Z"})
}

/// A turn: the question is there, the answer streams, the run ends.
fn stream() -> Vec<Value> {
    let question = json!({"id": "question", "type": "user_message", "runId": "run", "ordinal": 1,
        "status": "completed", "text": "Do it"});
    let row = json!({"visibility": "local", "item": question});
    let delta = |sequence: i64, offset: usize, chunk: &str| {
        json!({"kind": "text-delta", "sequence": sequence, "target": "turn-item",
            "id": "answer", "offset": offset, "chunk": chunk})
    };
    vec![
        json!({"kind": "snapshot", "snapshotSequence": 10, "projection": {
            "thread": {"lineage": {}},
            "runs": [run("running")], "turnItems": [question], "visibleTurnItems": [row]}}),
        event(11, "turn-item.updated", answer("", true)),
        delta(12, 0, "Do"),
        event(13, "turn-item.updated", answer("Do", true)),
        delta(14, 2, "ne "),
        delta(15, 5, "👋"),
        event(16, "something.new", json!({"id": "x"})),
        event(17, "run.updated", run("completed")),
    ]
}

fn shown(view: &ThreadView) -> Vec<(String, String)> {
    let text = |kind: &Kind| match kind {
        Kind::User { text, .. } | Kind::Assistant { text, .. } => text.clone(),
        other => format!("{other:?}"),
    };
    let mut shown: Vec<_> = { view.items.iter() }
        .map(|item| (item.id.clone(), text(&item.kind)))
        .collect();
    shown.extend(
        view.runs
            .iter()
            .map(|run| (run.id.clone(), format!("{run:?}"))),
    );
    shown
}

/// Folds the stream as the client does and writes the copy of it.
fn keep_thread(place: &Place, id: &str, items: &[Value]) -> (ThreadFold, Record) {
    let mut fold = ThreadFold::new(id);
    let mut record = Record::new(id);
    for item in items {
        let item_raw = raw(item.clone());
        let read: ThreadItem = serde_json::from_str(item_raw.get()).unwrap();
        if fold.apply(read).unwrap() {
            record.hear(&item_raw);
        }
    }
    record.changed(fold.is_settled(), Instant::now());
    place.prepare();
    perform(place, record.take().unwrap()).unwrap();
    (fold, record)
}

#[test]
fn the_kept_thread_reads_as_the_live_one_and_asks_for_all_of_it() {
    let (_folder, store, session) = saved();
    let place = Place::new(store, &session);
    for upto in 1..=stream().len() {
        let (live, _) = keep_thread(&place, "t", &stream()[..upto]);
        let kept = record::read(&place, "t").unwrap().fold;
        assert_eq!(shown(&kept.view()), shown(&live.view()), "after {upto}");
        assert_eq!(kept.sequence(), None);
        assert!(kept.view().loaded);
    }
    let kept = record::read(&place, "t").unwrap().fold;
    assert_eq!(shown(&kept.view())[1], ("answer".into(), "Done 👋".into()));
    assert!(record::read(&place, "another").is_none());
}

/// Turns with everything that the shorter copy leaves out, or puts in another order.
fn long_stream() -> Vec<Value> {
    let row = |id: &str, ordinal: i64, text: &str, streaming: bool| {
        let mut row = answer(text, streaming);
        row["id"] = id.into();
        row["ordinal"] = ordinal.into();
        row
    };
    let delta = |sequence: i64, id: &str, offset: usize, chunk: &str| {
        json!({"kind": "text-delta", "sequence": sequence, "target": "turn-item",
            "id": id, "offset": offset, "chunk": chunk})
    };
    let mut all = stream();
    all.extend([
        event(
            18,
            "thread.metadata-updated",
            json!({"id": "t", "title": "Renamed",
            "activeProviderThreadId": "agent"}),
        ),
        event(
            19,
            "run.created",
            json!({"id": "second", "status": "running", "ordinal": 2}),
        ),
        event(20, "turn-item.updated", row("a", 5, "", true)),
        event(21, "turn-item.updated", row("b", 5, "", true)),
        delta(22, "a", 0, "Light"),
        delta(23, "b", 0, "Buoy"),
        event(24, "turn-item.updated", row("a", 5, "Light", true)),
        delta(25, "a", 5, "house"),
        event(26, "turn-item.updated", row("a", 5, "Lighthouse", true)),
        // It moves behind the other one.
        event(27, "turn-item.updated", row("a", 7, "Lighthouse", true)),
        delta(28, "a", 10, "s"),
        delta(29, "b", 4, "s"),
        event(
            30,
            "plan.updated",
            json!({"id": "plan", "runId": "second", "kind": "todo_list", "status": "active",
            "steps": [{"id": "one", "text": "Paint it", "status": "running"}]}),
        ),
        event(
            31,
            "subagent.updated",
            json!({"id": "helper", "status": "running",
            "title": "Look at the lamp"}),
        ),
        event(
            32,
            "subagent.updated",
            json!({"id": "helper", "status": "completed",
            "title": "Look at the lamp"}),
        ),
        // Nothing reads it yet.
        event(33, "something.new", json!({"id": "y"})),
        event(
            34,
            "thread.model-selection-updated",
            json!({"id": "t", "title": "Renamed twice"}),
        ),
        event(35, "turn-item.updated", row("b", 5, "Buoys", false)),
        event(
            36,
            "run.updated",
            json!({"id": "second", "status": "rolled_back", "ordinal": 2}),
        ),
        event(37, "thread.archived", json!({"id": "t"})),
    ]);
    all
}

/// Everything that is shown of it, and its name.
fn all_of(fold: &ThreadFold) -> String {
    let view = fold.view();
    let shown = (&view.items, &view.runs, &view.queued, &view.workflows);
    let rest = (&view.subagents, &view.turns, &view.work, &view.tasks);
    let last = (
        &view.put_away,
        &view.older,
        &view.continuation,
        &view.task_line,
    );
    format!("{} {shown:?} {rest:?} {last:?}", fold.title())
}

fn apply(fold: &mut ThreadFold, item: &Value) {
    let item: ThreadItem = serde_json::from_value(item.clone()).unwrap();
    fold.apply(item).unwrap();
}

/// As the client writes it that is connected to `server`.
fn keep_of(place: &Place, server: Option<&str>, items: &[Value]) -> ThreadFold {
    let mut fold = ThreadFold::new("t");
    let mut record = Record::new("t");
    record.reached(server.map(Arc::from));
    for item in items {
        apply(&mut fold, item);
        record.hear(&raw(item.clone()));
    }
    record.changed(true, Instant::now());
    place.prepare();
    perform(place, record.take().unwrap()).unwrap();
    fold
}

#[test]
fn a_kept_thread_is_the_live_one_and_goes_on_as_that_does() {
    let (_folder, store, session) = saved();
    let place = Place::new(store, &session);
    let all = long_stream();
    for upto in 1..=all.len() {
        let mut live = keep_of(&place, Some("one"), &all[..upto]);
        let kept = record::read(&place, "t").unwrap();
        if live.has_live_subagent() {
            // It can end without an event that is sent again.
            assert_eq!(upto, all.len() - 6);
            assert!(kept.by.is_none() && kept.fold.sequence().is_none());
            assert_eq!(all_of(&kept.fold), all_of(&live));
            continue;
        }
        assert_eq!(kept.by.as_deref(), Some("one"), "after {upto}");
        let (mut fold, mut record) = (kept.fold, kept.record);
        assert_eq!(all_of(&fold), all_of(&live), "after {upto}");
        // Also what nothing reads is in the copy.
        let from = fold.sequence().unwrap();
        assert_eq!(Some(from), live.sequence(), "after {upto}");
        for item in &all[upto..] {
            apply(&mut live, item);
        }
        for item in &all[1..] {
            if item["sequence"].as_i64().unwrap() > from {
                apply(&mut fold, item);
                record.hear(&raw(item.clone()));
            }
        }
        assert_eq!(all_of(&fold), all_of(&live), "from {upto} on");
        // And the copy that is written after that.
        record.changed(true, Instant::now());
        perform(&place, record.take().unwrap()).unwrap();
        let kept = record::read(&place, "t").unwrap();
        assert_eq!(all_of(&kept.fold), all_of(&live), "again, from {upto} on");
        assert_eq!(kept.fold.sequence(), Some(37));
    }
}

#[test]
fn a_copy_in_doubt_is_shown_and_not_gone_on_from() {
    let (_folder, store, session) = saved();
    let place = Place::new(store, &session);
    let only_shown = |why: &str| {
        let kept = record::read(&place, "t").unwrap();
        assert!(kept.fold.view().loaded, "{why}");
        assert_eq!(kept.fold.sequence(), None, "{why}");
        assert!(kept.by.is_none() && kept.record.is_empty(), "{why}");
    };
    keep_of(&place, None, &stream());
    only_shown("the server did not say which it is, or an older version of the app wrote it");

    // A question waits whose row is not there.
    let request = json!({"id": "asked", "kind": "user_input", "status": "pending"});
    let mut items = stream();
    items.push(event(18, "runtime-request.updated", request));
    keep_of(&place, Some("one"), &items);
    only_shown("it lacks a question");

    // One of its items came before the others.
    keep_of(&place, Some("one"), &stream());
    let file = place.thread("t").unwrap();
    let text = std::fs::read_to_string(&file).unwrap();
    let odd = text.replace("\"sequence\":17", "\"sequence\":3");
    assert_ne!(odd, text);
    std::fs::write(&file, odd).unwrap();
    only_shown("an item is not new");

    // More came than is kept of what came.
    let mut items = stream();
    let long = "x".repeat(record::LIMIT / 3);
    items.extend(
        (18..22).map(|sequence| event(sequence, "something.of-the-thread", json!({"text": long}))),
    );
    let mut record = Record::new("t");
    record.reached(Some("one".into()));
    for item in items {
        assert!(!record.hear(&raw(item)));
    }
    record.changed(true, Instant::now());
    perform(&place, record.take().unwrap()).unwrap();
    only_shown("it was too long");
}

#[test]
fn another_release_of_the_server_does_not_go_on_from_a_copy() {
    let (_folder, store, session) = saved();
    let mut keeper = Keeper::new(store, &session);
    assert!(!keeper.is_by_this(None) && !keeper.is_by_this(Some("one")));
    keeper.reached(Some("one".into()));
    assert!(!keeper.is_by_this(None) && keeper.is_by_this(Some("one")));
    keeper.reached(Some("two".into()));
    assert!(!keeper.is_by_this(Some("one")));
}

#[test]
fn how_a_message_ended_is_read_again_at_the_next_start() {
    let (_folder, store, session) = saved();
    let place = Place::new(store, &session);
    let statuses = [
        "cancelled",
        "interrupted",
        "failed",
        "superseded",
        "completed",
    ];
    let turns: Vec<Value> = (statuses.iter().enumerate())
        .map(|(ordinal, status)| {
            json!({"id": status, "type": "user_message", "runId": "run", "nodeId": "node",
                "ordinal": ordinal, "status": status, "text": "Draw the buoys."})
        })
        .collect();
    let rows: Vec<Value> = (turns.iter())
        .map(|item| json!({"position": 0, "visibility": "local", "item": item}))
        .collect();
    let snapshot = json!({"kind": "snapshot", "snapshotSequence": 1, "projection": {
        "runs": [{"id": "run", "status": "interrupted"}],
        "turnItems": turns, "visibleTurnItems": rows}});
    let (live, _) = keep_thread(&place, "t", &[snapshot]);
    let kept = record::read(&place, "t").unwrap().fold;
    for view in [live.view(), kept.view()] {
        let said: Vec<_> = (view.items.iter())
            .map(|item| item.ending.map(Ending::label))
            .collect();
        let expected = [
            Some("Cancelled"),
            Some("Interrupted"),
            Some("Failed"),
            None,
            None,
        ];
        assert_eq!(said, expected);
    }
}

#[test]
fn a_thread_is_written_when_its_turn_has_ended_and_not_often() {
    let mut record = Record::new("t");
    let now = Instant::now();
    record.changed(false, now);
    assert_eq!(record.due(), None, "a turn runs");
    record.changed(true, now);
    assert_eq!(record.due(), Some(now + SETTLES));
    record.hear(&raw(stream()[0].clone()));
    assert!(record.take().is_some());
    assert!(record.take().is_none(), "nothing changed since");
    let later = Instant::now();
    record.changed(true, later);
    assert!(record.due().unwrap() >= later + THREAD_EVERY - SETTLES);

    let mut pace = Pace::new(LIST_EVERY);
    pace.changed(now);
    assert!(pace.take(now + SETTLES));
    pace.changed(now + SETTLES * 2);
    assert_eq!(pace.due(), Some(now + SETTLES + LIST_EVERY));
}

#[cfg(unix)]
#[test]
fn the_copy_is_only_its_owners_and_leaves_nothing_beside() {
    use std::os::unix::fs::PermissionsExt as _;

    let (_folder, store, session) = saved();
    let place = Place::new(store.clone(), &session);
    keep_list(&place, &list_items());
    keep_thread(&place, "thread:one", &stream());
    let mut seen = Vec::new();
    let mut folders = vec![store.folder().to_owned()];
    while let Some(folder) = folders.pop() {
        let mode = std::fs::metadata(&folder).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700, "{}", folder.display());
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                let mode = std::fs::metadata(&path).unwrap().permissions().mode();
                assert_eq!(mode & 0o777, 0o600, "{}", path.display());
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                // The store's own: held while something changes, with nothing in it.
                if name != "lock" {
                    seen.push(name);
                }
            }
        }
    }
    // The store's lock stays; it has nothing in it.
    seen.retain(|name| name != "lock");
    seen.sort();
    assert_eq!(seen.len(), 3, "{seen:?}");
    assert!(seen.iter().all(|name| name.ends_with(".json")), "{seen:?}");
    let list = std::fs::read_to_string(place.list()).unwrap();
    assert!(!list.contains("made-up"), "{list}");
}

#[test]
fn the_copy_goes_with_its_session_and_no_write_brings_it_back() {
    let (_folder, store, session) = saved();
    let place = Place::new(store.clone(), &session);
    keep_list(&place, &list_items());
    keep_thread(&place, "t", &stream());
    // Another part keeps something of its own beside.
    let server = store.folder().join("servers/environment");
    std::fs::create_dir(server.join("drafts")).unwrap();
    sweep(&store);
    assert!(list::read(&place).is_some(), "its session is there");

    // Another sign-in does not read it.
    let again = session_with(&session, "another made-up token");
    let other = Place::new(store.clone(), &again);
    assert!(list::read(&other).is_none());
    assert!(record::read(&other, "t").is_none());

    store.remove("environment").unwrap();
    sweep(&store);
    assert!(list::read(&place).is_none());
    assert_eq!(std::fs::read_dir(&server).unwrap().count(), 1, "the drafts");
    keep_list(&place, &list_items());
    assert!(list::read(&place).is_none(), "written after the removal");

    std::fs::remove_dir(server.join("drafts")).unwrap();
    sweep(&store);
    assert!(!server.exists());
}

fn session_with(session: &Session, token: &str) -> Session {
    Session {
        token: token.into(),
        ..session.clone()
    }
}

#[test]
fn what_cannot_be_read_is_left_alone() {
    let (_folder, store, session) = saved();
    let place = Place::new(store, &session);
    keep_list(&place, &list_items());
    keep_thread(&place, "t", &stream());
    let list = std::fs::read_to_string(place.list()).unwrap();
    for broken in [
        &b"{"[..],
        b"\xff\xfe",
        b"",
        list.replace("\"version\":1", "\"version\":0").as_bytes(),
    ] {
        std::fs::write(place.list(), broken).unwrap();
        assert!(list::read(&place).is_none());
        std::fs::write(place.thread("t").unwrap(), broken).unwrap();
        assert!(record::read(&place, "t").is_none());
    }
    // The next write is over it.
    keep_list(&place, &list_items());
    assert!(list::read(&place).is_some());

    // One row that cannot be read is left out, not the whole list.
    let odd = list.replace("\"title\":\"Renamed project\"", "\"title\":7");
    assert_ne!(odd, list);
    std::fs::write(place.list(), odd).unwrap();
    let kept = list::read(&place).expect("the threads");
    assert_eq!(titles(&kept.fold).len(), 1);
}

#[test]
fn threads_that_are_gone_go_and_a_listed_ones_subagents_stay() {
    let (_folder, store, session) = saved();
    let place = Place::new(store, &session);
    let mut of_child = stream();
    of_child[0]["projection"]["thread"]["lineage"] =
        json!({"parentThreadId": "parent", "relationshipToParent": "subagent"});
    for (id, items) in [
        ("parent", stream()),
        ("child", of_child),
        ("gone", stream()),
    ] {
        keep_thread(&place, id, &items);
    }
    let keep = ["parent".to_owned()].into_iter().collect();
    perform(&place, Job::Prune { keep }).unwrap();
    assert!(record::read(&place, "parent").is_some());
    assert!(record::read(&place, "child").is_some());
    assert!(record::read(&place, "gone").is_none());
    perform(&place, Job::Remove { id: "child".into() }).unwrap();
    assert!(record::read(&place, "child").is_none());
}

/// Waits until the keeper's writer has done all it was given.
fn written(keeper: &mut Keeper) {
    let (done, waits) = std::sync::mpsc::channel();
    keeper.keep_now(done);
    waits.recv().unwrap();
}

/// Pairing starts the client, and the session is saved a moment later.
#[test]
fn a_client_that_started_before_its_session_was_saved_keeps_its_copy() {
    let folder = tempfile::tempdir().unwrap();
    let store = Store::new(folder.path().join("app"));
    let session = session("environment", "made-up token");
    let mut keeper = Keeper::new(store.clone(), &session);
    written(&mut keeper);
    store.save(&session).unwrap();
    for item in list_items() {
        keeper.list_item(&raw(item), NOON);
    }
    written(&mut keeper);
    assert!(Place::new(store, &session).list().is_file());
}

/// The server says its configuration once, perhaps while the system still asks whether the token
/// may be kept.
#[test]
fn a_configuration_heard_before_the_session_was_saved_is_kept() {
    let folder = tempfile::tempdir().unwrap();
    let store = Store::new(folder.path().join("app"));
    let session = session("environment", "made-up token");
    let mut keeper = Keeper::new(store.clone(), &session);
    let place = Place::new(store.clone(), &session);
    for accent in ["#112233", "#445566"] {
        keeper.config_item(&json!({"type": "snapshot", "config": configuration(accent)}));
    }
    written(&mut keeper);
    assert!(!place.config().exists(), "nothing of a session not saved");
    store.save(&session).unwrap();
    written(&mut keeper);
    let kept = config::read(&place).unwrap();
    assert_eq!(kept["providers"][1]["accentColor"], "#445566", "the last");
}

fn snapshot_of_text(text: &str) -> Value {
    let mut item = stream()[0].clone();
    item["projection"]["turnItems"][0]["text"] = text.into();
    item["projection"]["visibleTurnItems"][0]["item"]["text"] = text.into();
    item
}

#[test]
fn rows_of_the_copy_do_not_stay_when_the_servers_list_cannot_be_read() {
    let (_folder, store, session) = saved();
    let place = Place::new(store, &session);
    keep_list(&place, &list_items());
    let mut fold = list::read(&place).unwrap().fold;
    assert!(!fold.view().threads.is_empty());
    // The snapshot, and the one that is asked for once more.
    assert!(fold.unread());
    assert!(!fold.unread());
    let view = fold.view();
    assert!(view.threads.is_empty() && view.projects.is_empty());
    assert!(!view.loaded && !view.copied);
    assert_eq!(fold.resume_after(), None);
}

#[test]
fn a_thread_that_grows_too_large_is_not_kept_and_its_copy_goes() {
    let (_folder, store, session) = saved();
    let mut keeper = Keeper::new(store.clone(), &session);
    keeper.opened(Some("t"));
    keeper.thread_item("t", &raw(stream()[0].clone()));
    keeper.thread_changed("t", true);
    written(&mut keeper);
    let place = Place::new(store, &session);
    assert!(record::read(&place, "t").is_some());

    let large = "x".repeat(record::LIMIT);
    keeper.thread_item(
        "t",
        &raw(event(11, "turn-item.updated", answer(&large, false))),
    );
    keeper.thread_changed("t", true);
    written(&mut keeper);
    assert!(place.thread("t").is_none(), "the older copy goes");
    // Nothing is held of it until a snapshot that is small enough.
    keeper.thread_item(
        "t",
        &raw(event(12, "turn-item.updated", answer("Done", false))),
    );
    keeper.thread_changed("t", true);
    written(&mut keeper);
    assert!(place.thread("t").is_none());
    keeper.thread_item("t", &raw(snapshot_of_text("Do it again")));
    keeper.thread_changed("t", true);
    written(&mut keeper);
    assert!(record::read(&place, "t").is_some());
}

#[test]
fn a_file_that_is_too_large_is_not_read() {
    let (_folder, store, session) = saved();
    let place = Place::new(store, &session);
    place.prepare();
    // The text stands in the item and in the row that shows it: twice in the file.
    let snapshot = snapshot_of_text(&"x".repeat(record::LIMIT / 2));
    let items = vec![raw(snapshot).into()];
    let job = Job::Thread {
        id: "t".into(),
        of: Vec::new(),
        whole_by: None,
        log: None,
        items,
    };
    perform(&place, job).unwrap();
    assert!(
        record::read(&place, "t").is_some(),
        "just under the file's limit"
    );
    let snapshot = snapshot_of_text(&"x".repeat(record::LIMIT));
    let job = Job::Thread {
        id: "t".into(),
        of: Vec::new(),
        whole_by: None,
        log: None,
        items: vec![raw(snapshot).into()],
    };
    perform(&place, job).unwrap();
    assert!(record::read(&place, "t").is_none());
}

#[test]
fn the_end_of_a_turn_is_written_soon_however_lately_it_was_written() {
    let mut record = Record::new("t");
    record.hear(&raw(stream()[0].clone()));
    record.changed(true, Instant::now());
    assert!(record.take().is_some());
    let now = Instant::now();
    record.changed(false, now);
    record.changed(true, now);
    assert_eq!(record.due(), Some(now + SETTLES));
}

#[test]
fn an_old_sign_ins_late_write_does_not_bring_its_copy_back() {
    let (_folder, store, session) = saved();
    let old = Place::new(store.clone(), &session);
    keep_list(&old, &list_items());
    let again = session_with(&session, "another made-up token");
    store.save(&again).unwrap();
    Place::new(store, &again).prepare();
    assert!(list::read(&old).is_none());
    let mut copy = ListCopy::default();
    copy.hear(&raw(list_items()[0].clone()));
    perform(&old, copy.job().unwrap()).unwrap();
    assert!(list::read(&old).is_none());
}

/// The app's own sign-in is replaced by one that may do more.
#[test]
fn the_copy_goes_on_under_the_name_of_the_sign_in_that_takes_the_place_of_its_own() {
    let (_folder, store, session) = saved();
    let old = Place::new(store.clone(), &session);
    keep_list(&old, &list_items());
    let mut keeper = Keeper::new(store.clone(), &session);
    let another = session_with(&session, "of another way");
    let new = session_with(&session, "another made-up token");
    assert!(store.renew(&new).unwrap());

    keeper.goes_by(&another, &new);
    written(&mut keeper);
    assert!(list::read(&old).is_some(), "it is not that way's");
    keeper.goes_by(&session, &new);
    keeper.opened(Some("one"));
    keeper.thread_item("one", &raw(stream()[0].clone()));
    keeper.thread_changed("one", true);
    written(&mut keeper);
    assert!(list::read(&old).is_none());
    // What was there, and what came since.
    let place = Place::new(store, &new);
    assert!(list::read(&place).is_some());
    assert!(record::read(&place, "one").is_some());
}

#[test]
fn an_archived_thread_that_comes_back_is_kept_again() {
    let (_folder, store, session) = saved();
    let mut keeper = Keeper::new(store.clone(), &session);
    let place = Place::new(store, &session);
    let list = |index: usize| raw(list_items()[index].clone());
    assert_eq!(keeper.list_item(&list(0), NOON), None);
    keeper.opened(Some("one"));
    keeper.thread_item("one", &raw(stream()[0].clone()));
    keeper.thread_changed("one", true);
    written(&mut keeper);
    assert!(record::read(&place, "one").is_some());

    let archived = json!({"kind": "thread.removed", "sequence": 20, "location": "active",
        "threadId": "one"});
    assert_eq!(keeper.list_item(&raw(archived), NOON), None);
    written(&mut keeper);
    assert!(place.thread("one").is_none());
    let back = json!({"kind": "thread.updated", "sequence": 21, "location": "active",
        "thread": thread("one", "First")});
    let whole = keeper.list_item(&raw(back), NOON);
    assert_eq!(whole.as_deref(), Some("one"), "asked for whole");
    keeper.thread_item("one", &raw(stream()[0].clone()));
    keeper.thread_changed("one", true);
    written(&mut keeper);
    assert!(record::read(&place, "one").is_some());
}

#[test]
fn two_followed_threads_are_kept_each_for_itself() {
    let (_folder, store, session) = saved();
    let mut keeper = Keeper::new(store.clone(), &session);
    let place = Place::new(store, &session);
    keeper.opened(["one", "two"]);
    for id in ["one", "two"] {
        keeper.thread_item(id, &raw(stream()[0].clone()));
        // A turn runs, so that only leaving the thread writes it.
        keeper.thread_changed(id, false);
    }
    assert_eq!(keeper.due(), None);
    keeper.opened(["two"]);
    let (done, waits) = std::sync::mpsc::channel();
    keeper.writer.send(Job::Written(done));
    waits.recv().unwrap();
    assert!(place.thread("one").is_some(), "the one that was left");
    assert!(place.thread("two").is_none(), "the other goes on");
    written(&mut keeper);
    assert!(place.thread("two").is_some());
}

#[test]
fn a_subagents_subagent_stays_with_the_thread_that_is_listed() {
    let (_folder, store, session) = saved();
    let place = Place::new(store, &session);
    let mut deep = stream();
    deep[0]["projection"]["thread"]["lineage"] = json!({"parentThreadId": "child",
        "rootThreadId": "parent", "relationshipToParent": "subagent"});
    keep_thread(&place, "grandchild", &deep);
    let keep = ["parent".to_owned()].into_iter().collect();
    perform(&place, Job::Prune { keep }).unwrap();
    assert!(record::read(&place, "grandchild").is_some());
}

#[test]
fn only_an_abandoned_temporary_file_is_removed() {
    let (_folder, store, session) = saved();
    let place = Place::new(store, &session);
    keep_list(&place, &list_items());
    let young = place.list().with_extension("json.new-1");
    let old = place.list().with_extension("json.new-2");
    std::fs::write(&young, b"{}").unwrap();
    std::fs::write(&old, b"{}").unwrap();
    let file = std::fs::File::options().write(true).open(&old).unwrap();
    let hour = std::time::Duration::from_secs(3_600);
    file.set_modified(std::time::SystemTime::now() - hour)
        .unwrap();
    place.prepare();
    assert!(young.exists() && !old.exists());
}

/// A configuration as a server says it, with a colour for the second account.
fn configuration(accent: &str) -> Value {
    json!({
        "environment": {"label": "A machine", "platform": {"os": "darwin", "machine": "laptop"}},
        "providers": [
            {"instanceId": "claudeAgent", "driver": "claudeAgent", "enabled": true,
                "models": [{"slug": "a-model"}], "auth": {"email": "made-up-address"}},
            {"instanceId": "claude_work", "driver": "claudeAgent", "displayName": "Work",
                "accentColor": accent, "enabled": true},
        ],
        "settings": {"threadGroupsEnabled": true, "worktreeDirectory": "/made-up-folder",
            "providerInstances": {
                "claude_work": {"driver": "claudeAgent",
                    "environment": [{"name": "KEY", "value": "made-up-secret"}],
                    "config": {"homePath": "/made-up-home"}},
                "agent": {"driver": "acpRegistry", "environment": [{"value": "made-up-secret"}],
                    "config": {"source": "registry", "agentId": "one", "args": ["made-up-secret"]}},
            }},
    })
}

#[test]
fn of_the_configuration_only_what_rows_are_drawn_with_is_kept() {
    let (_folder, store, session) = saved();
    let place = Place::new(store, &session);
    place.prepare();
    let mut copy = ConfigCopy::default();
    let providers = |accent: &str| {
        let providers = &configuration(accent)["providers"];
        json!({"type": "providerStatuses", "payload": {"providers": providers}})
    };
    assert!(
        copy.hear(&providers("#112233")).is_none(),
        "before the whole"
    );
    let whole = json!({"type": "snapshot", "config": configuration("#112233")});
    perform(&place, copy.hear(&whole).unwrap()).unwrap();
    // What is said again, or does not concern a row, is not written again.
    assert!(copy.hear(&whole).is_none());
    assert!(copy.hear(&providers("#112233")).is_none());
    assert!(
        copy.hear(&json!({"type": "hostPressureUpdated", "payload": {"cpu": 1}}))
            .is_none()
    );

    let text = std::fs::read_to_string(place.config()).unwrap();
    assert!(!text.contains("made-up"), "{text}");
    let kept = config::read(&place).unwrap();
    // The signs are those of the live configuration.
    let accounts = |config: &Value| {
        let list = crate::model_list::ModelList::read(config);
        let signs = list.providers().map(|one| {
            let one = one.clone();
            (one.instance, one.driver, one.name, one.accent, one.initials)
        });
        signs.collect::<Vec<_>>()
    };
    assert_eq!(accounts(&kept), accounts(&configuration("#112233")));
    assert_eq!(accounts(&kept).len(), 2);
    assert!(crate::thread_groups::enabled(&kept));
    assert_eq!(kept["environment"]["platform"]["machine"], "laptop");
    let agent = &kept["settings"]["providerInstances"]["agent"];
    assert_eq!(
        *agent,
        json!({"config": {"source": "registry", "agentId": "one"}})
    );

    perform(&place, copy.hear(&providers("#445566")).unwrap()).unwrap();
    let kept = config::read(&place).unwrap();
    assert_eq!(kept["providers"][1]["accentColor"], "#445566");
}

/// The button of the model and the card's limits are drawn with it at the next start.
#[test]
fn models_and_the_last_limits_are_kept_without_whose_they_are() {
    let account = |id: &str, used: u8, auth: Value| {
        json!({"instanceId": id, "driver": "codex", "enabled": true, "installed": true,
            "auth": auth,
            "models": [{"slug": "a-model", "name": "A Model", "isCustom": false,
                "capabilities": {"other": "made-up", "optionDescriptors": [
                    {"id": "effort", "label": "Effort", "type": "select", "description": "made-up",
                        "options": [{"id": "low", "label": "Low", "description": "made-up"},
                            {"id": "high", "label": "High", "isDefault": true}]}]}}],
            "usageLimits": {"checkedAt": "2026-12-21T11:59:00.000Z", "source": "made-up",
                "windows": [{"id": "five_hour", "kind": "session", "label": "Session",
                    "usedPercent": used, "resetsAt": "2026-12-21T15:00:00.000Z",
                    "windowDurationMins": 300}]}})
    };
    let mut refused = account("refused", 1, json!({}));
    refused["usageLimits"]["unavailable"] =
        json!({"reason": "probeFailed", "message": "no answer for made-up-address"});
    let mut asks = account("asks", 1, json!({}));
    asks["usageLimits"]["windows"] = json!([]);
    asks["usageLimits"]["needsUsageAccess"] = true.into();
    asks["usageLimits"]["login"] = "made-up".into();
    let providers = |used: u8| {
        json!([
            account(
                "own",
                used,
                json!({"email": "made-up-address", "label": "made-up-plan"})
            ),
            account("hub", 2, json!({"endpoint": "http://made-up"})),
            account("quoted", 3, json!({})),
            refused.clone(),
            asks.clone(),
        ])
    };
    let source = |id: &str| {
        json!([{"kind": "http", "quotaAccounts": [
            {"providerInstanceId": id, "label": "made-up"}]}])
    };
    let whole = json!({"providers": providers(38), "usageLimitSources": source("quoted")});

    let (_folder, store, session) = saved();
    let place = Place::new(store, &session);
    place.prepare();
    let mut copy = ConfigCopy::default();
    let event = json!({"type": "snapshot", "config": whole.clone()});
    perform(&place, copy.hear(&event).unwrap()).unwrap();
    let text = std::fs::read_to_string(place.config()).unwrap();
    assert!(!text.contains("made-up"), "{text}");

    let kept = config::read(&place).unwrap();
    let models = |config: &Value| {
        let catalog = crate::catalog::Catalog::read(config);
        catalog.provider("own").map(|one| one.models.clone())
    };
    assert_eq!(models(&kept), models(&whole));
    let limits = |config: &Value| {
        let accounts = crate::limits::Reading::read(config).accounts.into_iter();
        accounts.map(|one| one.limits).collect::<Vec<_>>()
    };
    assert_eq!(limits(&kept)[0], limits(&whole)[0]);
    // Of these there is more to show than what an account says of itself.
    assert_eq!(limits(&kept)[1..3], [None, None]);
    // That there are none is known from the start, and not in whose words.
    let none = limits(&kept)[3].clone().expect("its row");
    assert_eq!(none.unavailable, Some(("probeFailed".to_owned(), None)));
    assert!(none.windows.is_empty());
    assert_eq!(limits(&kept)[4], limits(&whole)[4]);
    assert!(
        limits(&kept)[4]
            .as_ref()
            .is_some_and(|one| one.needs_access)
    );

    // Each new reading is kept, and one that is quoted from now on goes.
    let news = json!({"type": "providerStatuses", "payload": {"providers": providers(50)}});
    perform(&place, copy.hear(&news).unwrap()).unwrap();
    let kept = config::read(&place).unwrap();
    assert_eq!(
        limits(&kept)[0],
        limits(&json!({"providers": providers(50)}))[0]
    );
    let news = json!({"type": "usageLimitSourcesUpdated", "payload": {"sources": source("own")}});
    perform(&place, copy.hear(&news).unwrap()).unwrap();
    assert_eq!(limits(&config::read(&place).unwrap())[0], None);
}

/// A sign-in that is gone takes the kept configuration with it, as the list.
#[test]
fn the_kept_configuration_is_of_one_sign_in() {
    let (_folder, store, session) = saved();
    let place = Place::new(store.clone(), &session);
    place.prepare();
    let mut copy = ConfigCopy::default();
    let whole = json!({"type": "snapshot", "config": configuration("#112233")});
    perform(&place, copy.hear(&whole).unwrap()).unwrap();
    let again = self::session("environment", "another made-up token");
    store.save(&again).unwrap();
    let later = Place::new(store, &again);
    later.prepare();
    assert!(config::read(&later).is_none());
    assert!(!place.config().exists());
}

#[tokio::test]
async fn the_way_that_worked_last_is_kept_and_forgotten() {
    let (_folder, store, session) = saved();
    let mut keeper = Keeper::new(store.clone(), &session);
    assert_eq!(keeper.read_way().await, None);
    // To forget what is not there is nothing.
    keeper.way(None);
    keeper.way(Some("http://192.168.1.10:3773".to_owned()));
    written(&mut keeper);
    let mut next = Keeper::new(store.clone(), &session);
    let way = next.read_way().await;
    assert_eq!(way.as_deref(), Some("http://192.168.1.10:3773"));
    next.way(None);
    written(&mut next);
    assert_eq!(Keeper::new(store, &session).read_way().await, None);
}

#[tokio::test]
async fn the_addresses_the_machine_told_are_kept_beside_the_saved_servers() {
    let (_folder, store, session) = saved();
    let file = |store: &Store| std::fs::read(store.folder().join("sessions.json")).unwrap();
    let before = file(&store);
    let mut told = FoundWays::default();
    let endpoints = json!([{"httpBaseUrl": "http://100.80.1.2:3773", "kind": "tailnet"}]);
    assert!(told.hear(&endpoints, "account", true, true));
    let mut keeper = Keeper::new(store.clone(), &session);
    let KeptFound {
        told: kept,
        allowed,
        direct,
        ..
    } = keeper.read_found().await;
    assert_eq!((kept, allowed, direct.ways.len()), (None, false, 0));
    keeper.keep_found(&told);
    written(&mut keeper);
    let read = Keeper::new(store.clone(), &session).read_found().await;
    let (kept, allowed) = (read.told, read.allowed);
    assert_eq!((kept, allowed), (Some(told.clone()), false));
    assert_eq!(file(&store), before);

    // The person's yes is read with them, and no more of them than are ever taken.
    let id = &session.environment_id;
    assert!(store.allow_unencrypted(id, true).unwrap());
    told.found = (0..50)
        .map(|at| Found {
            origin: format!("http://10.0.0.{at}:3773"),
            tailscale: false,
            held: false,
            sure: false,
            account_only: false,
        })
        .collect();
    keeper.keep_found(&told);
    written(&mut keeper);
    let read = Keeper::new(store, &session).read_found().await;
    let (kept, allowed) = (read.told, read.allowed);
    told.found.truncate(MOST_FOUND);
    assert_eq!((kept, allowed), (Some(told), true));
}

/// The person puts the addresses in order and quits: the app is told that all is written only when
/// that is on the disk, however long the disk takes.
#[test]
fn an_order_is_on_the_disk_before_the_app_that_closes_is_told_so() {
    let (_folder, store, session) = saved();
    let place = Place::new(store.clone(), &session);
    let mut keeper = Keeper::new(store, &session);
    written(&mut keeper);
    let told = FoundWays {
        order: vec!["account".to_owned(), "http://10.0.0.2:3773".to_owned()],
        ..FoundWays::default()
    };
    let (done, waits) = std::sync::mpsc::channel();
    let disk = DISK.lock().unwrap();
    keeper.keep_found(&told);
    keeper.keep_now(done);
    assert_eq!(waits.try_recv(), Err(mpsc::TryRecvError::Empty));
    assert_eq!(found::read(&place), None);
    drop(disk);
    waits.recv().unwrap();
    assert_eq!(found::read(&place), Some((told, true)));
}

/// The person takes an address away on a slow disk, and the machine has answered that its session is over
/// before the first of it is written.
#[test]
fn an_end_that_the_machine_knows_of_is_written_after_what_was_taken_away() {
    const SSH: &str = "http://0123456789abcdef.ssh.invalid";
    const TAILNET: &str = "https://desk.tail1234.ts.net";
    let folder = tempfile::tempdir().unwrap();
    let store = Store::new(folder.path().join("app"));
    let session = Session {
        origin: SSH.to_owned(),
        ..session("environment", "made-up token")
    };
    store.save(&session).unwrap();
    let id = &session.environment_id;
    let learned = Learned {
        found: Found {
            origin: TAILNET.to_owned(),
            tailscale: true,
            held: true,
            sure: true,
            account_only: false,
        },
        own: SSH.to_owned(),
        pairing: session.token.digest(),
        last: 7,
        token: "made-up 1".into(),
        given: Some(GivenBy {
            session: "given".to_owned(),
            by: "first".to_owned(),
        }),
    };
    assert!(store.keep_learned(id, &learned).unwrap());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .max_blocking_threads(1)
        .build()
        .unwrap();
    let _inside = runtime.enter();
    let mut keeper = Keeper::new(store.clone(), &session);

    // The writer is held up by what came before.
    let (goes_on, held) = mpsc::channel::<()>();
    keeper.forget_direct("http://10.0.0.2:3773".to_owned(), move |_| {
        let _ = held.recv();
    });
    keeper.put_learned_away(TAILNET.to_owned(), true, |done| done.unwrap());
    keeper.has_ended_learned("given".to_owned());
    // All that does not wait for the writer is done after this.
    runtime
        .block_on(tokio::task::spawn_blocking(|| ()))
        .unwrap();
    assert_eq!(store.learned_ways(id), [learned]);
    goes_on.send(()).unwrap();
    written(&mut keeper);
    let now = PutAway {
        removed: vec![TAILNET.to_owned()],
        ends: Vec::new(),
    };
    assert_eq!(store.put_away(id), now);
}

#[test]
fn of_what_waits_for_a_folder_the_newest_of_each_kind_is_kept() {
    let mut waits = Vec::new();
    let way = |to: &str| Job::Way(Some(to.to_owned()));
    for job in [
        way("one"),
        Job::Config(json!(1)),
        way("two"),
        Job::Found(json!(1)),
        Job::Found(json!(2)),
        Job::Way(None),
        way("three"),
    ] {
        disk::wait_for_it(&mut waits, job);
    }
    let [Job::Config(config), Job::Found(found), Job::Way(way)] = &waits[..] else {
        panic!("{} wait", waits.len());
    };
    assert_eq!((config, found), (&json!(1), &json!(2)));
    assert_eq!(way.as_deref(), Some("three"));
}
