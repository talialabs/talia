//! Groups of threads: their entries in a row's menu and the window about a group.

use rune::{ElementInfo, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use std::sync::Arc;
use talia_native::app::App;
use talia_native::app::settings::Page;
use talia_native_client::shell::{Section, ThreadRow, ThreadState};
use talia_native_client::thread_groups::Member;
use talia_native_client::{Action, Event, Refusal, Store};
use talia_native_testing::Home;

use crate::one_list::{serve, started};
use crate::server::until;
use crate::starts::press_beside;
use crate::threads::{asked, choose, right_click, wait_out_a_double_click};
use crate::tidy::{answer_for, pick, picked};
use crate::window::{actions, main_of, toast, toasted};
use crate::{enter, scene, scene_with, settle};
use talia_native::{SIZE, scenes};

/// A scene with groups and files of its own: a heading that is turned is kept on the device.
fn apart(name: &str) -> (Runtime<App>, tempfile::TempDir) {
    let folder = tempfile::tempdir().expect("a folder");
    let runtime = scene_with(folder.path().to_owned(), name, SIZE, || scenes::NOW);
    (runtime, folder)
}

/// The commands that were sent, without their ids.
fn sent(runtime: &Runtime<App>) -> Vec<Value> {
    let calls = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { call, .. } if call.payload["type"] == "thread.group.set" => {
            let mut payload = call.payload.clone();
            payload.as_object_mut()?.remove("commandId");
            Some(payload)
        }
        _ => None,
    });
    calls.collect()
}

fn answer(runtime: &mut Runtime<App>, answer: Result<Value, Refusal>) {
    let (number, _) = asked(runtime, "orchestration.dispatchCommand").expect("a command");
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Answered { number, answer });
    });
    settle(runtime);
}

fn entries(runtime: &Runtime<App>) -> Vec<String> {
    (runtime.elements().iter())
        .filter(|one| one.role == "menuitem")
        .filter_map(|one| one.accessible_name.clone())
        .collect()
}

fn dialog_open(runtime: &Runtime<App>) -> bool {
    runtime.find("thread-group-dialog").is_some()
}

fn refusal() -> Result<Value, Refusal> {
    Err(Refusal {
        tag: String::new(),
        text: "It is away.".into(),
    })
}

#[test]
fn a_server_with_groups_off_offers_none() {
    let mut runtime = scene("tools");
    right_click(&mut runtime, "t1");
    let offered = entries(&runtime);
    assert!(
        offered.iter().any(|entry| entry == "Rename…"),
        "{offered:?}"
    );
    assert!(
        !offered
            .iter()
            .any(|entry| entry.contains("group") || entry == "Organize"),
        "{offered:?}"
    );
}

#[test]
fn a_thread_is_put_into_a_new_group_from_its_menu() {
    let (mut runtime, _folder) = apart("thread-groups");
    right_click(&mut runtime, "t1");
    choose(&mut runtime, "Add to group…");
    assert!(dialog_open(&runtime));
    enter(&mut runtime, "Fog");
    settle(&mut runtime);
    let commands = sent(&runtime);
    assert_eq!(commands.len(), 1, "{commands:?}");
    assert_eq!(commands[0]["threadId"], "t1");
    assert_eq!(commands[0]["group"]["name"], "Fog");
    assert_eq!(commands[0]["expectedGroup"], Value::Null);

    // It stays for another try until the server has taken it.
    answer(&mut runtime, refusal());
    assert!(dialog_open(&runtime));
    assert_eq!(
        toasted(&runtime),
        toast("Some threads could not be updated", "It is away.")
    );
    runtime.click("thread-group-confirm");
    settle(&mut runtime);
    assert_eq!(sent(&runtime).len(), 2);
    answer(&mut runtime, Ok(json!({})));
    assert!(!dialog_open(&runtime));
}

#[test]
fn a_thread_joins_a_group_there_is_and_leaves_it() {
    let (mut runtime, _folder) = apart("thread-group-add");
    // The name as it is typed is that group's, so it is that one and not another of its name.
    enter(&mut runtime, "harbour");
    settle(&mut runtime);
    assert_eq!(
        sent(&runtime),
        [json!({"type": "thread.group.set", "threadId": "t1",
                "group": {"id": "g-harbour", "name": "Harbour"}, "expectedGroup": null})]
    );
    answer(&mut runtime, Ok(json!({})));
    assert!(!dialog_open(&runtime));

    right_click(&mut runtime, "t3");
    choose(&mut runtime, "Organize");
    choose(&mut runtime, "Remove from group");
    assert_eq!(
        sent(&runtime).last(),
        Some(
            &json!({"type": "thread.group.set", "threadId": "t3", "group": null,
                     "expectedGroup": {"id": "g-lamps", "name": "Lamps"}})
        )
    );
}

#[test]
fn a_group_is_renamed_for_every_thread_in_it() {
    let (mut runtime, _folder) = apart("thread-group-edit");
    // The old name is there to be written over.
    for _ in 0.."Lamps".len() {
        runtime.key(KeyEvent::from(Key::Backspace));
    }
    enter(&mut runtime, "Wicks");
    settle(&mut runtime);
    let commands = sent(&runtime);
    let threads: Vec<&Value> = commands.iter().map(|one| &one["threadId"]).collect();
    assert_eq!(threads, ["t2", "t3"]);
    for command in &commands {
        assert_eq!(command["group"], json!({"id": "g-lamps", "name": "Wicks"}));
        assert_eq!(command["expectedGroup"]["name"], "Lamps");
    }
}

