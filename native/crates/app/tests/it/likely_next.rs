//! What will probably be opened next is brought up to date once, one after the other, and let go.

use std::sync::Arc;

use rune::{Key, KeyEvent, NetworkKind, NetworkStatus, Runtime};
use talia_native::app::{App, Server, closing, poll};
use talia_native::scenes;
use talia_native_client::client::Brought;
use talia_native_client::connection::State as Connection;
use talia_native_client::shell::{ShellView, ThreadState};
use talia_native_client::thread::ThreadView;
use talia_native_client::{Action, Beside, View};

use crate::drag_motion::card;
use crate::list_motion::told;
use crate::window::actions;
use crate::{FRAME, goes_on, later, scene_timed, settle};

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
    ahead_of(actions(runtime))
}

fn ahead_of(actions: &[Action]) -> Vec<Vec<&str>> {
    { actions.iter() }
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
    put_beside(runtime, id, |thread| {
        (thread.loaded, thread.behind, thread.copied) = (true, false, copied);
    });
}

fn put_beside(runtime: &mut Runtime<App>, id: &str, change: impl FnOnce(&mut ThreadView)) {
    hears(runtime, |view| {
        let mut thread = (**view.thread.as_ref().expect("a thread")).clone();
        id.clone_into(&mut thread.id);
        change(&mut thread);
        let one = Beside {
            thread: Arc::new(thread),
            changes: None,
            no_repository: false,
            details: Arc::default(),
        };
        view.beside = Arc::new([(id.to_owned(), one)].into());
    });
}

/// The client of the shown server says something else than before.
fn hears(runtime: &mut Runtime<App>, change: impl FnOnce(&mut View)) {
    let main = runtime.state.main_mut().expect("the main screen");
    let mut view = main.view.clone();
    change(&mut view);
    main.show_at_once(view);
    passes(runtime, 1.0);
}

fn open_thread(view: &mut View) -> &mut ThreadView {
    Arc::make_mut(view.thread.as_mut().expect("a thread"))
}

/// The third thread is under way.
fn under_way() -> Runtime<App> {
    let mut runtime = app();
    passes(&mut runtime, 1.0);
    assert_eq!(asked(&runtime), [["t3"]]);
    runtime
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
    // Not the same one first again: the others have their turn.
    passes(&mut runtime, 540_000.0);
    assert_eq!(asked(&runtime).last(), Some(&vec!["t4"]));
    comes(&mut runtime, "t4");
    assert_eq!(asked(&runtime).last(), Some(&vec!["t5"]));
    told(&mut runtime, |shell| {
        news(shell, "t3", ThreadState::Completed)
    });
    comes(&mut runtime, "t5");
    assert_eq!(asked(&runtime).last(), Some(&vec!["t3"]));
}

#[test]
fn one_that_is_refused_lets_the_next_one_come_at_once() {
    let mut runtime = under_way();
    put_beside(&mut runtime, "t3", |thread| {
        thread.loaded = false;
        thread.problem = Some("It cannot be read.".to_owned());
    });
    assert_eq!(asked(&runtime), [["t3"], ["t4"]]);
}

/// By its key, the palette or a notification: then its client has it as the open one.
#[test]
fn one_that_is_opened_while_it_comes_is_no_fault_of_the_machine() {
    let mut runtime = under_way();
    hears(&mut runtime, |view| {
        let thread = open_thread(view);
        "t3".clone_into(&mut thread.id);
        thread.behind = true;
    });
    assert_eq!(asked(&runtime), [vec!["t3"], vec![]]);
    passes(&mut runtime, 5_000.0);
    assert_eq!(asked(&runtime).len(), 2, "that one is still coming");
    hears(&mut runtime, |view| open_thread(view).behind = false);
    assert_eq!(asked(&runtime).last(), Some(&vec!["t4"]));
}

#[test]
fn a_connection_that_is_lost_is_no_slow_line() {
    let mut runtime = under_way();
    hears(&mut runtime, |view| {
        view.connection = Connection::Connecting { failures: 0 };
    });
    assert_eq!(asked(&runtime), [vec!["t3"], vec![]]);
    passes(&mut runtime, 5_000.0);
    hears(&mut runtime, |view| {
        view.connection = Connection::Connected { failures: 0 };
    });
    assert_eq!(asked(&runtime), [vec!["t3"], vec![], vec!["t3"]]);
}

