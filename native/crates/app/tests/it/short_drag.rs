//! The short thread list under the mouse: rows and headings of groups taken to another place.

use rune::Runtime;
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::{SIZE, scenes};
use talia_native_client::{Action, Store};

use crate::window::actions;
use crate::{scene_with, settle};

fn short(name: &str) -> (Runtime<App>, tempfile::TempDir) {
    let folder = tempfile::tempdir().expect("a folder");
    let chosen = json!({"sidebarThreadList": "short"}).to_string();
    std::fs::write(folder.path().join("preferences.json"), chosen).expect("the choice");
    let runtime = scene_with(folder.path().to_owned(), name, SIZE, || scenes::NOW);
    assert!(runtime.find("short-list").is_some(), "the short list");
    (runtime, folder)
}

/// The list from the top: each heading by its words, each row by its thread.
fn listed(runtime: &Runtime<App>) -> Vec<(String, [f32; 4])> {
    let elements = runtime.elements().into_iter();
    let mut found: Vec<(String, [f32; 4])> = elements
        .filter(|one| one.path.contains("short-list"))
        .filter_map(|one| {
            let mut parts = one.path.rsplit('/');
            let last = parts.next()?;
            let name = if last == "card" {
                parts.next()?.to_owned()
            } else if last.starts_with("section-") || last.starts_with("group-") {
                last.to_owned()
            } else {
                return None;
            };
            Some((name, one.rect))
        })
        .collect();
    found.sort_by(|a, b| a.1[1].total_cmp(&b.1[1]));
    found.dedup_by(|a, b| a.0 == b.0);
    found
}

fn names(runtime: &Runtime<App>) -> Vec<String> {
    listed(runtime).into_iter().map(|(name, _)| name).collect()
}

fn rect(runtime: &Runtime<App>, name: &str) -> [f32; 4] {
    let all = listed(runtime);
    let found = all.iter().find(|(one, _)| one == name);
    found.unwrap_or_else(|| panic!("no {name}: {all:?}")).1
}

/// The first row under a heading.
fn under(runtime: &Runtime<App>, heading: &str) -> String {
    let all = names(runtime);
    let at = all.iter().position(|name| name == heading);
    let at = at.unwrap_or_else(|| panic!("no {heading}: {all:?}"));
    all[at + 1].clone()
}

fn told(runtime: &Runtime<App>) -> Vec<(String, String, Value)> {
    let calls = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { call, .. } => {
            let said = |name: &str| call.payload[name].as_str().map(str::to_owned);
            let group = call.payload["group"]["id"].clone();
            Some((said("type")?, said("threadId")?, group))
        }
        _ => None,
    });
    calls.collect()
}

/// Takes a row or a heading by its middle to a height of the window, and holds it there.
fn hold(runtime: &mut Runtime<App>, from: &str, to: f32) -> f32 {
    let [x, y, _, h] = rect(runtime, from);
    let x = x + 40.0;
    runtime.pointer_move(x, y + h / 2.0);
    runtime.pointer_down(x, y + h / 2.0);
    runtime.frame(1.0 / 60.0);
    for step in [0.2, 0.6, 1.0] {
        let middle = y + h / 2.0;
        runtime.pointer_move(x, middle + (to - middle) * step);
        settle(runtime);
    }
    x
}

fn middle([_, y, _, h]: [f32; 4]) -> f32 {
    y + h / 2.0
}

#[test]
fn a_row_dragged_onto_settled_is_settled_at_once() {
    let (mut runtime, _folder) = short("thread-groups");
    let thread = under(&runtime, "section-Idle");
    let to = middle(rect(&runtime, "section-Settled"));
    let x = hold(&mut runtime, &thread, to);
    assert!(told(&runtime).is_empty(), "nothing before it is let go");
    runtime.pointer_up(x, to);
    settle(&mut runtime);
    assert_eq!(
        told(&runtime),
        [("thread.settle".into(), thread.clone(), Value::Null)]
    );
    assert!(!names(&runtime).contains(&thread), "{:?}", names(&runtime));
}

#[test]
fn a_row_dragged_over_the_rows_of_a_group_joins_it() {
    let (mut runtime, _folder) = short("thread-groups");
    let thread = under(&runtime, "section-Idle");
    let to = middle(rect(&runtime, &under(&runtime, "group-active-g-lamps")));
    let x = hold(&mut runtime, &thread, to);
    // The list has made room for it there already.
    let all = names(&runtime);
    let place = |name: &str| all.iter().position(|one| one == name);
    assert!(
        place(&thread) < place("section-Idle"),
        "{thread} has its room in the group: {all:?}"
    );
    runtime.pointer_up(x, to);
    settle(&mut runtime);
    let group = json!("g-lamps");
    assert_eq!(told(&runtime), [("thread.group.set".into(), thread, group)]);
}

#[test]
fn a_heading_dragged_to_the_top_is_pinned_on_this_device_alone() {
    let (mut runtime, folder) = short("thread-groups");
    let top = listed(&runtime)[0].1[1];
    let x = hold(&mut runtime, "group-active-g-lamps", top - 4.0);
    runtime.pointer_up(x, top - 4.0);
    settle(&mut runtime);
    assert!(told(&runtime).is_empty(), "no server is told");
    let all = names(&runtime);
    assert_eq!(
        all[..2],
        ["section-Pinned", "group-pinned-g-lamps"],
        "{all:?}"
    );
    let kept = Store::new(folder.path().to_owned()).short_list();
    assert_eq!(kept.pinned_groups, Some(vec!["g-lamps".to_owned()]));
}

#[test]
fn a_row_let_go_where_it_was_changes_nothing() {
    let (mut runtime, _folder) = short("thread-groups");
    let before = names(&runtime);
    let thread = under(&runtime, "section-Idle");
    let to = middle(rect(&runtime, &thread)) + 10.0;
    let x = hold(&mut runtime, &thread, to);
    runtime.pointer_up(x, to);
    settle(&mut runtime);
    assert!(told(&runtime).is_empty());
    assert_eq!(names(&runtime), before);
}

#[test]
fn a_row_the_app_places_itself_is_not_sorted() {
    let (mut runtime, _folder) = short("thread-groups");
    let all = names(&runtime);
    let own = ["section-Needs you", "section-Working"];
    let own: Vec<&str> = own
        .into_iter()
        .filter(|one| all.iter().any(|it| it == one))
        .collect();
    assert!(!own.is_empty(), "{all:?}");
    for heading in own {
        let thread = under(&runtime, heading);
        let to = middle(rect(&runtime, "section-Settled"));
        let x = hold(&mut runtime, &thread, to);
        runtime.pointer_up(x, to);
        settle(&mut runtime);
        assert!(told(&runtime).is_empty(), "{thread} of {heading}");
    }
}