#[test]
fn a_group_gets_an_icon_in_a_colour_and_loses_it() {
    let (mut runtime, _folder) = apart("thread-group-edit");
    let click = |runtime: &mut Runtime<App>, key: &str| {
        runtime.click(key);
        settle(runtime);
    };
    assert!(runtime.find("group-icon-remove").is_none());
    click(&mut runtime, "group-glyph0-kanban");
    click(&mut runtime, "group-color-rose");
    assert!(runtime.find("group-icon-remove").is_some());
    click(&mut runtime, "thread-group-confirm");
    let commands = sent(&runtime);
    assert_eq!(commands.len(), 2);
    for command in &commands {
        assert_eq!(
            command["group"]["icon"],
            json!({"kind": "lucide", "name": "kanban", "color": "rose"})
        );
    }

    let (mut runtime, _folder) = apart("thread-group-edit");
    click(&mut runtime, "group-glyph0-kanban");
    click(&mut runtime, "group-icon-remove");
    click(&mut runtime, "thread-group-confirm");
    assert_eq!(
        sent(&runtime)[0]["group"],
        json!({"id": "g-lamps", "name": "Lamps"})
    );
}

#[test]
fn the_dialog_of_a_group_names_its_field_and_closes_in_the_corner() {
    let (mut runtime, _folder) = apart("thread-group-edit");
    let elements = runtime.elements();
    let rect = |what: &dyn Fn(&ElementInfo) -> bool| {
        let found = elements.iter().find(|one| what(one));
        found.expect("it is drawn").rect
    };
    let word = |word: &'static str| rect(&|one| one.text.as_deref() == Some(word));
    let key = |key: &'static str| rect(&|one| one.key.as_deref() == Some(key));
    let name = word("Name");
    assert!(name[1] < word("Preview")[1]);
    // The kinds of icon have the width of the dialog.
    let [_, _, wide, _] = key("group-icon-kind");
    assert_eq!(wide.to_bits(), key("group-icon-preview")[2].to_bits());
    // What scrolls ends well above the word under it.
    let [_, top, _, high] = key("group-icon-pane");
    assert!(word("Color")[1] - top - high > 13.0);
    let [x, y, w, _] = key("thread-group-dialog");
    let [left, top, size, _] = key("thread-group-close");
    assert!((x + w - left - size - 8.0).abs() < 1.5 && (top - y - 8.0).abs() < 1.5);
    runtime.click("thread-group-close");
    settle(&mut runtime);
    assert!(!dialog_open(&runtime));
    assert!(sent(&runtime).is_empty());
}

#[test]
fn a_press_beside_the_dialog_of_a_group_closes_it_only_while_nothing_is_changed() {
    let write = |runtime: &mut Runtime<App>, key: Key| {
        runtime.key(KeyEvent::from(key));
        settle(runtime);
    };
    for name in ["thread-group-add", "thread-group-edit"] {
        // Another window: its field stands under a name, that of the one before did not.
        crate::still::forget();
        let (mut runtime, _folder) = apart(name);
        write(&mut runtime, Key::Text("s".to_owned()));
        press_beside(&mut runtime);
        assert!(dialog_open(&runtime), "{name}: what is typed is lost");
        // The press left the field.
        let field = { runtime.elements().into_iter() }
            .filter_map(|one| one.key)
            .find(|key| key.starts_with("thread-group-name-"));
        runtime.click(&field.expect("its field"));
        write(&mut runtime, Key::End);
        write(&mut runtime, Key::Backspace);
        press_beside(&mut runtime);
        assert!(!dialog_open(&runtime), "{name}: it stays");
        assert!(sent(&runtime).is_empty());
    }
}

/// The headings of the list, as they are said.
fn headings(runtime: &Runtime<App>) -> Vec<String> {
    (runtime.elements().iter())
        .filter(|one| one.role == "button")
        .filter_map(|one| one.accessible_name.clone())
        .filter(|name| name.starts_with("Lamps") || name.starts_with("Harbour,"))
        .collect()
}

fn drawn(runtime: &Runtime<App>, thread: &str) -> Option<[f32; 4]> {
    let card = format!("{thread}/card");
    let elements = runtime.elements();
    let found = elements.iter().find(|one| one.path.ends_with(&card));
    found.map(|one| one.rect)
}

#[test]
fn a_group_stands_under_its_heading_and_closes() {
    let (mut runtime, _folder) = apart("thread-groups");
    assert_eq!(headings(&runtime), ["Lamps, 2", "Harbour, 1"]);
    // Its threads stand in from the edge, one below the other.
    let [outside, ..] = drawn(&runtime, "t1").expect("the thread in no group");
    let [x, first, ..] = drawn(&runtime, "t2").expect("the first of the group");
    let [_, second, ..] = drawn(&runtime, "t3").expect("the second of the group");
    assert!(
        x > outside && second > first,
        "{x} {outside} {first} {second}"
    );

    runtime.click("group-active-g-lamps");
    settle(&mut runtime);
    assert_eq!(drawn(&runtime, "t2"), None);
    assert_eq!(drawn(&runtime, "t3"), None);
    // Closed, it says what of its threads is the most urgent.
    assert_eq!(headings(&runtime)[0], "Lamps, 2, Approval");

    runtime.click("group-active-g-lamps");
    settle(&mut runtime);
    assert!(drawn(&runtime, "t2").is_some());
    assert_eq!(headings(&runtime)[0], "Lamps, 2");
}

#[test]
fn the_keys_pass_over_the_threads_of_a_closed_group() {
    let (mut runtime, _folder) = apart("thread-groups");
    let shown = |runtime: &Runtime<App>| {
        let main = runtime.state.main().expect("the main screen");
        main.thread_id().map(str::to_owned)
    };
    assert_eq!(shown(&runtime).as_deref(), Some("t1"));
    runtime.click("group-active-g-lamps");
    settle(&mut runtime);
    crate::keyboard::step(&mut runtime, false);
    // The list is t1, the closed "Lamps", t4, then "Harbour" with t5.
    assert_eq!(shown(&runtime).as_deref(), Some("t4"));
}

