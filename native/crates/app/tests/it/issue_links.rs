//! The issues linked to a thread: the details card's rows, and the picking of a thread.

use std::cell::Cell;
use std::sync::Arc;

use rune::{Key, KeyEvent, Runtime};
use talia_native::app::{App, poll};
use talia_native::scenes;
use talia_native_client::connection::State as Connection;
use talia_native_client::issues::Link;
use talia_native_client::{Action, Event, NOT_REACHED, Refusal};

use crate::window::{actions, main_of};
use crate::{scene, scene_timed, settle, walk};

fn press(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    runtime.click(key);
    settle(runtime);
}

fn names(runtime: &Runtime<App>) -> Vec<String> {
    let elements = runtime.elements().into_iter();
    elements.filter_map(|one| one.accessible_name).collect()
}

fn says(runtime: &Runtime<App>, words: &str) -> bool {
    names(runtime).iter().any(|name| name == words)
}

/// The commands sent to the server.
fn commands(runtime: &Runtime<App>) -> Vec<serde_json::Value> {
    let sent = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { call, .. } if call.method == "orchestration.dispatchCommand" => {
            Some(call.payload.clone())
        }
        _ => None,
    });
    sent.collect()
}

fn card(number: u64) -> String {
    format!("card-issue:github github.com harbour/lighthouse {number}")
}

#[test]
fn the_card_shows_one_issue_and_the_others_on_asking() {
    let mut runtime = scene("issue-cards");
    assert!(runtime.find(&card(41)).is_some());
    assert!(runtime.find(&card(38)).is_none());
    assert!(says(&runtime, "Show 2 more"));
    press(&mut runtime, "card-issues-more");
    assert!(runtime.find(&card(38)).is_some() && runtime.find(&card(33)).is_some());
    assert!(says(&runtime, "Show less"));
    press(&mut runtime, "card-issues-more");
    assert!(runtime.find(&card(33)).is_none());
}

#[test]
fn a_thread_is_picked_by_its_words_and_return() {
    let mut runtime = scene("issue-picker");
    assert!(runtime.find("issue-link-picker").is_some());
    for letter in "lamp".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    assert!(runtime.find("link:t4").is_some() && runtime.find("link:t2").is_none());
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert!(runtime.find("issue-link-picker").is_none());
    let sent = commands(&runtime);
    let command = sent.last().expect("a command");
    assert_eq!(command["type"], "thread.issue.link");
    assert_eq!(command["threadId"], "t4");
    assert_eq!(command["key"], "41");
}

#[test]
fn a_thread_that_has_the_issue_is_marked_and_not_picked_again() {
    let mut runtime = scene("issue-picker");
    let main = runtime.state.main_mut().expect("the main screen");
    let mut shell = (*main.view.shell).clone();
    let link = Link {
        tracker: "github".into(),
        host: "github.com".into(),
        scope: "Harbour/Lighthouse".into(),
        key: "41".into(),
        project_id: "p1".into(),
        ..Link::default()
    };
    for row in &mut shell.threads {
        if row.id == "t4" {
            Arc::make_mut(row).issues = Arc::new(vec![link.clone()]);
        }
    }
    main.view.shell = Arc::new(shell);
    runtime.update(|_, _| ());
    settle(&mut runtime);
    assert!(says(&runtime, "Linked"));
    let before = commands(&runtime).len();
    press(&mut runtime, "link:t4");
    assert!(runtime.find("issue-link-picker").is_some());
    assert_eq!(commands(&runtime).len(), before);
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(main_of(&runtime).picking_for().is_none());
}

/// The row that Return takes, as it is told to a screen reader.
fn marked(runtime: &Runtime<App>) -> Vec<String> {
    let tree = runtime.accessibility_tree();
    let rows = tree.nodes.iter().map(|(_, node)| node);
    rows.filter(|node| node.is_selected() == Some(true))
        .filter_map(|node| Some(node.author_id()?.to_owned()))
        .filter(|key| key.starts_with("link:"))
        .collect()
}

/// As in "Go to file": one row is marked, whoever marked it, and Return takes that one.
#[test]
fn the_pointer_takes_the_mark_of_the_picker_along() {
    let mut runtime = scene("issue-picker");
    let first = marked(&runtime);
    assert_eq!(first.len(), 1);
    let other = ["link:t2", "link:t4"]
        .into_iter()
        .find(|key| *key != first[0]);
    let other = other.expect("another row");
    let at = runtime.find(other).expect("its place");
    point(&mut runtime, at);
    assert_eq!(marked(&runtime), [other]);
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    let sent = commands(&runtime);
    let command = sent.last().expect("a command");
    assert_eq!(command["threadId"], other.trim_start_matches("link:"));
}