/// Its old messages are shown meanwhile, on this machine or on another one.
#[test]
fn it_gives_way_to_a_thread_that_opens_from_its_copy() {
    for behind in [false, true] {
        let mut runtime = under_way();
        let is_old = |view: &mut View, old: bool| {
            let thread = open_thread(view);
            (thread.behind, thread.copied) = (old && behind, old && !behind);
        };
        hears(&mut runtime, |view| is_old(view, true));
        assert_eq!(asked(&runtime), [vec!["t3"], vec![]]);
        hears(&mut runtime, |view| is_old(view, false));
        assert_eq!(asked(&runtime).last(), Some(&vec!["t3"]));
    }
}

#[test]
fn a_thread_without_a_connection_is_not_waited_for() {
    let mut runtime = under_way();
    runtime.state.put_aside_scripted("env-far");
    let (_, fill) = { scenes::ALL.iter() }
        .find(|(name, _)| *name == "light")
        .expect("the scene");
    fill(&mut runtime.state);
    runtime.state.name_scripted("env-near");
    let far = |runtime: &mut Runtime<App>, connection: Connection| {
        let far = runtime.state.scripted_aside("env-far").expect("Far");
        let mut view = far.view.clone();
        view.connection = connection;
        view.shell = Arc::default();
        open_thread(&mut view).behind = true;
        far.show_at_once(view);
        passes(runtime, 1.0);
    };
    far(&mut runtime, Connection::Connected { failures: 0 });
    assert_eq!(asked(&runtime).last().map_or(0, Vec::len), 0);
    far(&mut runtime, Connection::Connecting { failures: 0 });
    assert_eq!(asked(&runtime).last(), Some(&vec!["t3"]));
}

#[test]
fn a_press_or_a_key_goes_first_and_the_pointer_alone_does_not() {
    type Press = fn(&mut Runtime<App>);
    let presses: [(&str, Press); 2] = [
        ("a press", |runtime| {
            runtime.pointer_down(700.0, 400.0);
            runtime.pointer_up(700.0, 400.0);
        }),
        // Also one that does nothing.
        ("a key", |runtime| {
            runtime.key(KeyEvent::from(Key::Function(9)));
        }),
    ];
    for (name, press) in presses {
        let mut runtime = under_way();
        runtime.pointer_move(700.0, 400.0);
        passes(&mut runtime, 1.0);
        assert_eq!(asked(&runtime).len(), 1, "it only moved");
        press(&mut runtime);
        passes(&mut runtime, 1.0);
        assert_eq!(asked(&runtime), [vec!["t3"], vec![]], "{name}");
        passes(&mut runtime, 1_900.0);
        assert_eq!(asked(&runtime).len(), 2, "it did not rest");
        passes(&mut runtime, 200.0);
        assert_eq!(asked(&runtime).last(), Some(&vec!["t3"]));
    }
}

/// The computer may be off the network when the window is looked at again.
#[test]
fn for_a_hidden_window_only_those_come_that_wait_for_the_person() {
    let mut runtime = app();
    told(&mut runtime, |shell| {
        news(shell, "t3", ThreadState::Working);
        news(shell, "t5", ThreadState::Idle);
    });
    runtime.update(|app, tx| app.window_seen(false, tx));
    passes(&mut runtime, 1.0);
    assert_eq!(asked(&runtime), [["t4"]]);
    comes(&mut runtime, "t4");
    passes(&mut runtime, 10_000.0);
    assert_eq!(asked(&runtime), [vec!["t4"], vec![]]);
    told(&mut runtime, |shell| {
        news(shell, "t3", ThreadState::Completed)
    });
    passes(&mut runtime, 1.0);
    assert_eq!(asked(&runtime).last(), Some(&vec!["t3"]));
    comes(&mut runtime, "t3");
    assert_eq!(asked(&runtime).last(), Some(&vec![]));
    runtime.update(|app, tx| app.window_seen(true, tx));
    passes(&mut runtime, 2_000.0);
    assert_eq!(asked(&runtime).last(), Some(&vec!["t5"]));
}

#[test]
fn one_that_only_may_be_wanted_is_let_go_when_the_window_is_hidden() {
    let mut runtime = app();
    told(&mut runtime, |shell| {
        news(shell, "t3", ThreadState::Working);
        news(shell, "t4", ThreadState::Working);
        news(shell, "t5", ThreadState::Idle);
    });
    passes(&mut runtime, 1.0);
    assert_eq!(asked(&runtime), [["t5"]]);
    runtime.update(|app, tx| app.window_seen(false, tx));
    assert_eq!(asked(&runtime), [vec!["t5"], vec![]]);
    passes(&mut runtime, 10_000.0);
    assert_eq!(asked(&runtime).len(), 2);
}