#[test]
fn a_group_is_taken_apart_from_its_heading() {
    let (mut runtime, _folder) = apart("thread-groups");
    heading_menu(&mut runtime, "Lamps, 2");
    choose(&mut runtime, "Ungroup threads");
    assert!(dialog_open(&runtime));
    // Not by a press that comes with the one that opened it.
    runtime.click("thread-group-confirm");
    settle(&mut runtime);
    assert!(sent(&runtime).is_empty());
    crate::threads::wait_out_a_double_click(&mut runtime);
    runtime.click("thread-group-confirm");
    settle(&mut runtime);
    let commands = sent(&runtime);
    let threads: Vec<&Value> = commands.iter().map(|one| &one["threadId"]).collect();
    assert_eq!(threads, ["t2", "t3"]);
    assert!(commands.iter().all(|one| one["group"] == Value::Null));
}

#[test]
fn labs_warns_once_and_then_has_the_switches_that_work() {
    let (mut runtime, _folder) = apart("thread-groups");
    let open = |runtime: &mut Runtime<App>| {
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            main.open_settings(Page::Labs);
        });
        settle(runtime);
    };
    open(&mut runtime);
    assert!(runtime.find("labs-warning").is_some());
    assert!(runtime.find("set-thread-groups").is_none());
    runtime.click("labs-back");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).settings_page(), Some(Page::General));

    open(&mut runtime);
    runtime.click("labs-accept");
    settle(&mut runtime);
    for switch in [
        "set-thread-groups",
        "set-workflows-beta",
        "set-mcp-gateway-beta",
    ] {
        assert!(runtime.find(switch).is_some(), "{switch}");
    }
    open(&mut runtime);
    assert!(runtime.find("labs-warning").is_none());

    runtime.click("set-thread-groups");
    settle(&mut runtime);
    let (_, change) = asked(&runtime, "server.updateSettings").expect("a change");
    assert_eq!(change.payload["patch"]["threadGroupsEnabled"], false);
}

#[test]
fn labs_has_fast_worktree_checkout_only_for_a_server_that_can_clone() {
    let (mut runtime, _folder) = apart("thread-groups");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_settings(Page::Labs);
    });
    settle(&mut runtime);
    runtime.click("labs-accept");
    settle(&mut runtime);
    assert!(runtime.find("set-worktree-fast-checkout").is_none());

    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut config = main.server_config().value().clone();
        config["environment"]["capabilities"]["fastWorktreeCheckout"] = true.into();
        main.set_config(&config);
    });
    settle(&mut runtime);
    runtime.click("set-worktree-fast-checkout");
    settle(&mut runtime);
    let (_, change) = asked(&runtime, "server.updateSettings").expect("a change");
    assert_eq!(change.payload["patch"]["fastWorktreeCheckout"], true);
}

/// The commands of a type, by the thread each is about.
fn about(runtime: &Runtime<App>, kind: &str) -> Vec<String> {
    let calls = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { call, .. } if call.payload["type"] == kind => {
            call.payload["threadId"].as_str().map(str::to_owned)
        }
        _ => None,
    });
    calls.collect()
}

fn heading(runtime: &Runtime<App>, name: &str) -> Option<[f32; 4]> {
    let elements = runtime.elements();
    let found = elements
        .iter()
        .find(|one| one.accessible_name.as_deref() == Some(name));
    found.map(|one| one.rect)
}

fn heading_menu(runtime: &mut Runtime<App>, name: &str) {
    let [x, y, w, h] = heading(runtime, name).expect("the heading");
    runtime.secondary_down(x + w / 2.0, y + h / 2.0);
    runtime.secondary_up(x + w / 2.0, y + h / 2.0);
    settle(runtime);
}

#[test]
fn a_heading_acts_on_every_thread_under_it() {
    let (mut runtime, _folder) = apart("thread-groups");
    heading_menu(&mut runtime, "Lamps, 2");
    assert_eq!(
        entries(&runtime),
        [
            "New thread in group",
            "Pin group",
            "Settle group",
            "Snooze group",
            "Edit group",
            "Ungroup threads"
        ]
    );
    choose(&mut runtime, "Pin group");
    // Each pin goes to the top, so the last is pinned first.
    assert_eq!(about(&runtime, "thread.pin"), ["t3", "t2"]);

    heading_menu(&mut runtime, "Lamps, 2");
    choose(&mut runtime, "Settle group");
    assert_eq!(about(&runtime, "thread.settle"), ["t2", "t3"]);
}

#[test]
fn a_new_thread_from_a_heading_starts_in_its_group() {
    let (mut runtime, _folder) = apart("thread-groups");
    heading_menu(&mut runtime, "Lamps, 2");
    choose(&mut runtime, "New thread in group");
    settle(&mut runtime);
    enter(&mut runtime, "Trim the wick");
    settle(&mut runtime);
    let (_, launch) = asked(&runtime, "orchestration.launchThread").expect("a launch");
    assert_eq!(launch.payload["group"]["id"], "g-lamps");
}

/// The machine's switch is off by now: the thread starts in no group, and the page names none.
#[test]
fn a_new_thread_names_no_group_where_the_groups_are_off() {
    let (mut runtime, _folder) = apart("thread-groups");
    heading_menu(&mut runtime, "Lamps, 2");
    choose(&mut runtime, "New thread in group");
    settle(&mut runtime);
    let named = |runtime: &Runtime<App>| {
        let elements = runtime.elements().into_iter();
        let mut texts = elements.filter_map(|one| one.text.clone());
        texts.any(|text| text == "In group Lamps")
    };
    assert!(named(&runtime));
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut config = main.server_config().value().clone();
        config["settings"]["threadGroupsEnabled"] = json!(false);
        main.set_config(&config);
    });
    settle(&mut runtime);
    assert!(!named(&runtime));
}

