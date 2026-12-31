//! What will probably be opened next is brought up to date once, one after the other, and let go.

use std::sync::Arc;

use rune::{NetworkKind, NetworkStatus, Runtime};
use talia_native::app::{App, poll};
use talia_native_client::shell::{ShellView, ThreadState};
use talia_native_client::{Action, Beside};

use crate::list_motion::told;
use crate::window::actions;
use crate::{FRAME, goes_on, later, scene_timed};

/// The first thread is open, the second works, the third asks, the fourth and the fifth are over.
fn app() -> Runtime<App> {
    let mut runtime = scene_timed("light", goes_on);
    runtime.state.brings_likely = true;
    runtime
}

fn passes(runtime: &mut Runtime<App>, millis: f64) {
    later(millis / 1_000.0);
    runtime.update(|app, tx| {
        poll(app, 0.0, tx);
    });
    runtime.frame(FRAME);
}

fn asked(runtime: &Runtime<App>) -> Vec<Vec<&str>> {
    { actions(runtime).iter() }
        .filter_map(|action| match action {
            Action::Ahead(threads) => Some(threads.iter().map(String::as_str).collect()),
            _ => None,
        })
        .collect()
}

/// The server has sent all of this thread.
fn comes(runtime: &mut Runtime<App>, id: &str) {
    is_beside(runtime, id, false);
}

fn is_beside(runtime: &mut Runtime<App>, id: &str, copied: bool) {
    let main = runtime.state.main_mut().expect("the main screen");
    let mut view = main.view.clone();
    let mut thread = (**view.thread.as_ref().expect("a thread")).clone();
    id.clone_into(&mut thread.id);
    (thread.loaded, thread.behind, thread.copied) = (true, false, copied);
    let one = Beside {
        thread: Arc::new(thread),
        changes: None,
        no_repository: false,
        details: Arc::default(),
    };
    view.beside = Arc::new([(id.to_owned(), one)].into());
    main.show_at_once(view);
    passes(runtime, 1.0);
}

fn news(shell: &mut ShellView, id: &str, state: ThreadState) {
    let row = { shell.threads.iter_mut() }.find(|row| row.id == id);
    let row = Arc::make_mut(row.expect("the thread"));
    row.at += 60_000;
    row.state = state;
}

#[test]
fn those_that_ask_and_those_that_are_over_come_one_by_one_and_only_once() {
    let mut runtime = app();
    passes(&mut runtime, 1.0);
    assert_eq!(asked(&runtime), [["t3"]]);
    passes(&mut runtime, 500.0);
    assert_eq!(asked(&runtime).len(), 1);
    for id in ["t3", "t4", "t5"] {
        comes(&mut runtime, id);
    }
    let all = [vec!["t3"], vec!["t4"], vec!["t5"], vec![]];
    assert_eq!(asked(&runtime), all);
    told(&mut runtime, |shell| {
        news(shell, "t2", ThreadState::Working)
    });
    passes(&mut runtime, 60_000.0);
    assert_eq!(asked(&runtime), all, "one that works is another at once");
    told(&mut runtime, |shell| {
        news(shell, "t4", ThreadState::Completed)
    });
    passes(&mut runtime, 1.0);
    assert_eq!(asked(&runtime).last(), Some(&vec!["t4"]));
}

/// The copy is read and shown before the server is asked for what is new since.
#[test]
fn the_old_copy_is_not_taken_for_the_whole_thread() {
    let mut runtime = app();
    passes(&mut runtime, 1.0);
    is_beside(&mut runtime, "t3", true);
    assert_eq!(asked(&runtime), [["t3"]], "it was let go too early");
    comes(&mut runtime, "t3");
    assert_eq!(asked(&runtime), [["t3"], ["t4"]]);
}

#[test]
fn a_slow_machine_is_left_alone() {
    let mut runtime = app();
    passes(&mut runtime, 1.0);
    passes(&mut runtime, 4_000.0);
    assert_eq!(asked(&runtime), [vec!["t3"], vec![]]);
    told(&mut runtime, |shell| {
        news(shell, "t4", ThreadState::Completed)
    });
    passes(&mut runtime, 60_000.0);
    assert_eq!(asked(&runtime).len(), 2);
}

#[test]
fn nothing_comes_over_a_metered_line() {
    let mut runtime = app();
    let metered = NetworkStatus::new(true, true, false, NetworkKind::Wifi);
    runtime.state.network_changed(metered);
    passes(&mut runtime, 10_000.0);
    assert!(asked(&runtime).is_empty());
    let wifi = NetworkStatus::new(true, false, false, NetworkKind::Wifi);
    runtime.state.network_changed(wifi);
    passes(&mut runtime, 1.0);
    assert_eq!(asked(&runtime), [["t3"]]);
}
