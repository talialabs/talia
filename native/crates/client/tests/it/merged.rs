//! The one list of the threads of two servers, against what the web app's own code makes of the
//! same threads (`tests/upstream/merged.mjs`).

use std::collections::BTreeMap;

use serde_json::{Value, json};
use talia_native_client::shell::across::{Placed, merged};
use talia_native_client::shell::{Section, ShellFold, ShellView};
use talia_native_client::time::millis;
use talia_native_client::wire::ShellItem;

/// What one server's list is here: its stream's snapshot, read as the app reads it.
pub(crate) fn view(threads: &Value, now: &str) -> ShellView {
    let item = json!({"kind": "snapshot", "snapshot": {
        "schemaVersion": 1, "snapshotSequence": 1, "archivedThreads": [],
        "projects": [{"id": "p", "title": "A project"}, {"id": "q", "title": "Another"}],
        "threads": threads,
    }});
    let mut fold = ShellFold::default();
    fold.apply(serde_json::from_value::<ShellItem>(item).expect("a snapshot"));
    let mut view = fold.view();
    view.wake(millis(now).expect("a time"));
    view
}

pub(crate) fn named(it: &Placed<'_>) -> String {
    format!("{} {}", it.server, it.row.id)
}

/// The web app's name for where a row is.
fn section(it: &Placed<'_>) -> &'static str {
    match it.row.section {
        Section::Active if it.row.pinned => "pinned",
        Section::Active => "active",
        Section::Working => "working",
        Section::Snoozed => "snoozed",
        Section::Settled => "settled",
        Section::Unlisted => "unlisted",
    }
}

#[test]
fn the_list_of_two_servers_is_the_web_apps() {
    let answers: Value = serde_json::from_str(include_str!("../upstream/expected/merged.json"))
        .expect("the answers");
    let now = answers["now"].as_str().expect("a time");
    let views: BTreeMap<&str, ShellView> = answers["servers"]
        .as_object()
        .expect("servers")
        .iter()
        .map(|(server, threads)| (server.as_str(), view(threads, now)))
        .collect();
    for case in answers["cases"].as_array().expect("cases") {
        let name = case["name"].as_str().expect("a name");
        let scope: Option<Vec<&str>> = case["scope"]
            .as_array()
            .map(|scope| scope.iter().filter_map(Value::as_str).collect());
        // Given the other way round than they are asked for: the order is the list's own.
        let lists: Vec<_> = case["servers"]
            .as_array()
            .expect("servers")
            .iter()
            .rev()
            .filter_map(Value::as_str)
            .map(|server| (server, views[server].threads.as_slice()))
            .collect();
        let placed = merged(lists, |server, row| {
            let key = format!("{server}:{}", row.project_id);
            scope.as_ref().is_none_or(|it| it.contains(&key.as_str()))
        });
        let expected = &case["expected"];
        let mut whole = Vec::new();
        for part in ["pinned", "active", "working", "snoozed", "settled"] {
            let found: Vec<String> = placed
                .iter()
                .filter(|it| section(it) == part)
                .map(named)
                .collect();
            assert_eq!(json!(found), expected[part], "{name}: {part}");
            whole.extend(found);
        }
        // And the sections follow one another, with nothing besides them.
        assert_eq!(
            placed.iter().map(named).collect::<Vec<_>>(),
            whole,
            "{name}"
        );
    }
}

/// With one server the list is that server's own, row for row.
#[test]
fn the_list_of_one_server_is_as_it_has_it_itself() {
    let answers: Value = serde_json::from_str(include_str!("../upstream/expected/merged.json"))
        .expect("the answers");
    let now = answers["now"].as_str().expect("a time");
    for (server, threads) in answers["servers"].as_object().expect("servers") {
        let view = view(threads, now);
        let own: Vec<&str> = view
            .threads
            .iter()
            .filter(|row| row.section != Section::Unlisted)
            .map(|row| row.id.as_str())
            .collect();
        let placed = merged([(server.as_str(), view.threads.as_slice())], |_, _| true);
        let found: Vec<&str> = placed.iter().map(|it| it.row.id.as_str()).collect();
        assert_eq!(found, own, "{server}");
    }
}