#[test]
fn with_groups_the_numbers_beside_the_rows_count_as_the_list_is_drawn() {
    let (mut runtime, _folder) = apart("thread-groups");
    runtime.update(|app, tx| app.hold_modifiers(crate::keyboard::primary(), tx));
    settle(&mut runtime);
    runtime.update(|app, _| {
        let now = app.time();
        app.hints_due(now + 300);
    });
    settle(&mut runtime);
    let number = |runtime: &Runtime<App>, thread| runtime.state.row_hint("", thread);
    let key = |number: usize| {
        let key = if cfg!(target_os = "macos") {
            "⌘"
        } else {
            "Ctrl+"
        };
        Some(format!("{key}{number}"))
    };
    // The groups are drawn above the rest: Lamps (t2, t3), Harbour (t5), then t1 and t4.
    for (at, thread) in ["t2", "t3", "t5", "t1", "t4"].into_iter().enumerate() {
        assert_eq!(number(&runtime, thread), key(at + 1), "{thread}");
    }
    // And the numbers that are drawn run down the list in that order.
    let elements = runtime.elements();
    let mut drawn: Vec<(f32, String)> = (elements.iter())
        .filter(|one| one.key.as_deref() == Some("jump-hint"))
        .filter_map(|cap| {
            let [x, y, w, h] = cap.rect;
            let inside = |at: [f32; 4]| at[0] >= x && at[1] >= y && at[0] < x + w && at[1] < y + h;
            let text = elements.iter().filter(|one| inside(one.rect));
            let mut text = text.filter_map(|one| one.text.clone());
            Some((
                y,
                text.find(|text| text.starts_with("Ctrl+") || text.starts_with('⌘'))?,
            ))
        })
        .collect();
    drawn.sort_by(|a, b| a.0.total_cmp(&b.0));
    let drawn: Vec<Option<String>> = drawn.into_iter().map(|(_, text)| Some(text)).collect();
    assert_eq!(drawn, (1..=5).map(key).collect::<Vec<_>>());
    // A closed group's threads have no key, and those below move up.
    runtime.click("group-active-g-lamps");
    settle(&mut runtime);
    assert_eq!(number(&runtime, "t2"), None);
    assert_eq!(number(&runtime, "t5"), key(1));
    assert_eq!(number(&runtime, "t4"), key(3));
}

#[test]
fn a_group_that_is_all_settled_keeps_its_heading() {
    let (mut runtime, _folder) = apart("thread-groups");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut shell = (*main.view.shell).clone();
        for row in &mut shell.threads {
            if row.id == "t5" {
                let row = std::sync::Arc::make_mut(row);
                row.settled = true;
                row.section = talia_native_client::shell::Section::Settled;
            }
        }
        main.view.shell = std::sync::Arc::new(shell);
    });
    settle(&mut runtime);
    runtime.click("Settled");
    settle(&mut runtime);
    let said = headings(&runtime);
    assert!(
        said.iter().any(|one| one.starts_with("Harbour, 1")),
        "{said:?}"
    );
}

/// The type, thread and group of every command that was sent.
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

/// Drags the element of one key onto that of another, and lets it go.
fn drag(runtime: &mut Runtime<App>, from: &str, onto: &str) {
    assert!(carry(runtime, from, onto), "no room at {onto}");
}

/// The same; whether the list made room there.
fn carry(runtime: &mut Runtime<App>, from: &str, onto: &str) -> bool {
    let rect = |runtime: &Runtime<App>, key: &str| {
        let elements = runtime.elements();
        let found = elements.iter().find(|one| one.path.ends_with(key));
        found.unwrap_or_else(|| panic!("no {key}")).rect
    };
    let [x, y, _, h] = rect(runtime, from);
    runtime.pointer_down(x + 40.0, y + h / 2.0);
    runtime.frame(1.0 / 60.0);
    // The list may make room for places once a row is lifted.
    runtime.pointer_move(x + 60.0, y + h / 2.0);
    settle(runtime);
    let [_, to, _, height] = rect(runtime, onto);
    let to = to + height / 2.0;
    runtime.pointer_move(x + 40.0, to);
    settle(runtime);
    let place = runtime.state.makes_room();
    runtime.pointer_up(x + 40.0, to);
    settle(runtime);
    place
}

/// The empty space between the last row of the list and the shelves.
const SPACE: &str = "above-shelves";

/// The scene with groups in a window that leaves such a space, its threads changed.
fn with_space(change: impl Fn(&mut ThreadRow)) -> (Runtime<App>, tempfile::TempDir) {
    let folder = tempfile::tempdir().expect("a folder");
    let size = (SIZE.0, 1400.0);
    let path = folder.path().to_owned();
    let mut runtime = scene_with(path, "thread-groups", size, || scenes::NOW);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let shell = Arc::make_mut(&mut main.view.shell);
        for row in &mut shell.threads {
            change(Arc::make_mut(row));
        }
    });
    settle(&mut runtime);
    (runtime, folder)
}

fn settled(row: &mut ThreadRow) {
    row.settled = true;
    row.section = Section::Settled;
}

/// How far down the element of this key is.
fn top(runtime: &Runtime<App>, key: &str) -> f32 {
    let elements = runtime.elements();
    let found = elements.iter().find(|one| one.path.ends_with(key));
    found.unwrap_or_else(|| panic!("no {key}")).rect[1]
}