/// The third and the fourth work, and the pointer has rested on the fifth.
fn with_the_pointer_on_a_row() -> Runtime<App> {
    let mut runtime = app();
    told(&mut runtime, |shell| {
        news(shell, "t3", ThreadState::Working);
        news(shell, "t4", ThreadState::Working);
        news(shell, "t5", ThreadState::Idle);
    });
    passes(&mut runtime, 1.0);
    comes(&mut runtime, "t5");
    settle(&mut runtime);
    assert_eq!(asked(&runtime), [vec!["t5"], vec![]]);
    point(&mut runtime, "t5");
    assert_eq!(asked(&runtime).last(), Some(&vec!["t5"]));
    assert_eq!(asked(&runtime).len(), 3, "by the pointer");
    runtime
}

fn point(runtime: &mut Runtime<App>, id: &str) {
    let ([x, y, w, h], _) = card(runtime, id);
    runtime.pointer_move(x + w / 2.0, y + h / 2.0);
    runtime.frame(FRAME);
    passes(runtime, 200.0);
}

/// Rune says nothing of a pointer that stays where it is while the window goes.
#[test]
fn a_row_under_the_pointer_holds_nothing_back_once_the_window_is_hidden() {
    let mut runtime = with_the_pointer_on_a_row();
    runtime.update(|app, tx| app.window_seen(false, tx));
    assert_eq!(asked(&runtime).last(), Some(&vec![]));
    told(&mut runtime, |shell| {
        news(shell, "t4", ThreadState::Completed)
    });
    // The list moves under the pointer.
    settle(&mut runtime);
    passes(&mut runtime, 2_000.0);
    assert_eq!(asked(&runtime).last(), Some(&vec!["t4"]));
    comes(&mut runtime, "t4");
    assert_eq!(asked(&runtime).last(), Some(&vec![]));

    runtime.update(|app, tx| app.window_seen(true, tx));
    told(&mut runtime, |shell| {
        news(shell, "t3", ThreadState::Completed)
    });
    passes(&mut runtime, 2_000.0);
    assert_eq!(asked(&runtime).last(), Some(&vec!["t3"]));
    comes(&mut runtime, "t3");
    settle(&mut runtime);
    runtime.pointer_move(1_000.0, 400.0);
    runtime.frame(FRAME);
    passes(&mut runtime, 1_000.0);
    assert_eq!(asked(&runtime).last(), Some(&vec![]));
    point(&mut runtime, "t5");
    assert_eq!(asked(&runtime).last(), Some(&vec!["t5"]));
}

#[test]
fn nor_once_the_window_is_closed() {
    let mut runtime = with_the_pointer_on_a_row();
    runtime.update(|app, _| app.outlives_window(|| {}));
    runtime.update(closing::closed);
    assert!(runtime.state.is_window_closed());
    assert_eq!(asked(&runtime).last(), Some(&vec![]));
    told(&mut runtime, |shell| {
        news(shell, "t4", ThreadState::Completed)
    });
    passes(&mut runtime, 2_000.0);
    assert_eq!(asked(&runtime).last(), Some(&vec!["t4"]));
}

/// One that is over has no more news, by which a slow one is asked for again.
#[test]
fn for_a_hidden_window_a_slow_one_comes_again_after_the_others() {
    let mut runtime = under_way();
    runtime.update(|app, tx| app.window_seen(false, tx));
    passes(&mut runtime, 4_000.0);
    assert_eq!(asked(&runtime), [vec!["t3"], vec![]]);
    passes(&mut runtime, 599_000.0);
    assert_eq!(asked(&runtime).len(), 2, "the machine is left alone");
    for id in ["t4", "t5", "t3"] {
        passes(&mut runtime, 1_000.0);
        assert_eq!(asked(&runtime).last(), Some(&vec![id]));
        comes(&mut runtime, id);
    }
    assert_eq!(asked(&runtime).last(), Some(&vec![]));
}

