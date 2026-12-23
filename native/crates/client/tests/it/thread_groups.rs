//! Groups of threads in the list of two servers, against what the web app's own code makes of the
//! same threads (`tests/upstream/thread_groups.mjs`).

use std::sync::Arc;

use serde_json::{Value, json};
use talia_native_client::shell::across::{Placed, merged};
use talia_native_client::shell::{Section, ThreadRow, unshelved};
use talia_native_client::thread_groups::{Line, Part, arrange, in_place, listed, name, outline};

use crate::merged::{named, view};

/// The web app's name for where a row not listed as Pinned is.
fn part(it: &Placed<'_>) -> &'static str {
    match it.row.section {
        Section::Active => "active",
        Section::Working => "working",
        Section::Snoozed => "snoozed",
        Section::Settled => "settled",
        Section::Unlisted => "unlisted",
    }
}

fn group<'a>(it: &Placed<'a>) -> Option<&'a str> {
    it.row
        .group
        .as_deref()
        .map(|member| member.group.id.as_str())
}

#[test]
fn groups_stand_and_fold_where_the_web_app_has_them() {
    let answers: Value =
        serde_json::from_str(include_str!("../upstream/expected/thread_groups.json"))
            .expect("the answers");
    for case in answers["names"].as_array().expect("names") {
        let typed = case[0].as_str().expect("a typed name");
        assert_eq!(json!(name(typed)), case[1], "{typed:?}");
    }

    let now = answers["now"].as_str().expect("a time");
    let lists: Vec<(&str, Vec<Arc<ThreadRow>>)> = answers["servers"]
        .as_object()
        .expect("servers")
        .iter()
        .map(|(server, threads)| {
            let rows = view(threads, now).threads;
            (server.as_str(), rows.iter().map(in_place).collect())
        })
        .collect();
    let rows = lists.iter().flat_map(|(_, rows)| rows).map(|row| &**row);
    assert_eq!(json!(listed(rows)), answers["listed"]);

    in_parts(&lists, &answers, true);
    // Without a Working section what runs is in the list, and a run moves nothing in it.
    let mixed: Vec<(&str, Vec<Arc<ThreadRow>>)> = { lists.iter() }
        .map(|(server, rows)| (*server, rows.iter().map(unshelved).collect()))
        .collect();
    in_parts(&mixed, &answers["unshelved"], false);
}

/// Where the rows stand and which headings each part has, against `answers`.
fn in_parts(lists: &[(&str, Vec<Arc<ThreadRow>>)], answers: &Value, shelved: bool) {
    let placed = merged(
        lists
            .iter()
            .map(|(server, rows)| (*server, rows.as_slice())),
        |_, _| true,
    );
    let (placed, pinned) = arrange(placed, group, shelved);
    let parts = [
        ("pinned", Some(Part::Pinned)),
        ("active", Some(Part::Active)),
        ("working", None),
        ("snoozed", Some(Part::Snoozed)),
        ("settled", Some(Part::Settled)),
    ];
    for (words, kind) in parts {
        let within: Vec<&Placed<'_>> = match words {
            "pinned" => placed[..pinned].iter().collect(),
            _ => placed[pinned..]
                .iter()
                .filter(|it| part(it) == words)
                .collect(),
        };
        let found: Vec<String> = within.iter().map(|it| named(it)).collect();
        assert_eq!(json!(found), answers["parts"][words], "{words}");

        let groups: Vec<Option<&str>> = within.iter().map(|it| group(it)).collect();
        for seen in answers["seen"].as_array().expect("seen") {
            let case = seen["name"].as_str().expect("a name");
            let toggled: Vec<String> =
                serde_json::from_value(seen["toggled"].clone()).expect("keys");
            let open = seen["open"].as_str();
            // The Working shelf has no groups.
            let lines = match kind {
                Some(kind) => outline(
                    kind,
                    &groups,
                    |at| Some(named(within[at]).as_str()) == open,
                    &toggled,
                ),
                None => (0..within.len()).map(Line::Row).collect(),
            };
            let lines: Vec<Value> = lines
                .into_iter()
                .map(|line| match line {
                    Line::Row(at) => json!(named(within[at])),
                    Line::Heading(heading) => json!({
                        "group": heading.group,
                        "count": heading.rows.len(),
                        "closed": heading.closed,
                        "open": heading.open_here,
                    }),
                })
                .collect();
            assert_eq!(json!(lines), seen["lines"][words], "{case}: {words}");
        }
    }
}