/// Tab goes on from the field into the rows, and Return takes the one it is at.
#[test]
fn the_rows_of_the_picker_are_reached_by_tab() {
    let mut runtime = scene("issue-picker");
    runtime.key(KeyEvent::from(Key::Tab));
    settle(&mut runtime);
    let held = { runtime.elements().into_iter() }.find(|one| one.focused);
    let key = held.and_then(|one| one.key).expect("who has the keyboard");
    assert!(key.starts_with("link:"), "{key}");
}

thread_local! {
    static PASSED: Cell<i64> = const { Cell::new(0) };
}

/// Lets `wait` pass and wakes the window.
fn pass(runtime: &mut Runtime<App>, wait: i64) {
    PASSED.set(PASSED.get() + wait);
    runtime.update(|app, tx| {
        poll(app, 0.0, tx);
    });
    settle(runtime);
}

fn point(runtime: &mut Runtime<App>, (x, y): (f32, f32)) {
    runtime.pointer_move(x, y);
    settle(runtime);
}

#[test]
fn a_resting_pointer_opens_the_card_of_an_issue_and_leaving_closes_it() {
    let mut runtime = scene_timed("issue-cards", || scenes::NOW + PASSED.get());
    let row = runtime.find(&card(41)).expect("the row");
    let open = |runtime: &Runtime<App>| says(runtime, "Issue #41");
    point(&mut runtime, row);
    pass(&mut runtime, 599);
    assert!(!open(&runtime));
    pass(&mut runtime, 1);
    assert!(open(&runtime));
    point(&mut runtime, (1.0, 1.0));
    pass(&mut runtime, 100);
    assert!(!open(&runtime));
    // Soon after one closed the next opens at once.
    pass(&mut runtime, 200);
    point(&mut runtime, row);
    assert!(open(&runtime));
    point(&mut runtime, (1.0, 1.0));
    pass(&mut runtime, 100);
    pass(&mut runtime, 400);
    point(&mut runtime, row);
    assert!(!open(&runtime));
}

#[test]
fn the_card_of_an_issue_says_who_has_it_and_how_much_was_said() {
    let runtime = scene("issue-hover");
    assert!(says(&runtime, "Issue #41"));
    let said: Vec<String> = names(&runtime);
    assert!(
        said.iter()
            .filter(|name| name.starts_with("Assignees: "))
            .count()
            == 2
    );
}

#[test]
fn a_grip_under_the_card_of_an_issue_is_there_again_when_the_pointer_went_round() {
    let mut runtime = scene_timed("issue-cards", || scenes::NOW + PASSED.get());
    let grip = |runtime: &Runtime<App>| {
        { walk::controls(runtime).into_iter() }
            .find(|one| one.accessible_name.as_deref() == Some("Move Branch and pull request"))
    };
    let [left, top, width, height] = grip(&runtime).expect("the grip").rect;
    let row = runtime.find(&card(41)).expect("the row");
    point(&mut runtime, row);
    pass(&mut runtime, 600);
    assert!(says(&runtime, "Issue #41"));
    assert!(grip(&runtime).is_none(), "the card lies over it");
    point(&mut runtime, (1.0, 1.0));
    pass(&mut runtime, 100);
    point(&mut runtime, (left + width / 2.0, top + height / 2.0));
    runtime.frame(1.0);
    let found = grip(&runtime).expect("the grip");
    assert!(found.opacity > 0.9, "the pointer is over its part");
}

#[test]
fn a_linked_issue_that_could_not_be_read_without_a_connection_is_read_on_the_next() {
    let mut runtime = scene("issue-cards");
    let reads = |runtime: &Runtime<App>| {
        let calls = actions(runtime).iter();
        let calls = calls.filter_map(|action| match action {
            Action::Call { number, call } if call.method == "issues.detail" => Some(*number),
            _ => None,
        });
        calls.collect::<Vec<_>>()
    };
    let show = |runtime: &mut Runtime<App>, connection: Connection| {
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            let mut view = main.view.clone();
            view.connection = connection;
            main.show_at_once(view);
        });
        settle(runtime);
    };
    // The list kept on this computer, and every read without the server fails.
    show(
        &mut runtime,
        Connection::Waiting {
            failures: 1,
            reason: "It did not answer".into(),
        },
    );
    let before = reads(&runtime);
    assert!(!before.is_empty());
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        for &number in &before {
            let answer = Err(Refusal {
                tag: NOT_REACHED.into(),
                text: "Not connected.".into(),
            });
            main.heard(Event::Answered { number, answer });
        }
    });
    settle(&mut runtime);
    show(&mut runtime, Connection::Connected { failures: 0 });
    assert!(reads(&runtime).len() > before.len());
}