#[test]
fn a_thread_let_go_in_the_space_below_a_closed_group_does_not_vanish_in_it() {
    let (mut runtime, _folder) = with_space(|row| match row.id.as_str() {
        "t1" => row.pinned = true,
        "t4" => settled(row),
        _ => {}
    });
    runtime.click("group-active-g-harbour");
    settle(&mut runtime);
    assert_eq!(drawn(&runtime, "t5"), None, "the last group is closed");
    drag(&mut runtime, "t1/card", SPACE);
    assert!(top(&runtime, "t1/card") > top(&runtime, "group-active-g-harbour"));
    for _ in 0..4 {
        if asked(&runtime, "orchestration.dispatchCommand").is_some() {
            answer(&mut runtime, Ok(json!({})));
        }
    }
    let kinds = kinds(&runtime, "t1");
    assert!(kinds.iter().any(|kind| kind == "thread.unpin"), "{kinds:?}");
    assert!(
        !kinds.iter().any(|kind| kind == "thread.group.set"),
        "{kinds:?}"
    );
}

#[test]
fn a_settled_thread_let_go_in_the_space_below_the_list_goes_under_the_last_one() {
    // Below a thread in no group, and below the last of an open group.
    for grouped in [false, true] {
        let (mut runtime, _folder) = with_space(|row| match row.id.as_str() {
            "t1" if grouped => {
                let harbour = Member::sample("g-harbour", "Harbour");
                row.group = Some(Arc::new(harbour));
            }
            "t4" => settled(row),
            _ => {}
        });
        runtime.click("Settled");
        settle(&mut runtime);
        let before = headings(&runtime);
        drag(&mut runtime, "t4/card", SPACE);
        assert_eq!(kinds(&runtime, "t4"), ["thread.unsettle"], "{grouped}");
        let at = top(&runtime, "t4/card");
        for above in ["t1/card", "t5/card"] {
            assert!(at > top(&runtime, above), "{grouped}: above {above}");
        }
        assert!(at < top(&runtime, SPACE), "{grouped}: still settled");
        assert_eq!(headings(&runtime), before, "it joined a group");
    }
}

#[test]
fn a_settled_thread_of_a_group_further_up_is_not_taken_below_the_list() {
    let (mut runtime, _folder) = with_space(|row| {
        if row.id == "t3" {
            settled(row);
        }
    });
    for closed in ["Settled", "group-settled-g-lamps"] {
        runtime.click(closed);
        settle(&mut runtime);
    }
    assert!(!carry(&mut runtime, "t3/card", SPACE), "room");
    assert!(kinds(&runtime, "t3").is_empty());
    // It can be dragged all the same.
    drag(&mut runtime, "t3/card", "Drop to pin");
    assert_eq!(kinds(&runtime, "t3"), ["thread.pin"]);
}

/// What is put away steps further back than what only has nothing new, in a group too.
#[test]
fn a_settled_thread_of_a_group_has_the_colour_of_the_other_settled_ones() {
    let (mut runtime, _folder) = with_space(|row| {
        if ["t3", "t4"].contains(&row.id.as_str()) {
            settled(row);
        }
    });
    for closed in ["Settled", "group-settled-g-lamps"] {
        runtime.click(closed);
        settle(&mut runtime);
    }
    runtime.pointer_move(900.0, 400.0);
    settle(&mut runtime);
    let ink = |id: &str| {
        let main = runtime.state.main().expect("the main screen");
        let title = main.view.shell.thread(id).expect("a thread").title.clone();
        let card = format!("{id}/card/");
        let mut all = runtime.elements().into_iter();
        let words = all.find(|one| one.path.contains(&card) && one.text.as_ref() == Some(&title));
        words.expect("its title").text_color
    };
    assert_eq!(ink("t3"), ink("t4"));
    assert_ne!(ink("t2"), ink("t3"), "one that is not settled");
}

#[test]
fn a_thread_dragged_between_the_members_of_a_group_joins_it() {
    let (mut runtime, _folder) = apart("thread-groups");
    drag(&mut runtime, "t4/card", "t3/card");
    // It stands in the group at once, and the server is told its place, then its group.
    assert_eq!(headings(&runtime), ["Lamps, 3", "Harbour, 1"]);
    let first = told(&runtime);
    assert!(
        first
            .iter()
            .any(|(kind, ..)| kind == "thread.active.reorder"),
        "{first:?}"
    );
    answer(&mut runtime, Ok(json!({})));
    let all = told(&runtime);
    let (_, thread, group) = all.last().expect("a command");
    assert_eq!(
        (thread.as_str(), group),
        ("t4", &json!("g-lamps")),
        "{all:?}"
    );
}

#[test]
fn a_thread_dragged_out_of_its_group_leaves_it() {
    let (mut runtime, _folder) = apart("thread-groups");
    drag(&mut runtime, "t2/card", "t4/card");
    assert_eq!(headings(&runtime), ["Lamps, 1", "Harbour, 1"]);
    for _ in 0..3 {
        if asked(&runtime, "orchestration.dispatchCommand").is_some() {
            answer(&mut runtime, Ok(json!({})));
        }
    }
    let all = told(&runtime);
    assert!(
        all.iter()
            .any(|(kind, thread, group)| kind == "thread.group.set"
                && thread == "t2"
                && group.is_null()),
        "{all:?}"
    );
}

#[test]
fn a_heading_takes_its_group_along() {
    let (mut runtime, _folder) = apart("thread-groups");
    drag(
        &mut runtime,
        "group-active-g-lamps",
        "group-active-g-harbour",
    );
    let names = headings(&runtime);
    assert!(names[0].starts_with("Harbour,"), "{names:?}");
    for _ in 0..4 {
        if asked(&runtime, "orchestration.dispatchCommand").is_some() {
            answer(&mut runtime, Ok(json!({})));
        }
    }
    let all = told(&runtime);
    let moved: Vec<&str> = (all.iter())
        .filter(|(kind, ..)| kind == "thread.active.reorder")
        .map(|(_, thread, _)| thread.as_str())
        .collect();
    assert_eq!(moved, ["t2", "t3"], "{all:?}");
}

