//! The short thread list under the mouse: rows and headings of groups taken to another place.

use rune::Runtime;
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::{SIZE, scenes};
use talia_native_client::{Action, Event, News, Store};

use crate::forks::side_faults::{item, request};
use crate::threads::choose;
use crate::window::actions;
use crate::{scene_with, settle};

pub(crate) fn short(name: &str) -> (Runtime<App>, tempfile::TempDir) {
    short_in(name, SIZE, || scenes::NOW)
}

pub(crate) fn short_in(
    name: &str,
    size: (f32, f32),
    clock: fn() -> i64,
) -> (Runtime<App>, tempfile::TempDir) {
    let folder = tempfile::tempdir().expect("a folder");
    let chosen = json!({"sidebarThreadList": "short"}).to_string();
    std::fs::write(folder.path().join("preferences.json"), chosen).expect("the choice");
    let mut runtime = scene_with(folder.path().to_owned(), name, size, clock);
    // A scene's screen reads no file by itself.
    let main = runtime.state.main_mut().expect("the main screen");
    main.load_preferences(Store::new(folder.path().to_owned()));
    settle(&mut runtime);
    assert!(runtime.find("short-list").is_some(), "the short list");
    (runtime, folder)
}

/// The list from the top: each heading by its words, each row by its thread.
fn listed(runtime: &Runtime<App>) -> Vec<(String, [f32; 4])> {
    let elements = runtime.elements().into_iter();
    let mut found: Vec<(String, [f32; 4])> = elements
        .filter(|one| one.path.contains("short-list") && !one.exiting)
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
            // One that went across the others goes by another name each time (`t3~1`).
            let name = name.split('~').next().unwrap_or_default().to_owned();
            Some((name, one.rect))
        })
        .collect();
    found.sort_by(|a, b| a.1[1].total_cmp(&b.1[1]));
    found.dedup_by(|a, b| a.0 == b.0);
    found
}

pub(crate) fn names(runtime: &Runtime<App>) -> Vec<String> {
    listed(runtime).into_iter().map(|(name, _)| name).collect()
}

pub(crate) fn rect(runtime: &Runtime<App>, name: &str) -> [f32; 4] {
    let all = listed(runtime);
    let found = all.iter().find(|(one, _)| one == name);
    found.unwrap_or_else(|| panic!("no {name}: {all:?}")).1
}

/// The first row under a heading.
pub(crate) fn under(runtime: &Runtime<App>, heading: &str) -> String {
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
    // It is the open thread, which a closed section shows under its heading.
    assert_eq!(under(&runtime, "section-Settled"), thread);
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
    runtime.frame(1.0 / 60.0);
    // It goes from the pointer to its place, and does not come as something new.
    let heading = |runtime: &Runtime<App>| {
        // The place it has in the list, and in that itself.
        let own = "/group-pinned-g-lamps".repeat(2);
        let mut all = runtime.elements().into_iter();
        let one = all.find(|one| !one.exiting && one.path.ends_with(&own));
        let one = one.expect("the pinned heading");
        (one.rect, one.opacity)
    };
    let (seen, whole) = heading(&runtime);
    settle(&mut runtime);
    let (place, _) = heading(&runtime);
    assert!(
        (whole - 1.0).abs() < 0.01 && seen[1] < place[1],
        "{seen:?} to {place:?}"
    );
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

pub(crate) fn heading_menu(runtime: &mut Runtime<App>, heading: &str) {
    let [x, y, w, h] = rect(runtime, heading);
    runtime.secondary_down(x + w / 2.0, y + h / 2.0);
    runtime.secondary_up(x + w / 2.0, y + h / 2.0);
    settle(runtime);
}

#[test]
fn a_group_is_pinned_and_unpinned_whole_from_its_menu() {
    let (mut runtime, folder) = short("thread-groups");
    let kept = || Store::new(folder.path().to_owned()).short_list();
    let main = runtime.state.main_mut().expect("the main screen");
    main.keep_preference("confirmThreadUnpin", true.into());
    heading_menu(&mut runtime, "group-active-g-lamps");
    choose(&mut runtime, "Pin group");
    assert_eq!(kept().pinned_groups, Some(vec!["g-lamps".to_owned()]));
    assert_eq!(names(&runtime)[1], "group-pinned-g-lamps");

    heading_menu(&mut runtime, "group-pinned-g-lamps");
    choose(&mut runtime, "Unpin group");
    // Asked first, and no is no.
    runtime.click("thread-group-cancel");
    settle(&mut runtime);
    assert_eq!(kept().pinned_groups, Some(vec!["g-lamps".to_owned()]));
    heading_menu(&mut runtime, "group-pinned-g-lamps");
    choose(&mut runtime, "Unpin group");
    crate::threads::wait_out_a_double_click(&mut runtime);
    runtime.click("thread-group-confirm");
    settle(&mut runtime);
    assert_eq!(kept().pinned_groups, Some(Vec::new()));
    assert!(names(&runtime).contains(&"group-active-g-lamps".to_owned()));
    assert!(told(&runtime).is_empty(), "no server is told");
}

/// The words on the row of a thread.
fn words(runtime: &Runtime<App>, thread: &str) -> Vec<String> {
    let [x, y, w, h] = rect(runtime, thread);
    let elements = runtime.elements().into_iter();
    elements
        .filter(|one| {
            let [ox, oy, ow, oh] = one.rect;
            ox >= x && oy >= y && ox + ow <= x + w + 1.0 && oy + oh <= y + h + 1.0
        })
        .filter_map(|one| one.text.clone())
        .collect()
}

#[test]
fn a_row_says_what_is_asked_in_the_requests_words() {
    let (mut runtime, _folder) = short("thread-groups");
    runtime.update(|app, tx| {
        talia_native::app::poll(app, 0.0, tx);
    });
    settle(&mut runtime);
    let number = actions(&runtime).iter().rev().find_map(|one| match one {
        Action::Follow { number, follow }
            if follow.method == "orchestration.subscribeThread"
                && follow.payload["threadId"] == "t3" =>
        {
            Some(*number)
        }
        _ => None,
    });
    let number = number.expect("the thread that asks is followed");
    let asks = item(
        "ask",
        "approval_request",
        json!({"requestId": "ask", "requestKind": "command", "prompt": "rm -r tide-tables"}),
    );
    let snapshot = json!({"kind": "snapshot", "snapshotSequence": 100, "projection": {
        "runs": [{"id": "run", "status": "running", "startedAt": "2026-12-21T10:00:00.000Z"}],
        "turnItems": [asks],
        "visibleTurnItems": [{"position": 0, "visibility": "local", "sourceThreadId": "t3",
            "sourceItemId": "ask", "item": asks}],
        "runtimeRequests": [request("ask", "command", "pending")],
    }});
    let has = |runtime: &Runtime<App>| {
        let words = words(runtime, "t3");
        assert!(!words.is_empty(), "the row's words are found");
        words.iter().any(|one| one.contains("rm -r tide-tables"))
    };
    assert!(!has(&runtime));
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Streamed {
            number,
            news: News::Values(vec![snapshot]),
        });
    });
    settle(&mut runtime);
    assert!(has(&runtime), "{:?}", words(&runtime, "t3"));
}
