//! The list of pull requests: the pasted address, the key that copies, labels that fold, a read
//! that failed, the menu of a row and the drag over "Close".

use rune::{Key, KeyEvent, Mods, Runtime};
use serde_json::Value;
use talia_native::app::{App, settings};
use talia_native::pull_review_scenes::{self, talk_activity};
use talia_native::{issues_scenes, pull_list_rest_scenes, pull_stack_scenes};
use talia_native_client::{Action, Event, NOT_REACHED, Refusal};

use crate::pulls::{asked, press, row, says as shown};
use crate::threads::wait_out_a_double_click;
use crate::window::{actions, main_of};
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
    // As the row spells it, which marks the row.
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
    let runtime = scene("pulls-labels-folded");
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

/// Answers each close that was sent.
fn answer_closes(runtime: &mut Runtime<App>) {
    let sent = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { number, call } if call.method == "pullRequests.runAction" => Some(*number),
        _ => None,
    });
    let sent: Vec<u64> = sent.collect();
    let main = runtime.state.main_mut().expect("main");
    for number in sent {
        let answer = Ok(Value::Null);
        main.heard(Event::Answered { number, answer });
    }
    settle(runtime);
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
    answer_closes(&mut runtime);
    let said = main_of(&runtime).notices_said();
    let titles: Vec<&str> = said.iter().map(|(_, title, _)| title.as_str()).collect();
    assert_eq!(titles, ["Closed 2 pull requests"]);
    assert_eq!(closed(&runtime).len(), 2);
}

#[test]
fn a_long_drag_over_close_counts_the_rows_it_passed() {
    let mut runtime = scene("pulls-long");
    runtime.update(|app, _| app.main_mut().expect("main").set_pull_speed(true));
    settle(&mut runtime);
    let groups = main_of(&runtime).pulls.groups();
    let rows: Vec<u64> = groups[0]
        .entries
        .iter()
        .take(9)
        .map(|one| one.number)
        .collect();
    let height = |number| runtime.find(&row(number)).expect("a row").1;
    let down = height(rows[8]) - height(rows[0]);
    drag_close(&mut runtime, rows[0], (0.0, down));
    assert_eq!(closed(&runtime), rows);
}

#[test]
fn a_drag_that_leaves_the_list_closes_nothing() {
    let mut runtime = scene("pulls-quick");
    let (upper, _, apart) = neighbours(&runtime);
    drag_close(&mut runtime, upper, (200.0, apart));
    assert!(closed(&runtime).is_empty());
}

/// The shown pull request, its activity and its stack, as the host answers a read.
fn read_stack(runtime: &mut Runtime<App>, stack: &Value) {
    let main = runtime.state.main_mut().expect("main");
    let answers = [
        ("pullRequests.invalidate", Value::Null),
        ("pullRequests.detail", pull_stack_scenes::detail()),
        ("pullRequests.activity", talk_activity()),
        ("pullRequests.stack", stack.clone()),
    ];
    for (method, value) in answers {
        issues_scenes::answer(main, method, Ok(value));
    }
    settle(runtime);
}

/// A press on a button of the page, which may stand below the window.
fn reach(runtime: &mut Runtime<App>, key: &str) {
    let found = runtime.find(key).unwrap_or_else(|| panic!("no {key}"));
    if !(100.0..750.0).contains(&found.1) {
        runtime.wheel(1100.0, 450.0, 450.0 - found.1);
        settle(runtime);
    }
    press(runtime, key);
}

#[test]
fn a_drag_passes_over_a_layer_of_a_stack_whose_end_is_unknown() {
    // A stack of #40, #44 and #45 is merged up to #44 and the answer is lost.
    let mut runtime = scene("pull-stack");
    let mut stack = pull_stack_scenes::stack();
    stack["layers"][0]["number"] = 40.into();
    runtime.state.main_mut().expect("main").refresh_pull();
    read_stack(&mut runtime, &stack);
    reach(&mut runtime, "pull-stack-merge");
    wait_out_a_double_click(&mut runtime);
    press(&mut runtime, "stack-confirm");
    read_stack(&mut runtime, &stack);
    let main = runtime.state.main_mut().expect("main");
    let lost = Refusal {
        tag: NOT_REACHED.to_owned(),
        text: "The connection was lost.".to_owned(),
    };
    issues_scenes::answer(main, "pullRequests.runAction", Err(lost));
    main.close_chosen_pull();
    main.set_pull_speed(true);
    main.refresh_pulls();
    issues_scenes::answer(main, "pullRequests.invalidate", Ok(Value::Null));
    pull_review_scenes::answer(main);
    settle(&mut runtime);
    let before = numbers_sent(&runtime).len();
    // #42 and #40 are this person's, under one heading: a drag from one over the other.
    let height = |number| runtime.find(&row(number)).expect("a row").1;
    let apart = height(40) - height(42);
    drag_close(&mut runtime, 42, (0.0, apart));
    assert_eq!(numbers_sent(&runtime)[before..], [42]);
}

fn numbers_sent(runtime: &Runtime<App>) -> Vec<u64> {
    let sent = asked(runtime, "pullRequests.runAction").into_iter();
    sent.filter_map(|sent| sent["number"].as_u64()).collect()
}
