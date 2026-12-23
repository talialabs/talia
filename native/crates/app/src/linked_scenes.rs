//! Pictures of a thread of a linked machine that is read through the shown server.

use serde_json::{Value, json};
use talia_native_client::Refusal;
use talia_native_client::linked::NOT_READ;

use crate::app::App;
use crate::subagent_scenes;

pub(crate) const MACHINE: &str = "env-tide";
pub(crate) const THREAD: &str = "tide-thread";

/// The turn whose tasks went to two machines, with the thread on "Tide" opened from the panel:
/// this app is not paired with that one.
fn open(app: &mut App, dark: bool) {
    subagent_scenes::linked(app, dark);
    if let Some(main) = app.main_mut() {
        main.open_linked_thread(MACHINE, THREAD, "Tide", Some("Read the tide tables"));
    }
}

/// An item of that thread.
pub(crate) fn item(ordinal: i64, id: &str, kind: &str, more: Value) -> Value {
    let mut item = json!({"id": id, "type": kind, "runId": "far-run", "ordinal": ordinal,
        "status": "completed", "startedAt": "2026-12-21T11:56:00.000Z",
        "completedAt": "2026-12-21T11:57:00.000Z"});
    if let (Some(item), Value::Object(more)) = (item.as_object_mut(), more) {
        item.extend(more);
    }
    item
}

pub(crate) fn listed(position: usize, item: &Value) -> Value {
    json!({"position": position, "visibility": "local", "sourceThreadId": THREAD,
        "sourceItemId": item["id"], "item": item})
}

/// Its first words from the server, with earlier turns where `older`.
pub(crate) fn snapshot(older: bool) -> Value {
    let items = [
        item(
            1,
            "far-ask",
            "user_message",
            json!({"messageId": "far-message",
                "text": "Read the tide tables and say when the water is high."}),
        ),
        item(
            2,
            "far-run-command",
            "command_execution",
            json!({"input": "cat tables/december.txt", "output": "04:00 high\n10:10 low"}),
        ),
        item(
            3,
            "far-said",
            "assistant_message",
            json!({"text": "High water is at **four** in the morning. See \
                [the tables](https://example.com/tides) for the rest of the month."}),
        ),
        item(
            4,
            "far-page",
            "dynamic_tool",
            json!({"toolName": "html_render", "output": {"htmlRender":
                {"attachmentId": "far-render", "title": "The tide of the day", "height": 320}}}),
        ),
    ];
    let visible: Vec<Value> = { items.iter().enumerate() }
        .map(|(position, item)| listed(position, item))
        .collect();
    json!({"kind": "snapshot", "snapshotSequence": 7,
    "historyCursor": older.then_some("before"), "hasMoreHistory": older,
    "projection": {
        "thread": {"id": THREAD, "title": "Read the tide tables"},
        "runs": [{"id": "far-run", "status": "running",
            "startedAt": "2026-12-21T11:56:00.000Z"}],
        "turnItems": items, "visibleTurnItems": visible,
    }})
}

fn not_read(reason: &str, message: &str) -> Refusal {
    let text = json!({"_tag": NOT_READ, "reason": reason, "label": "Tide", "message": message});
    Refusal {
        tag: NOT_READ.to_owned(),
        text: text.to_string(),
    }
}

fn held(app: &mut App, items: Vec<Value>, refused: Option<&Refusal>) {
    if let Some(main) = app.main_mut() {
        main.hold_linked(MACHINE, THREAD, items, refused);
    }
}

/// Before anything has arrived.
pub(crate) fn reading(app: &mut App, dark: bool) {
    open(app, dark);
}

pub(crate) fn running(app: &mut App, dark: bool) {
    open(app, dark);
    held(app, vec![snapshot(true)], None);
}

/// The machine stopped answering after the thread was read.
pub(crate) fn away(app: &mut App, dark: bool) {
    open(app, dark);
    let refused = not_read("unreachable", "Tide did not answer.");
    held(app, vec![snapshot(false)], Some(&refused));
}

/// The link was taken away before anything was read.
pub(crate) fn unlinked(app: &mut App, dark: bool) {
    open(app, dark);
    let refused = not_read("unknown_link", "");
    held(app, Vec::new(), Some(&refused));
}