fn kinds(runtime: &Runtime<App>, thread: &str) -> Vec<String> {
    let told = told(runtime).into_iter();
    told.filter(|it| it.1 == thread).map(|it| it.0).collect()
}

#[test]
fn a_thread_dragged_to_the_settled_ones_is_settled() {
    let (mut runtime, _folder) = apart("thread-groups");
    let shelf = |runtime: &Runtime<App>| {
        let named = runtime.elements().into_iter();
        let mut named = named.filter_map(|one| one.accessible_name);
        named.find(|name| name.starts_with("Settled, "))
    };
    let before = shelf(&runtime);
    drag(&mut runtime, "t4/card", "Settled");
    assert_eq!(kinds(&runtime, "t4"), ["thread.settle"]);
    // It is among them at once.
    let after = shelf(&runtime);
    assert_ne!(before, after, "{after:?}");
}

#[test]
fn a_thread_dragged_to_where_nothing_is_pinned_is_pinned() {
    let (mut runtime, _folder) = apart("thread-groups");
    drag(&mut runtime, "t4/card", "Drop to pin");
    assert_eq!(kinds(&runtime, "t4"), ["thread.pin"]);
    assert!(runtime.find("Drop to pin").is_none(), "the drag is over");
}

#[test]
fn a_settled_thread_dragged_among_the_active_comes_back() {
    let (mut runtime, _folder) = apart("thread-groups");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut shell = (*main.view.shell).clone();
        for row in &mut shell.threads {
            if row.id == "t4" {
                let row = std::sync::Arc::make_mut(row);
                row.settled = true;
                row.section = talia_native_client::shell::Section::Settled;
            }
        }
        main.view.shell = std::sync::Arc::new(shell);
    });
    settle(&mut runtime);
    runtime.click("Settled");
    settle(&mut runtime);
    drag(&mut runtime, "t4/card", "Drop to pin");
    assert_eq!(kinds(&runtime, "t4"), ["thread.pin"]);
}

#[test]
fn a_group_snoozed_for_a_time_of_ones_own_says_its_refusals_once() {
    let (mut runtime, _folder) = apart("thread-groups");
    // A thread that waits for an approval can not be snoozed: another takes its place.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut shell = (*main.view.shell).clone();
        let asking = shell.threads.iter_mut().find(|row| row.id == "t3");
        let group = std::sync::Arc::make_mut(asking.expect("t3")).group.take();
        let other = shell.threads.iter_mut().find(|row| row.id == "t4");
        std::sync::Arc::make_mut(other.expect("t4")).group = group;
        main.view.shell = std::sync::Arc::new(shell);
    });
    settle(&mut runtime);
    heading_menu(&mut runtime, "Lamps, 2");
    choose(&mut runtime, "Snooze group");
    choose(&mut runtime, "Custom…");
    wait_out_a_double_click(&mut runtime);
    runtime.click("snooze-confirm");
    settle(&mut runtime);
    let calls: Vec<u64> = { actions(&runtime).iter() }
        .filter_map(|action| match action {
            Action::Call { number, call } if call.payload["type"] == "thread.snooze" => {
                Some(*number)
            }
            _ => None,
        })
        .collect();
    assert_eq!(calls.len(), 2);
    for (at, number) in calls.into_iter().enumerate() {
        assert!(main_of(&runtime).notices_said().is_empty(), "{at}");
        runtime.update(move |app, _| {
            let main = app.main_mut().expect("the main screen");
            let answer = refusal();
            main.heard(Event::Answered { number, answer });
        });
        settle(&mut runtime);
    }
    let said: Vec<String> = { main_of(&runtime).notices_said().into_iter() }
        .map(|(_, title, _)| title)
        .collect();
    assert_eq!(said, ["Failed to snooze threads"]);
}

#[test]
fn a_real_server_keeps_a_groups_icon_and_takes_a_dragged_thread() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (home, own) = (Home::new(), Home::new());
    let (server, link) = serve(&tokio, &home, "one", "First thread");
    let store = Store::in_home(&own.path().join("home"));
    let row = |runtime: &Runtime<App>| {
        let main = runtime.state.main();
        main.and_then(|main| main.view.shell.thread("one").cloned())
    };
    let icon = |runtime: &Runtime<App>| {
        row(runtime).and_then(|row| row.group.as_ref().and_then(|one| one.group.icon.clone()))
    };

    let mut runtime = started(&store);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the thread", |runtime| {
        runtime.find("one/card").is_some()
    });
    let turn_on = |app: &mut App, _: &mut rune::Tx| {
        app.main_mut().expect("main").open_settings(Page::Labs);
    };
    runtime.update(turn_on);
    settle(&mut runtime);
    runtime.click("labs-accept");
    settle(&mut runtime);
    runtime.click("set-thread-groups");
    until(&mut runtime, "groups are on", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.server_config().settings()["threadGroupsEnabled"] == true)
    });
    drop(runtime);

    let mut runtime = started(&store);
    until(&mut runtime, "the thread again", |runtime| {
        let main = runtime.state.main();
        runtime.find("one/card").is_some() && main.is_some_and(|main| main.server_config().loaded())
    });
    drag(&mut runtime, "one/card", "Drop to pin");
    until(&mut runtime, "the pin", |runtime| {
        runtime.find("Drop to pin").is_none() && row(runtime).is_some_and(|row| row.pinned)
    });
    right_click(&mut runtime, "one");
    choose(&mut runtime, "Organize");
    choose(&mut runtime, "Add to group…");
    enter(&mut runtime, "Fog");
    until(&mut runtime, "the group", |runtime| {
        !dialog_open(runtime) && heading(runtime, "Fog, 1").is_some()
    });
    // The heading has pushed the thread down, and a press is for what is seen under the pointer.
    settle(&mut runtime);
    heading_menu(&mut runtime, "Fog, 1");
    choose(&mut runtime, "Edit group");
    for key in [
        "group-glyph0-kanban",
        "group-color-rose",
        "thread-group-confirm",
    ] {
        runtime.click(key);
        settle(&mut runtime);
    }
    until(&mut runtime, "its icon", |runtime| {
        icon(runtime).is_some() && !dialog_open(runtime)
    });
    let kept = icon(&runtime);

    drop(runtime);

    // Both are the server's: a new start reads them from there.
    let mut runtime = started(&store);
    until(&mut runtime, "both after a start", |runtime| {
        row(runtime).is_some_and(|row| row.pinned) && icon(runtime) == kept
    });
    tokio.block_on(server.kill());
}

