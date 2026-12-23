use serde_json::{Value, json};

use super::disk::perform;
use super::*;
use crate::thread::{Kind, ThreadView};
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
    perform(place, copy.job().unwrap()).unwrap();
}

#[test]
fn the_kept_list_reads_as_the_live_one_and_is_not_gone_on_from() {
    let (_folder, store, session) = saved();
    let place = Place::new(store, &session);
    let mut live = ShellFold::default();
    for item in list_items() {
        live.apply(serde_json::from_value::<ShellItem>(item).unwrap());
    }
    keep_list(&place, &list_items());
    let kept = list::read(&place).unwrap();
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
    perform(place, record.take().unwrap()).unwrap();
    (fold, record)
}

#[test]
fn the_kept_thread_reads_as_the_live_one_and_asks_for_all_of_it() {
    let (_folder, store, session) = saved();
    let place = Place::new(store, &session);
    for upto in 1..=stream().len() {
        let (live, _) = keep_thread(&place, "t", &stream()[..upto]);
        let kept = record::read(&place, "t").unwrap();
        assert_eq!(shown(&kept.view()), shown(&live.view()), "after {upto}");
        assert_eq!(kept.sequence(), None);
        assert!(kept.view().loaded);
    }
    let kept = record::read(&place, "t").unwrap();
    assert_eq!(shown(&kept.view())[1], ("answer".into(), "Done 👋".into()));
    assert!(record::read(&place, "another").is_none());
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
                seen.push(path.file_name().unwrap().to_string_lossy().into_owned());
            }
        }
    }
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
        list.replace("\"title\"", "\"name\"").as_bytes(),
    ] {
        std::fs::write(place.list(), broken).unwrap();
        assert!(list::read(&place).is_none());
        std::fs::write(place.thread("t").unwrap(), broken).unwrap();
        assert!(record::read(&place, "t").is_none());
    }
    // The next write is over it.
    keep_list(&place, &list_items());
    assert!(list::read(&place).is_some());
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