/// The machine got an older backup back: the copy still has the turn that the row lost.
#[test]
fn one_whose_last_turn_is_gone_comes_again() {
    let mut runtime = under_way();
    runtime.update(|app, tx| app.window_seen(false, tx));
    for id in ["t3", "t4", "t5"] {
        comes(&mut runtime, id);
    }
    assert_eq!(asked(&runtime).last(), Some(&vec![]));
    told(&mut runtime, |shell| {
        let row = { shell.threads.iter_mut() }.find(|row| row.id == "t4");
        Arc::make_mut(row.expect("the thread")).at -= 60_000;
    });
    passes(&mut runtime, 2_000.0);
    assert_eq!(asked(&runtime).last(), Some(&vec!["t4"]));
}

#[test]
fn eight_of_those_that_wait_come_and_five_with_the_others() {
    for (state, most) in [(ThreadState::Completed, 8), (ThreadState::Idle, 5)] {
        let mut runtime = app();
        told(&mut runtime, |shell| {
            let row = { shell.threads.iter() }.find(|row| row.id == "t4");
            let row = Arc::clone(row.expect("the thread"));
            for id in ["t2", "t3", "t4", "t5"] {
                news(shell, id, ThreadState::Working);
            }
            for number in 0..10 {
                let mut more = (*row).clone();
                more.id = format!("more-{number}");
                more.at += number;
                more.state = state;
                shell.threads.push(Arc::new(more));
            }
        });
        passes(&mut runtime, 1.0);
        let mut came = Vec::new();
        loop {
            let next = asked(&runtime)
                .last()
                .and_then(|threads| threads.first().copied());
            let Some(id) = next.map(str::to_owned) else {
                break;
            };
            comes(&mut runtime, &id);
            came.push(id);
        }
        let newest: Vec<_> = (0..10).rev().map(|it| format!("more-{it}")).collect();
        assert_eq!(came, newest[..most], "{state:?}");
        // Nor when the client has let the last one go.
        hears(&mut runtime, |view| view.beside = Arc::default());
        told(&mut runtime, |shell| {
            news(shell, "t2", ThreadState::Working)
        });
        passes(&mut runtime, 2_000.0);
        assert_eq!(asked(&runtime).last(), Some(&vec![]), "{state:?}");
    }
}

#[test]
fn it_ends_when_another_server_is_paired() {
    let mut runtime = under_way();
    runtime.state.put_aside_scripted("env-far");
    passes(&mut runtime, 1.0);
    let far = runtime.state.scripted_aside("env-far").expect("Far");
    let Server::Scripted(actions) = &far.server else {
        panic!("a scripted server");
    };
    assert_eq!(ahead_of(actions), [vec!["t3"], vec![]]);
}

thread_local! {
    static UP: std::cell::Cell<i64> = const { std::cell::Cell::new(0) };
}

#[test]
fn a_clock_that_is_set_back_does_not_keep_it_going() {
    let mut runtime = app();
    runtime.state.steady = || UP.get();
    UP.set(10_000);
    passes(&mut runtime, 1.0);
    assert_eq!(asked(&runtime), [["t3"]]);
    UP.set(14_000);
    passes(&mut runtime, -3_600_000.0);
    assert_eq!(asked(&runtime), [vec!["t3"], vec![]]);
}

/// What came is told by the client, as many bytes as were on the line.
#[test]
fn one_that_is_too_large_is_let_go_and_no_more_than_ten_megabytes_come_in_an_hour() {
    let mut runtime = under_way();
    let brings = |runtime: &mut Runtime<App>, id: &str, bytes: u64, all: u64| {
        hears(runtime, |view| {
            let threads = vec![(id.to_owned(), bytes)];
            view.brought = Brought { all, threads };
        });
    };
    brings(&mut runtime, "t3", 1_000_000, 1_000_000);
    assert_eq!(asked(&runtime).len(), 1);
    brings(&mut runtime, "t3", 1_000_001, 1_000_001);
    assert_eq!(asked(&runtime), [["t3"], ["t4"]]);
    // The rest of the third had been sent before it was let go.
    brings(&mut runtime, "t4", 100_000, 9_000_001);
    assert_eq!(asked(&runtime).len(), 2);
    comes(&mut runtime, "t4");
    assert_eq!(asked(&runtime).last(), Some(&vec![]));
    passes(&mut runtime, 3_600_000.0);
    assert_eq!(asked(&runtime).last(), Some(&vec![]));
    passes(&mut runtime, 60_000.0);
    assert_eq!(asked(&runtime).last(), Some(&vec!["t5"]));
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
    // It becomes one while a thread is under way.
    runtime.state.network_changed(metered);
    passes(&mut runtime, 1.0);
    assert_eq!(asked(&runtime), [vec!["t3"], vec![]]);
}
