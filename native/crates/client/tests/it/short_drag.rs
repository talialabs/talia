//! Dragging in the short list, against what the `refurnish` fork's own functions say
//! (`tests/upstream/short_drag.mjs`).

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use serde_json::{Value, json};
use talia_native_client::shell::across::Placed;
use talia_native_client::shell::order::{Step, Told};
use talia_native_client::shell::short_drag::{At, Item, Marker, Section, World, verb};
use talia_native_client::shell::{Section as Shelf, ThreadRow, ThreadState};
use talia_native_client::thread_groups::{Group, Member};

const MARKERS: [(&str, Marker); 11] = [
    ("pinned-header", Marker::PinnedHeader),
    ("pinned-divider", Marker::PinnedDivider),
    ("groups-header", Marker::GroupsHeader),
    ("needs-header", Marker::NeedsHeader),
    ("idle-header", Marker::IdleHeader),
    ("active-placeholder", Marker::ActivePlaceholder),
    ("drafts", Marker::Drafts),
    ("working-header", Marker::WorkingHeader),
    ("snoozed-header", Marker::SnoozedHeader),
    ("settled-header", Marker::SettledHeader),
    ("settled-placeholder", Marker::SettledPlaceholder),
];

const SECTIONS: [(&str, Section); 5] = [
    ("pinned", Section::Pinned),
    ("active", Section::Active),
    ("working", Section::Working),
    ("snoozed", Section::Snoozed),
    ("settled", Section::Settled),
];

fn list<'a>(value: &'a Value, what: &str) -> &'a [Value] {
    value[what].as_array().map(Vec::as_slice).expect("a list")
}

fn text(value: &Value) -> Option<String> {
    value.as_str().map(str::to_owned)
}

fn texts(value: &Value) -> Vec<String> {
    { value.as_array().into_iter().flatten() }
        .filter_map(text)
        .collect()
}

fn at(name: &str) -> At {
    match MARKERS.iter().find(|(known, _)| *known == name) {
        Some((_, marker)) => At::Marker(*marker),
        None => At::Name(name.to_owned()),
    }
}

fn item(said: &Value) -> Item {
    if let Some(name) = said["marker"].as_str() {
        let At::Marker(marker) = at(name) else {
            panic!("no marker {name}");
        };
        return Item::Marker(marker);
    }
    let name = text(&said["key"]).expect("a key");
    let section = said["section"].as_str().expect("a section");
    let section = SECTIONS.iter().find(|(known, _)| *known == section);
    let section = section.expect("a section").1;
    let group = text(&said["group"]);
    if said["kind"] == "group" {
        let group = group.expect("a group");
        return Item::Group {
            name,
            section,
            group,
        };
    }
    let hidden = said["hidden"] == true;
    Item::Thread {
        name,
        section,
        group,
        hidden,
    }
}

fn group(id: &str) -> Group {
    serde_json::from_value(json!({"id": id, "name": id})).expect("a group")
}

fn row(id: &str, said: &Value) -> ThreadRow {
    let mut row = ThreadRow::sample(id, id, "p", ThreadState::Idle, 0);
    row.pinned = said["pinned"] == true;
    row.settled = said["settled"] == true;
    row.pin_key = text(&said["pinKey"]);
    row.section = match said["listed"].as_str() {
        Some("snoozed") => Shelf::Snoozed,
        Some("settled") => Shelf::Settled,
        Some("working") => Shelf::Working,
        _ => Shelf::Active,
    };
    row.group = said["group"]
        .as_str()
        .map(|id| Arc::new(Member::drafted(group(id))));
    row
}

fn step(step: &Step) -> Value {
    let id = format!("{}:{}", step.server, step.thread);
    match &step.told {
        Told::Unpin => json!([id, "unpin"]),
        Told::Unsettle => json!([id, "unsettle"]),
        Told::Unsnooze => json!([id, "unsnooze"]),
        Told::Settle => json!([id, "settle"]),
        Told::Pin(key) => json!([id, "pin", key]),
        Told::PinTop => json!([id, "pin", null]),
        Told::PinnedKey(key) => json!([id, "pinned", key]),
        Told::ActiveKey(key) => json!([id, "active", key]),
        Told::Group(groups) => json!([id, "group", groups.0.as_ref().map(|group| &group.id)]),
    }
}

