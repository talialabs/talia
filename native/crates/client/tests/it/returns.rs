//! How the list stands as threads stop working, against what the web app's own code makes of the
//! same (`tests/upstream/returns.mjs`): the return it remembers, and the moment it waits.

use serde_json::{Value, json};
use talia_native_client::shell::{Section, ShellFold, ShellView};
use talia_native_client::time::{Millis, millis};
use talia_native_client::wire::ShellItem;

const PARTS: [&str; 5] = ["pinned", "active", "working", "snoozed", "settled"];

fn answers() -> Value {
    serde_json::from_str(include_str!("../upstream/expected/returns.json")).expect("the answers")
}

fn snapshot(sequence: usize, threads: &Value) -> ShellItem {
    let item = json!({"kind": "snapshot", "snapshot": {
        "schemaVersion": 1, "snapshotSequence": sequence, "archivedThreads": [],
        "projects": [{"id": "p", "title": "A project"}],
        "threads": threads,
    }});
    serde_json::from_value(item).expect("a snapshot")
}

/// The web app's name for where a row is.
fn part(view: &ShellView, part: &str) -> Vec<String> {
    let rows = view.threads.iter().filter(|row| match part {
        "pinned" => row.section == Section::Active && row.pinned,
        "active" => row.section == Section::Active && !row.pinned,
        "working" => row.section == Section::Working,
        "snoozed" => row.section == Section::Snoozed,
        _ => row.section == Section::Settled,
    });
    rows.map(|row| row.id.clone()).collect()
}

/// What the client does when a time it waits for has come, and when the server says something.
fn step(fold: &mut ShellFold, sequence: usize, step: &Value) -> ShellView {
    let at: Millis = step["at"].as_str().and_then(millis).expect("a time");
    while let Some(due) = fold.due().filter(|due| *due <= at) {
        fold.observe(due);
    }
    if let Some(threads) = step.get("threads") {
        fold.apply(snapshot(sequence, threads));
    }
    fold.observe(at);
    let mut view = fold.view();
    view.wake(at);
    view
}

#[test]
fn the_list_stands_as_the_web_apps_does_while_threads_stop_working() {
    for story in answers().as_array().expect("stories") {
        let name = story["name"].as_str().expect("a name");
        let mut fold = ShellFold::default();
        for (index, one) in story["steps"].as_array().expect("steps").iter().enumerate() {
            let view = step(&mut fold, index + 1, one);
            for named in PARTS {
                assert_eq!(
                    json!(part(&view, named)),
                    one["expected"][named],
                    "{name}, at {}: {named}",
                    one["at"]
                );
            }
        }
    }
}

/// A thread that only just stopped is waited for, and the list is to be drawn again when the wait
/// is over, though the server says nothing by then.
#[test]
fn a_wait_has_a_time_at_which_the_list_is_to_be_drawn_again() {
    let answers = answers();
    let story = answers
        .as_array()
        .expect("stories")
        .iter()
        .find(|story| story["name"] == "one that stops is waited for, and may go on")
        .expect("the story");
    let steps = story["steps"].as_array().expect("steps");
    let mut fold = ShellFold::default();
    step(&mut fold, 1, &steps[0]);
    assert_eq!(fold.due(), None);
    let stopped = step(&mut fold, 2, &steps[1]);
    let at = millis(steps[1]["at"].as_str().expect("a time")).expect("a time");
    assert_eq!(fold.due(), Some(at + 2_000));
    assert_eq!(part(&stopped, "active"), ["idle-new", "idle-old"]);
    assert!(!fold.observe(at + 1_999));
    assert!(fold.observe(at + 2_000));
    assert_eq!(fold.due(), None);
    assert_eq!(part(&fold.view(), "working"), Vec::<String>::new());
}
