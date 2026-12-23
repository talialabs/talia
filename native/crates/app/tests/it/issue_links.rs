//! The issues linked to a thread: the details card's rows, and the picking of a thread.

use std::sync::Arc;

use rune::{Key, KeyEvent, Runtime};
use talia_native::app::App;
use talia_native_client::Action;
use talia_native_client::issues::Link;

use crate::window::{actions, main_of};
use crate::{scene, settle};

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
