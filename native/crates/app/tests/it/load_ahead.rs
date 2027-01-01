//! A thread is loaded before it is opened: what the server is asked while the pointer is on the
//! rows of the list.

use std::sync::Arc;

use rune::{Key, KeyEvent, Runtime};
use talia_native::app::{App, poll};
use talia_native_client::{Action, Beside};

use crate::drag_motion::card;
use crate::list_motion::told;
use crate::palette::chord;
use crate::short_drag::{rect, short_in};
use crate::tidy::full_list;
use crate::window::{actions, main_of};
use crate::{FRAME, SIZE, goes_on, later, scene, scene_timed, settle};

/// The clock goes on, and the window wakes for it.
fn passes(runtime: &mut Runtime<App>, millis: f64) {
    later(millis / 1_000.0);
    runtime.update(|app, tx| {
        poll(app, 0.0, tx);
    });
    runtime.frame(FRAME);
}

/// What the server was told to load ahead, one after the other.
fn ahead(runtime: &Runtime<App>) -> Vec<Vec<&str>> {
    { actions(runtime).iter() }
        .filter_map(|action| match action {
            Action::Ahead(threads) => Some(threads.iter().map(String::as_str).collect()),
            _ => None,
        })
        .collect()
}

fn point(runtime: &mut Runtime<App>, row: [f32; 4]) -> (f32, f32) {
    let [x, y, w, h] = row;
    let at = (x + w / 2.0, y + h / 2.0);
    runtime.pointer_move(at.0, at.1);
    runtime.frame(FRAME);
    at
}

fn point_card(runtime: &mut Runtime<App>, id: &str) -> (f32, f32) {
    point(runtime, card(runtime, id).0)
}

fn cards() -> Runtime<App> {
    let mut runtime = scene_timed("several", goes_on);
    full_list(&mut runtime, &[]);
    runtime
}

#[test]
fn a_row_is_loaded_once_the_pointer_rests_on_it_and_let_go_after_it_has_left() {
    let (mut list, _folder) = short_in("several", SIZE, goes_on);
    full_list(&mut list, &[]);
    let rows = [(cards(), "card"), (list, "short")];
    for (mut runtime, row) in rows {
        let at = match row {
            "card" => card(&runtime, "t29").0,
            _ => rect(&runtime, "t29"),
        };
        point(&mut runtime, at);
        passes(&mut runtime, 149.0);
        assert!(ahead(&runtime).is_empty(), "{row}");
        passes(&mut runtime, 1.0);
        assert_eq!(ahead(&runtime), [["t29"]], "{row}");
        // It rests on, and nothing is said again.
        passes(&mut runtime, 5_000.0);
        assert_eq!(ahead(&runtime).len(), 1, "{row}");
        runtime.pointer_move(1_000.0, 400.0);
        runtime.frame(FRAME);
        passes(&mut runtime, 999.0);
        assert_eq!(ahead(&runtime).len(), 1, "{row}");
        passes(&mut runtime, 1.0);
        assert_eq!(ahead(&runtime), [vec!["t29"], vec![]], "{row}");
    }
}

#[test]
fn a_press_loads_at_once_and_what_the_pointer_passes_over_is_not_loaded() {
    let mut runtime = cards();
    for id in ["t30", "t29", "t28"] {
        point_card(&mut runtime, id);
        passes(&mut runtime, 100.0);
    }
    assert!(ahead(&runtime).is_empty());
    let (x, y) = point_card(&mut runtime, "t27");
    runtime.pointer_down(x, y);
    runtime.frame(FRAME);
    assert_eq!(ahead(&runtime), [["t27"]]);
    runtime.pointer_up(x, y);
    runtime.frame(FRAME);
    assert_eq!(main_of(&runtime).thread_id(), Some("t27"));
}

#[test]
fn no_more_than_two_are_loaded_ahead() {
    let mut runtime = cards();
    for id in ["t30", "t29", "t28"] {
        point_card(&mut runtime, id);
        passes(&mut runtime, 160.0);
    }
    let two = [vec!["t30"], vec!["t30", "t29"], vec!["t29", "t28"]];
    assert_eq!(ahead(&runtime), two);
}