#[test]
fn a_drop_in_the_short_list_goes_where_the_fork_has_it() {
    let said = include_str!("../upstream/expected/short_drag.json");
    let said: Value = serde_json::from_str(said).expect("recorded answers");
    let mut wrong = Vec::new();
    let mut dropped = 0;
    for (number, one) in list(&said, "worlds").iter().enumerate() {
        let items: Vec<Item> = list(one, "items").iter().map(item).collect();
        let mut servers: BTreeMap<&str, Vec<Arc<ThreadRow>>> = BTreeMap::new();
        for (name, said) in one["rows"].as_object().expect("rows") {
            let (server, id) = name.split_once(':').expect("a name");
            let rows = servers.entry(server).or_default();
            rows.push(Arc::new(row(id, said)));
        }
        let every: Vec<(&str, &[Arc<ThreadRow>])> = servers
            .iter()
            .map(|(server, rows)| (*server, &rows[..]))
            .collect();
        let placed = |name: &str| {
            let (server, id) = name.split_once(':').expect("a name");
            let (server, rows) = servers.get_key_value(server).expect("a server");
            let row = rows.iter().find(|row| row.id == id).expect("a row");
            Placed { server, row }
        };
        let pinned = texts(&one["pinned"]);
        let pinned: Vec<Placed<'_>> = pinned.iter().map(|name| placed(name)).collect();
        let world = World {
            items: &items,
            pinned_open: one["pinnedOpen"] == true,
            idle_open: one["idleOpen"] == true,
            pinned: &pinned,
            every: &every,
            writable: |server: &str| server != "x",
            grouping: |server: &str| server != "n",
        };
        let groups = texts(&one["pinnedGroups"]);
        let needs = texts(&one["needs"]);
        let expected: HashMap<(&str, &str), Vec<Value>> = { list(one, "expected").iter() }
            .map(|it| {
                let it = it.as_array().expect("an answer");
                let name = |at: usize| it[at].as_str().expect("a name");
                ((name(0), name(1)), it[2..].to_vec())
            })
            .collect();
        dropped += expected.len();
        for from in &items {
            for over in list(one, "items")
                .iter()
                .filter(|over| over["hidden"] != true)
            {
                let over = over["marker"].as_str().or(over["key"].as_str());
                let over = over.expect("a name");
                let (from, found) = match from {
                    Item::Group {
                        name,
                        section: Section::Pinned | Section::Active,
                        ..
                    } => {
                        let next = world.drop_group(&groups, name, &at(over));
                        (name, next.map(|(_, next)| vec![json!(next)]))
                    }
                    Item::Thread {
                        name,
                        section,
                        hidden: false,
                        ..
                    } if !needs.contains(name) => {
                        let moved = placed(name);
                        let to = |id: &str| {
                            let mut items = items.iter();
                            items
                                .any(|item| item.group() == Some(id))
                                .then(|| group(id))
                        };
                        let found = world.drop_thread(moved, name, &at(over), to);
                        let found = found.map(|it| {
                            let to = SECTIONS.iter().find(|(_, one)| *one == it.target.section);
                            let word = verb(*section, moved.row.pinned, &it.target);
                            vec![
                                json!(to.map(|(name, _)| *name)),
                                json!(it.target.group),
                                json!(it.target.rows),
                                json!(it.steps.iter().map(step).collect::<Vec<_>>()),
                                json!(word.map(|word| format!("{word:?}").to_lowercase())),
                            ]
                        });
                        (name, found)
                    }
                    _ => continue,
                };
                let want = expected.get(&(from.as_str(), over));
                if found.as_ref() != want {
                    wrong.push(format!(
                        "world {number}: {from} over {over}: {found:?}, not {want:?}"
                    ));
                }
            }
        }
    }
    assert!(dropped > 1000, "too few drops were recorded: {dropped}");
    let some = wrong[..wrong.len().min(12)].join("\n");
    assert!(wrong.is_empty(), "{} differ:\n{some}", wrong.len());
}
