//! What a row of the thread list says, against what the web app's own code says of the same threads
//! (`tests/upstream/glance.mjs`).

use serde_json::{Value, json};
use talia_native_client::glance::{Link, shown};
use talia_native_client::shell::{Asking, Section, ShellFold, ThreadRow};
use talia_native_client::time::{Millis, millis};
use talia_native_client::wire::ShellItem;

/// The one thread of a case as the list has it.
fn row(thread: &Value, below: Option<&str>, now: Millis) -> ThreadRow {
    let item = json!({"kind": "snapshot", "snapshot": {
        "schemaVersion": 1, "snapshotSequence": 1, "archivedThreads": [],
        "projects": [{"id": "p", "title": "A project"}], "threads": [thread],
    }});
    let mut fold = ShellFold::default();
    fold.apply(serde_json::from_value::<ShellItem>(item).expect("a snapshot"));
    let mut view = fold.view();
    view.wake(now);
    let mut row = ThreadRow::clone(view.thread("a").expect("the thread"));
    row.asking = below.map(|below| Asking {
        thread: "b".to_owned(),
        title: "b".to_owned(),
        approval: below == "approval",
    });
    row
}

#[test]
fn a_row_says_what_the_web_apps_says() {
    let expected: Value = serde_json::from_str(include_str!("../upstream/expected/glance.json"))
        .expect("the answers");
    let now = expected["now"].as_str().and_then(millis).expect("a time");
    let mut wrong = Vec::new();
    for case in expected["cases"].as_array().expect("cases") {
        let name = case["name"].as_str().unwrap_or_default();
        let below = case["below"].as_str();
        let link = case["phase"].as_str().map(|phase| match phase {
            "connecting" => Link::Connecting,
            "reconnecting" => Link::Reconnecting,
            _ => Link::Offline,
        });
        let row = row(&case["thread"], below, now);
        let shown = shown(&row, link);
        let ours = (
            shown.mark.map(|mark| mark.words()),
            shown.since,
            shown.recedes,
        );
        let theirs = (
            case["word"].as_str(),
            case["since"].as_str().and_then(millis),
            case["recedes"].as_bool().expect("a flag"),
        );
        if ours != theirs {
            wrong.push(format!(
                "{name}: {ours:?}, the web app {theirs:?}: {}",
                case["thread"]
            ));
        }
        // The shelf of those at work. A subagent's question is the list's to see to, and one
        // that still sleeps is on the shelf of the snoozed.
        if below.is_none() && row.snooze.is_none() {
            let at_work = row.section == Section::Working;
            if at_work != case["atWork"].as_bool().expect("a flag") {
                wrong.push(format!("{name}: at work {at_work}: {}", case["thread"]));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} differ:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}
