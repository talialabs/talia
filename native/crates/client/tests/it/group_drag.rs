//! Dragging in a list with group headings, against what the web app's own functions say
//! (`tests/upstream/group_drag.mjs`).

use std::collections::HashMap;

use serde_json::Value;
use talia_native_client::thread_groups::drag::{Item, Marker, Row, Section, Told, World, drop};
use talia_native_client::time::millis;

fn section(name: &str) -> Section {
    match name {
        "pinned" => Section::Pinned,
        "active" => Section::Active,
        "working" => Section::Working,
        "snoozed" => Section::Snoozed,
        "settled" => Section::Settled,
        other => panic!("{other}"),
    }
}

fn marker(name: &str) -> Marker {
    match name {
        "pinned-header" => Marker::PinnedHeader,
        "active-placeholder" => Marker::ActivePlaceholder,
        "settled-placeholder" => Marker::SettledPlaceholder,
        "pinned-divider" => Marker::PinnedDivider,
        "working-header" => Marker::WorkingHeader,
        "snoozed-header" => Marker::SnoozedHeader,
        "settled-header" => Marker::SettledHeader,
        other => panic!("{other}"),
    }
}

fn text(value: &Value) -> Option<String> {
    value.as_str().map(str::to_owned)
}

fn texts(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(text)
        .collect()
}

fn item(said: &Value) -> Item {
    let id = text(&said["key"]).unwrap_or_default();
    match said["kind"].as_str() {
        Some("marker") => {
            let name = said["marker"].as_str().unwrap_or_default();
            Item::Marker {
                id: format!("sidebar-marker-{name}"),
                marker: marker(name),
            }
        }
        Some("group") => Item::Heading {
            id,
            section: section(said["section"].as_str().unwrap_or_default()),
            group: text(&said["group"]).unwrap_or_default(),
            closed: said["collapsed"] == true,
        },
        _ => Item::Thread {
            id,
            section: section(said["section"].as_str().unwrap_or_default()),
            group: text(&said["group"]),
            hidden: said["hidden"] == true,
        },
    }
}

fn world(said: &Value) -> World {
    let rows: HashMap<String, Row> = (said["rows"].as_object().into_iter().flatten())
        .map(|(id, row)| {
            let row = Row {
                pinned: row["pinned"] == true,
                settled: row["settled"] == true,
                group: text(&row["group"]),
                pin_key: text(&row["pinKey"]),
                active_key: text(&row["activeKey"]),
                writable: row["writable"] == true,
                grouping: true,
                listed: row["listed"].as_str().map(section),
            };
            (id.clone(), row)
        })
        .collect();
    World {
        items: { said["items"].as_array().into_iter().flatten() }
            .map(item)
            .collect(),
        rows,
        pinned: texts(&said["pinned"]),
        active: texts(&said["active"]),
    }
}

/// A step as the recorded answers write it.
fn step((id, told): &(String, Told)) -> Value {
    use serde_json::json;
    match told {
        Told::Unpin => json!([id, "unpin"]),
        Told::Unsettle => json!([id, "unsettle"]),
        Told::Unsnooze => json!([id, "unsnooze"]),
        Told::Settle => json!([id, "settle"]),
        Told::Pin(key) => json!([id, "pin", key]),
        Told::PinnedKey(key) => json!([id, "pinned", key]),
        Told::ActiveKey(key) => json!([id, "active", key]),
        Told::Group(group) => json!([id, "group", group]),
    }
}

#[test]
fn a_drop_among_headings_sends_what_the_web_app_sends() {
    let said = include_str!("../upstream/expected/group_drag.json");
    let said: Value = serde_json::from_str(said).expect("recorded answers");
    let now = said["now"].as_str().and_then(millis).expect("a time");
    let mut wrong = Vec::new();
    let mut dropped = 0;
    for (number, one) in said["worlds"].as_array().into_iter().flatten().enumerate() {
        let world = world(one);
        let expected: HashMap<(&str, &str), Value> = (one["expected"].as_array())
            .into_iter()
            .flatten()
            .map(|it| {
                let at = (
                    it[0].as_str().unwrap_or_default(),
                    it[1].as_str().unwrap_or_default(),
                );
                (at, serde_json::json!([it[2], it[3], it[4]]))
            })
            .collect();
        dropped += expected.len();
        let draggable = world.items.iter().filter(|item| {
            matches!(
                item,
                Item::Thread { .. }
                    | Item::Heading {
                        section: Section::Pinned | Section::Active,
                        ..
                    }
            )
        });
        for from in draggable {
            for over in &world.items {
                let found = drop(&world, from.id(), over.id(), now).map(|it| {
                    let section = match it.section {
                        Section::Pinned => "pinned",
                        Section::Active => "active",
                        _ => "settled",
                    };
                    let steps: Vec<Value> = it.steps.iter().map(step).collect();
                    serde_json::json!([section, it.group, steps])
                });
                let want = expected.get(&(from.id(), over.id()));
                if found.as_ref() != want {
                    wrong.push(format!(
                        "world {number}: {} over {}: {found:?}, not {want:?}",
                        from.id(),
                        over.id()
                    ));
                }
            }
        }
    }
    assert!(dropped > 1000, "too few drops were recorded: {dropped}");
    assert!(
        wrong.is_empty(),
        "{} of them differ:\n{}",
        wrong.len(),
        wrong[..wrong.len().min(12)].join("\n")
    );
}
