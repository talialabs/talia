//! The list of pull requests: the pasted address, the key that copies, labels that fold, a read
//! that failed, the menu of a row and the drag over "Close".

use rune::{Key, KeyEvent, Mods, Runtime};
use serde_json::Value;
use talia_native::app::{App, settings};
use talia_native::{issues_scenes, pull_list_rest_scenes};

use crate::pulls::{asked, press, row, says as shown};
use crate::window::main_of;
use crate::{enter, scene, settle};

fn copy_link(runtime: &mut Runtime<App>) -> Option<String> {
    let mods = Mods {
        cmd: true,
        ctrl: !cfg!(target_os = "macos"),
        logo: cfg!(target_os = "macos"),
        shift: true,
        ..Mods::default()
    };
    runtime.key(KeyEvent {
        key: Key::Command('c'),
        mods,
    });
    settle(runtime);
    runtime.take_copy_request().map(|write| write.to_string())
}

#[test]
fn a_pasted_address_and_return_open_its_request_and_the_key_copies_its_link() {
    let mut runtime = scene("pulls-labels-folded");
    assert_eq!(copy_link(&mut runtime), None);
    press(&mut runtime, "pull-search");
    enter(
        &mut runtime,
        "gh pr checkout https://github.com/Harbour/Lighthouse/pull/42",
    );
    settle(&mut runtime);
    let chosen = main_of(&runtime).pulls.chosen().expect("one beside");
    assert_eq!(chosen.number, 42);
    assert_eq!(chosen.repository, "Harbour/Lighthouse");
    assert_eq!(main_of(&runtime).pulls.search.text, "");
    assert_eq!(
        copy_link(&mut runtime).as_deref(),
        Some("https://github.com/Harbour/Lighthouse/pull/42")
    );
}

#[test]
fn a_number_is_searched_for() {
    let mut runtime = scene("pulls-labels-folded");
    press(&mut runtime, "pull-search");
    enter(&mut runtime, "42");
    settle(&mut runtime);
    assert!(main_of(&runtime).pulls.chosen().is_none());
    assert_eq!(main_of(&runtime).pulls.search.text, "42");
}

#[test]
fn labels_past_three_fold_into_a_number_that_names_them() {
    let mut runtime = scene("pulls-labels-folded");
    assert!(runtime.find(&row(44)).is_some());
    assert!(shown(&runtime, "2 more labels: docs, stale"));
}

#[test]
fn a_read_that_fails_over_rows_keeps_them_and_leads_to_the_settings() {
    let mut runtime = scene("pulls-stale");
    assert!(shown(&runtime, "Showing the last pull requests loaded."));
    assert!(runtime.find(&row(44)).is_some());
    press(&mut runtime, "pulls-error-settings");
    assert_eq!(
        main_of(&runtime).settings_page(),
        Some(settings::Page::SourceControl)
    );
}

#[test]
fn a_read_that_fails_with_nothing_offers_retry_and_the_settings() {
    let runtime = scene("pulls-refused");
    assert!(shown(&runtime, "Could not load pull requests"));
    assert!(runtime.find("pulls-retry").is_some());
    assert!(runtime.find("pulls-error-settings").is_some());
}

#[test]
fn a_list_at_its_longest_says_to_narrow_the_search() {
    let mut runtime = scene("pulls-labels-folded");
    let mut listing = pull_list_rest_scenes::many_labels();
    listing["truncated"] = serde_json::json!(true);
    for _ in 0..40 {
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            main.more_pulls();
            talia_native::pulls_empty_scenes::answer(main, &listing);
        });
        settle(&mut runtime);
    }
    assert!(runtime.find("pull-more").is_none());
    assert!(shown(&runtime, "Narrow your search to find more"));
}

#[test]
fn a_right_press_on_a_row_offers_its_link() {
    let mut runtime = scene("pulls-quick");
    let (x, y) = runtime.find(&row(44)).expect("the row");
    runtime.secondary_down(x, y);
    runtime.secondary_up(x, y);
    settle(&mut runtime);
    assert!(shown(&runtime, "Open on GitHub"));
    press(&mut runtime, "pull-row-copy");
    assert_eq!(
        runtime.take_copy_request().map(|write| write.to_string()),
        Some("https://github.com/Harbour/Lighthouse/pull/44".to_owned())
    );
    assert!(runtime.find("pull-row-copy").is_none());
    assert!(main_of(&runtime).pulls.chosen().is_none());
}

/// Takes the pointer from the "Close" of one row by `(right, down)` and lets it go.
fn drag_close(runtime: &mut Runtime<App>, number: u64, by: (f32, f32)) {
    let key = close(number);
    let (x, y) = runtime.find(&key).unwrap_or_else(|| panic!("no {key}"));
    runtime.pointer_down(x, y);
    runtime.pointer_move(x + by.0, y + by.1);
    settle(runtime);
    runtime.pointer_up(x + by.0, y + by.1);
    settle(runtime);
}

fn close(number: u64) -> String {
    format!("pull-quick:close:github.com:Harbour/Lighthouse#{number}")
}

/// Two rows that stand under one heading, the upper first.
fn neighbours(runtime: &Runtime<App>) -> (u64, u64, f32) {
    let groups = main_of(runtime).pulls.groups();
    let group = groups.iter().find(|group| group.entries.len() > 1);
    let group = group.expect("a heading with two rows");
    let (upper, lower) = (group.entries[0].number, group.entries[1].number);
    let height = |number| runtime.find(&row(number)).expect("a row").1;
    (upper, lower, height(lower) - height(upper))
}

fn closed(runtime: &Runtime<App>) -> Vec<u64> {
    let sent = asked(runtime, "pullRequests.runAction").into_iter();
    sent.map(|sent| {
        assert_eq!(sent["action"], "close");
        sent["number"].as_u64().expect("a number")
    })
    .collect()
}

#[test]
fn a_drag_over_close_closes_every_row_it_passed_once_and_says_so_once() {
    let mut runtime = scene("pulls-quick");
    let (upper, lower, apart) = neighbours(&runtime);
    drag_close(&mut runtime, upper, (0.0, apart));
    assert_eq!(closed(&runtime), [upper, lower]);
    let main = runtime.state.main_mut().expect("main");
    issues_scenes::answer(main, "pullRequests.runAction", Ok(Value::Null));
    issues_scenes::answer(main, "pullRequests.runAction", Ok(Value::Null));
    settle(&mut runtime);
    let said = main_of(&runtime).notices_said();
    let titles: Vec<&str> = said.iter().map(|(_, title, _)| title.as_str()).collect();
    assert_eq!(titles, ["Closed 2 pull requests"]);
    assert_eq!(closed(&runtime).len(), 2);
}

#[test]
fn a_drag_that_leaves_the_list_closes_nothing() {
    let mut runtime = scene("pulls-quick");
    let (upper, _, apart) = neighbours(&runtime);
    drag_close(&mut runtime, upper, (200.0, apart));
    assert!(closed(&runtime).is_empty());
}