#[test]
fn a_list_scrolled_under_a_resting_pointer_loads_nothing_until_it_stands() {
    let mut runtime = cards();
    let (x, y) = point_card(&mut runtime, "t28");
    let before = card(&runtime, "t28").0[1];
    for _ in 0..12 {
        runtime.wheel(x, y, -12.0);
        runtime.frame(FRAME);
        passes(&mut runtime, 60.0);
    }
    assert!(ahead(&runtime).is_empty(), "{:?}", ahead(&runtime));
    assert!(card(&runtime, "t28").0[1] < before - 83.0, "it stood");
    // Rune tells which row came under it a moment after the last turn of the wheel.
    for _ in 0..60 {
        runtime.frame(FRAME);
    }
    passes(&mut runtime, 149.0);
    assert!(ahead(&runtime).is_empty(), "{:?}", ahead(&runtime));
    passes(&mut runtime, 1.0);
    let under = { ahead(&runtime).into_iter().flatten() }.collect::<Vec<_>>();
    assert_eq!(under.len(), 1, "{under:?}");
    let [_, top, _, height] = card(&runtime, under[0]).0;
    assert!((top..top + height).contains(&y), "{under:?} is not there");
}

/// One that writes on under a resting pointer would draw the window anew at every word.
#[test]
fn news_of_a_thread_that_is_only_loaded_ahead_draws_nothing() {
    let mut runtime = scene("tools");
    let main = runtime.state.main_mut().expect("the main screen");
    let mut view = main.view.clone();
    let one = Beside {
        thread: view.thread.clone().expect("a thread"),
        changes: None,
        no_repository: false,
        details: Arc::default(),
    };
    view.beside = Arc::new([("ahead".to_owned(), one.clone())].into());
    let before = main.view.clone();
    main.show_at_once(view.clone());
    assert!(main.draws_as(&before), "it was drawn");
    // The open one, by contrast.
    let open = main.thread_id().expect("a thread").to_owned();
    view.beside = Arc::new([(open, one)].into());
    let before = main.view.clone();
    main.show_at_once(view);
    assert!(!main.draws_as(&before), "it was not drawn");
}

/// A thread that is gone is not asked for.
#[test]
fn a_thread_that_leaves_the_list_is_let_go() {
    let mut runtime = cards();
    point_card(&mut runtime, "t28");
    passes(&mut runtime, 150.0);
    told(&mut runtime, |shell| {
        shell.threads.retain(|row| row.id != "t28")
    });
    settle(&mut runtime);
    passes(&mut runtime, 1.0);
    assert!(!ahead(&runtime).last().expect("said").contains(&"t28"));
}

/// The pointer goes from the row into the menu, and nobody knows how long the menu is read.
#[test]
fn a_thread_stays_loaded_while_its_menu_is_open() {
    let mut runtime = cards();
    let (x, y) = point_card(&mut runtime, "t27");
    passes(&mut runtime, 50.0);
    runtime.secondary_down(x, y);
    runtime.secondary_up(x, y);
    runtime.frame(FRAME);
    assert_eq!(ahead(&runtime), [["t27"]]);
    runtime.pointer_move(1_000.0, 400.0);
    runtime.frame(FRAME);
    passes(&mut runtime, 5_000.0);
    assert_eq!(ahead(&runtime).len(), 1);
    runtime.update(|app, _| {
        app.main_mut().expect("the main screen").close_row_menu();
    });
    passes(&mut runtime, 0.0);
    passes(&mut runtime, 999.0);
    assert_eq!(ahead(&runtime).len(), 1);
    passes(&mut runtime, 1.0);
    assert_eq!(ahead(&runtime), [vec!["t27"], vec![]]);
}

/// Return has no pointer that rests on a row before it: the lit row is loaded once it stays lit.
#[test]
fn what_return_opens_in_the_palette_is_loaded_once_the_typing_rests() {
    let mut runtime = cards();
    runtime.pointer_move(1_000.0, 400.0);
    let title = { main_of(&runtime).view.shell.thread("t27") }
        .expect("the thread")
        .title
        .clone();
    chord(&mut runtime);
    for letter in title.chars() {
        passes(&mut runtime, 100.0);
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
        runtime.frame(FRAME);
    }
    passes(&mut runtime, 149.0);
    assert!(ahead(&runtime).is_empty(), "{:?}", ahead(&runtime));
    passes(&mut runtime, 1.0);
    assert_eq!(ahead(&runtime), [["t27"]]);
    // It is read for a while, and Return finds it loaded.
    passes(&mut runtime, 5_000.0);
    assert_eq!(ahead(&runtime).len(), 1);
    runtime.key(KeyEvent::from(Key::Enter));
    runtime.frame(FRAME);
    assert_eq!(main_of(&runtime).thread_id(), Some("t27"));
    assert_eq!(ahead(&runtime).len(), 1);
}