#[test]
fn without_the_working_section_rows_and_groups_are_dragged_too() {
    let without = || {
        let (mut runtime, folder) = apart("thread-groups");
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            main.keep_preference("sidebarWorkingShelfEnabled", json!(false));
        });
        settle(&mut runtime);
        (runtime, folder)
    };
    // The one that runs is in the list, and in its group.
    let (mut runtime, _folder) = without();
    let before = headings(&runtime);
    assert!(before[0].starts_with("Lamps, 2"), "{before:?}");
    assert!(drawn(&runtime, "t2").is_some());
    drag(&mut runtime, "t4/card", "t2/card");
    assert!(headings(&runtime)[0].starts_with("Lamps, 3"));
    for _ in 0..4 {
        if asked(&runtime, "orchestration.dispatchCommand").is_some() {
            answer(&mut runtime, Ok(json!({})));
        }
    }
    let all = told(&runtime);
    let joined = |it: &(String, String, Value)| {
        it.0 == "thread.group.set" && it.1 == "t4" && it.2 == "g-lamps"
    };
    assert!(all.iter().any(joined), "{all:?}");

    let (mut runtime, _folder) = without();
    drag(
        &mut runtime,
        "group-active-g-lamps",
        "group-active-g-harbour",
    );
    let names = headings(&runtime);
    assert!(names[0].starts_with("Harbour,"), "{names:?}");

    let (mut runtime, _folder) = without();
    drag(&mut runtime, "t4/card", "Settled");
    assert_eq!(kinds(&runtime, "t4"), ["thread.settle"]);

    let (mut runtime, _folder) = without();
    drag(&mut runtime, "t4/card", "Drop to pin");
    assert_eq!(kinds(&runtime, "t4"), ["thread.pin"]);
}

#[test]
fn a_thread_under_a_heading_has_a_short_row() {
    let (mut runtime, _folder) = apart("thread-groups");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let shell = Arc::make_mut(&mut main.view.shell);
        for row in shell.threads.iter_mut().filter(|row| row.id == "t2") {
            Arc::make_mut(row).state = ThreadState::NeedsApproval;
        }
    });
    settle(&mut runtime);
    let elements = runtime.elements();
    let height = |id: &str| {
        let end = format!("{id}/card");
        let row = elements.iter().find(|one| one.path.ends_with(&end));
        row.unwrap_or_else(|| panic!("no row {id}")).rect[3]
    };
    // A card has its project's line above the title; a row under a heading has not.
    assert_eq!(height("t2"), 54.0);
    assert!(height("t1") > height("t2") + 10.0, "{}", height("t1"));
    // The status is its sign, named for who cannot see it, and the word is not drawn.
    let inside = |id: &str| {
        let at = format!("{id}/card/");
        elements.iter().filter(move |one| one.path.contains(&at))
    };
    let mark = inside("t2").find(|one| one.path.ends_with("mark"));
    let mark = mark.and_then(|one| one.accessible_name.as_deref());
    assert_eq!(mark, Some("Approval"));
    assert!(!inside("t2").any(|one| one.text.as_deref() == Some("Approval")));
    // Its buttons are still there for the pointer and the keyboard.
    assert!(runtime.find("t2/card/folded/corner/row-settle").is_some());
}

/// At rest the heading has its count, and the menu's button is there for the pointer alone.
#[test]
fn the_count_of_a_heading_gives_its_place_to_the_menu_under_the_pointer() {
    let (mut runtime, _folder) = apart("thread-groups");
    let [x, y, w, h] = heading(&runtime, "Lamps, 2").expect("the heading");
    let shown = |runtime: &Runtime<App>| {
        let elements = runtime.elements();
        let count = elements.iter().find(|one| {
            one.path.contains("group-active-g-lamps/") && one.key.as_deref() == Some("group-count")
        });
        let dots = elements
            .iter()
            .find(|one| one.accessible_name.as_deref() == Some("Group actions for Lamps"));
        let seen = |one: Option<&ElementInfo>| one.is_some_and(|one| one.opacity > 0.5);
        (seen(count), seen(dots))
    };
    assert_eq!(shown(&runtime), (true, false));
    runtime.pointer_move(x + w / 2.0, y + h / 2.0);
    settle(&mut runtime);
    assert_eq!(shown(&runtime), (false, true));
    // The button is over the end of the heading, and is pressed there.
    runtime.pointer_move(x + w - 16.0, y + h / 2.0);
    runtime.pointer_down(x + w - 16.0, y + h / 2.0);
    runtime.pointer_up(x + w - 16.0, y + h / 2.0);
    settle(&mut runtime);
    assert!(
        entries(&runtime).iter().any(|one| one == "Edit group"),
        "its menu"
    );
    assert_eq!(headings(&runtime)[0], "Lamps, 2", "it did not close");
    // Open, the button stays wherever the pointer is.
    runtime.pointer_move(900.0, 600.0);
    settle(&mut runtime);
    assert_eq!(shown(&runtime), (false, true));
}

