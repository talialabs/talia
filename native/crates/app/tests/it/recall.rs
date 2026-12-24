//! Up in the empty message field brings the thread's earlier messages back, and Down goes the other
//! way (`navigatePromptHistory`). What a message comes back as is tested in the client crate.

use std::sync::Arc;

use rune::{Key, KeyEvent, Runtime};
use talia_native::app::App;
use talia_native_client::Action;
use talia_native_client::thread::{Item, Kind, Older, ThreadView};

use crate::window::{actions, main_of};
use crate::{scene, settle};

fn key(runtime: &mut Runtime<App>, key: Key) {
    runtime.key(KeyEvent::from(key));
    settle(runtime);
}

fn written(runtime: &Runtime<App>) -> String {
    main_of(runtime).draft_words()
}

fn asked(runtime: &Runtime<App>) -> usize {
    let asked = actions(runtime).iter();
    asked
        .filter(|action| matches!(action, Action::LoadOlder))
        .count()
}

/// Changes the thread as the client's next view does.
fn view(runtime: &mut Runtime<App>, change: impl FnOnce(&mut ThreadView)) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        let mut thread = view.thread.as_deref().expect("a thread").clone();
        change(&mut thread);
        view.thread = Some(Arc::new(thread));
        main.show_at_once(view);
    });
    settle(runtime);
}

/// The thread has these messages of the user and nothing else.
fn says(thread: &mut ThreadView, words: &[&str], older: Older) {
    let mut items = thread.items.iter();
    let of_user = items.find(|one| matches!(one.kind, Kind::User { .. }));
    let of_user = Arc::clone(of_user.expect("a message of the user"));
    let one = |words: &&str| {
        let mut item: Item = (*of_user).clone();
        item.id = format!("said-{words}");
        item.message = Some(item.id.clone());
        if let Kind::User { text, .. } = &mut item.kind {
            (*words).clone_into(text);
        }
        Arc::new(item)
    };
    thread.items = words.iter().map(one).collect::<Vec<_>>().into();
    thread.older = older;
}

fn with(words: &[&str], older: Older) -> Runtime<App> {
    let mut runtime = scene("turns");
    view(&mut runtime, |thread| says(thread, words, older));
    runtime.click("message");
    settle(&mut runtime);
    runtime
}

#[test]
fn up_brings_earlier_messages_back_and_down_returns_to_the_empty_field() {
    let mut runtime = with(&["first", "second", "third\nline"], Older::None);
    key(&mut runtime, Key::Up);
    assert_eq!(written(&runtime), "third\nline");
    // The caret is at the end, so Up goes through the lines first.
    key(&mut runtime, Key::Up);
    assert_eq!(written(&runtime), "third\nline");
    key(&mut runtime, Key::Up);
    assert_eq!(written(&runtime), "second");
    key(&mut runtime, Key::Down);
    assert_eq!(written(&runtime), "third\nline");
    key(&mut runtime, Key::Down);
    assert_eq!(written(&runtime), "");

    // A message that was changed is a new one: neither key takes it away.
    key(&mut runtime, Key::Up);
    key(&mut runtime, Key::Text("s".to_owned()));
    for _ in 0..3 {
        key(&mut runtime, Key::Up);
    }
    key(&mut runtime, Key::Down);
    key(&mut runtime, Key::Down);
    assert_eq!(written(&runtime), "third\nlines");
}

#[test]
fn up_at_the_oldest_message_loads_the_page_before_it() {
    let mut runtime = with(&["second"], Older::More);
    key(&mut runtime, Key::Up);
    let before = asked(&runtime);
    key(&mut runtime, Key::Up);
    assert_eq!(asked(&runtime), before + 1);
    assert_eq!(written(&runtime), "second");
    view(&mut runtime, |thread| thread.older = Older::Loading);
    // Asked once, however often it is pressed.
    key(&mut runtime, Key::Up);
    assert_eq!(asked(&runtime), before + 1);
    view(&mut runtime, |thread| {
        says(thread, &["first", "second"], Older::More);
    });
    assert_eq!(written(&runtime), "first");

    // What was typed meanwhile stays.
    // A conversation this short asks for the page before it by itself, too.
    let before = asked(&runtime);
    key(&mut runtime, Key::Up);
    assert_eq!(asked(&runtime), before + 1);
    key(&mut runtime, Key::Text("x".to_owned()));
    view(&mut runtime, |thread| {
        says(thread, &["older", "first", "second"], Older::None);
    });
    assert_eq!(written(&runtime), "firstx");
}