/// The menu of the open thread, which is in no group, and one of "Lamps".
fn menu_of_two() -> (Runtime<App>, tempfile::TempDir) {
    let (mut runtime, folder) = apart("thread-groups");
    pick(&mut runtime, "t3");
    assert_eq!(picked(&runtime), ["t1", "t3"]);
    right_click(&mut runtime, "t3");
    (runtime, folder)
}

fn set(thread: &str, group: Option<(&str, &str)>, was: Option<(&str, &str)>) -> Value {
    let group = group.map(|(id, name)| json!({"id": id, "name": name}));
    let was = was.map(|(id, name)| json!({"id": id, "name": name}));
    json!({"type": "thread.group.set", "threadId": thread, "group": group, "expectedGroup": was})
}

const LAMPS: Option<(&str, &str)> = Some(("g-lamps", "Lamps"));
const HARBOUR: Option<(&str, &str)> = Some(("g-harbour", "Harbour"));

#[test]
fn several_selected_threads_join_a_group_each_from_its_own() {
    let (mut runtime, _folder) = menu_of_two();
    let shown = entries(&runtime);
    let at = |name: &str| {
        let found = shown.iter().position(|one| one == name);
        found.unwrap_or_else(|| panic!("no {name} in {shown:?}"))
    };
    assert_eq!(at("Remove from group"), at("Move to group") + 1);
    assert_eq!(at("Delete (2)"), at("Remove from group") + 1);
    choose(&mut runtime, "Move to group");
    let shown = entries(&runtime);
    // "Lamps" too: it does not hold both.
    for name in ["Harbour", "Lamps", "New group…"] {
        assert!(shown.iter().any(|one| one == name), "{name} in {shown:?}");
    }
    choose(&mut runtime, "Harbour");
    assert_eq!(
        sent(&runtime),
        [set("t1", HARBOUR, None), set("t3", HARBOUR, LAMPS)]
    );
    assert!(entries(&runtime).is_empty());
    assert!(picked(&runtime).is_empty());
}

#[test]
fn of_several_selected_threads_those_in_a_group_leave_it() {
    let (mut runtime, _folder) = menu_of_two();
    choose(&mut runtime, "Remove from group");
    assert_eq!(sent(&runtime), [set("t3", None, LAMPS)]);
    assert!(picked(&runtime).is_empty());
}

#[test]
fn a_new_group_for_several_is_tried_again_only_for_those_that_were_refused() {
    let (mut runtime, _folder) = menu_of_two();
    choose(&mut runtime, "Move to group");
    choose(&mut runtime, "New group…");
    assert!(dialog_open(&runtime));
    enter(&mut runtime, "Fog");
    settle(&mut runtime);
    let first = sent(&runtime);
    let threads: Vec<&Value> = first.iter().map(|one| &one["threadId"]).collect();
    assert_eq!(threads, ["t1", "t3"]);
    // One group for both.
    assert_eq!(first[0]["group"]["name"], "Fog");
    assert_eq!(first[0]["group"], first[1]["group"]);

    let numbers: Vec<u64> = { actions(&runtime).iter() }
        .filter_map(|action| match action {
            Action::Call { number, call } if call.payload["type"] == "thread.group.set" => {
                Some(*number)
            }
            _ => None,
        })
        .collect();
    for (number, answer) in numbers.into_iter().zip([Ok(json!({})), refusal()]) {
        runtime.update(move |app, _| {
            let main = app.main_mut().expect("the main screen");
            main.heard(Event::Answered { number, answer });
        });
        settle(&mut runtime);
    }
    assert!(dialog_open(&runtime));
    runtime.click("thread-group-confirm");
    settle(&mut runtime);
    let again = sent(&runtime);
    assert_eq!(again.len(), 3);
    assert_eq!(again[2]["threadId"], "t3");
    answer(&mut runtime, Ok(json!({})));
    assert!(!dialog_open(&runtime));
}

/// Closing a group takes none of its threads out of the selection, though its rows are gone.
#[test]
fn a_selected_thread_stays_selected_when_its_group_is_closed() {
    let (mut runtime, _folder) = apart("thread-groups");
    pick(&mut runtime, "t3");
    runtime.click("group-active-g-lamps");
    settle(&mut runtime);
    assert_eq!(drawn(&runtime, "t3"), None);
    assert_eq!(picked(&runtime), ["t1", "t3"]);
    right_click(&mut runtime, "t1");
    let shown = entries(&runtime);
    assert!(
        shown.iter().any(|one| one == "Delete (2)"),
        "Delete (2) in {shown:?}"
    );
    choose(&mut runtime, "Remove from group");
    assert_eq!(sent(&runtime), [set("t3", None, LAMPS)]);
}

/// One that works stands in its group and not on the closed Working shelf: it is counted, and goes.
#[test]
fn a_working_thread_of_a_closed_group_is_deleted_with_the_others() {
    let (mut runtime, _folder) = apart("thread-groups");
    let shell = &main_of(&runtime).view.shell;
    let works = |id: &str| shell.thread(id).expect("a row").section == Section::Working;
    assert!(works("t2") || works("t3"));
    pick(&mut runtime, "t2");
    pick(&mut runtime, "t3");
    runtime.click("group-active-g-lamps");
    settle(&mut runtime);
    right_click(&mut runtime, "t1");
    choose(&mut runtime, "Delete (3)");
    wait_out_a_double_click(&mut runtime);
    runtime.click("delete-confirm");
    settle(&mut runtime);
    for thread in ["t1", "t2", "t3"] {
        answer_for(&mut runtime, thread, None);
    }
    assert_eq!(about(&runtime, "thread.delete"), ["t1", "t2", "t3"]);
}
