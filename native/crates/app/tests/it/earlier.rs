//! The pages before what is loaded come by themselves until the conversation fills its window: also
//! when all that a page holds are steps of a long turn, which is one line.

use std::sync::Arc;

use rune::Runtime;
use talia_native::app::App;
use talia_native_client::connection::State;
use talia_native_client::tabs::Direction;
use talia_native_client::thread::{Item, Kind, Older, ThreadView};
use talia_native_client::unloaded::Unloaded;
use talia_native_client::{Action, Beside, View};

use crate::window::{actions, main_of};
use crate::{FRAME, scene, settle};

fn drawn(runtime: &mut Runtime<App>) {
    for _ in 0..120 {
        runtime.frame(FRAME);
    }
    settle(runtime);
}

/// The client's next view.
fn sees(runtime: &mut Runtime<App>, change: impl FnOnce(&mut View)) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        change(&mut view);
        main.show_at_once(view);
    });
    drawn(runtime);
}

fn shows(runtime: &mut Runtime<App>, thread: ThreadView) {
    sees(runtime, |view| view.thread = Some(Arc::new(thread)));
}

/// A thread of finished turns: each one message of the user, so many steps and a short answer.
fn turns(runtime: &Runtime<App>, steps: &[usize]) -> ThreadView {
    let view = &main_of(runtime).view;
    let mut thread = view.thread.as_deref().expect("a thread").clone();
    let like = |id: &str| {
        let mut items = thread.items.iter();
        items.find(|item| item.id == id).expect(id).clone()
    };
    let (ask, step, answer) = (like("ask"), like("look"), like("done"));
    let mut items = Vec::new();
    let mut runs = Vec::new();
    for (turn, steps) in steps.iter().enumerate() {
        let mut run = thread.runs[0].clone();
        run.id = format!("turn-{turn}");
        let mut add = |like: &Arc<Item>, id: String| {
            let mut item = (**like).clone();
            item.message = matches!(item.kind, Kind::User { .. }).then(|| id.clone());
            (item.id, item.run) = (id, Some(run.id.clone()));
            items.push(Arc::new(item));
        };
        add(&ask, format!("ask-{turn}"));
        for n in 0..*steps {
            add(&step, format!("step-{turn}-{n}"));
        }
        add(&answer, format!("answer-{turn}"));
        runs.push(run);
    }
    (thread.items, thread.runs) = (items.into(), runs.into());
    thread
}

/// `whole` without its first `left_out` items.
fn part(whole: &ThreadView, left_out: usize) -> ThreadView {
    let mut thread = whole.clone();
    thread.items = whole.items[left_out..].into();
    thread.older = match left_out {
        0 => Older::None,
        _ => Older::More,
    };
    thread
}

fn asked(runtime: &Runtime<App>) -> usize {
    { actions(runtime).iter() }
        .filter(|action| matches!(action, Action::LoadOlder))
        .count()
}

fn says(runtime: &Runtime<App>, words: &str) -> bool {
    let mut elements = runtime.elements().into_iter();
    elements.any(|one| one.text.as_deref() == Some(words))
}

/// The top and the lower edge of an element, if it is drawn.
fn edges(runtime: &Runtime<App>, key: &str) -> Option<(f32, f32)> {
    let elements = runtime.elements();
    let found = elements
        .iter()
        .find(|one| one.key.as_deref() == Some(key))?;
    Some((found.rect[1], found.rect[1] + found.rect[3]))
}

/// Opens `whole` at its last `first` items, and gives the `page` items before them as often as they
/// are asked for. How many pages that were, and how many items are still left out.
fn opens(
    runtime: &mut Runtime<App>,
    whole: &ThreadView,
    first: usize,
    page: usize,
) -> (usize, usize) {
    let (mut left_out, mut pages) = (whole.items.len() - first, 0);
    let before = asked(runtime);
    shows(runtime, part(whole, left_out));
    while asked(runtime) > before + pages {
        pages += 1;
        assert_eq!(asked(runtime), before + pages, "one ask for a page");
        let mut loading = part(whole, left_out);
        loading.older = Older::Loading;
        shows(runtime, loading);
        assert!(says(runtime, "Loading earlier messages…"));
        left_out = left_out.saturating_sub(page);
        shows(runtime, part(whole, left_out));
    }
    (pages, left_out)
}

#[test]
fn a_long_turn_that_is_one_line_loads_on_until_its_message_and_the_window_is_full() {
    let mut runtime = scene("one-fold");
    let mut steps = vec![2; 60];
    steps.push(300);
    let whole = turns(&runtime, &steps);
    let (pages, left_out) = opens(&mut runtime, &whole, 75, 60);
    // 227 items of the last turn were left out, and some short turns go before it.
    assert!((4..=5).contains(&pages), "{pages} pages");
    assert!(left_out > 0, "not the whole thread");
    let (top, _) = edges(&runtime, "ask-60").expect("what the user wrote");
    let (window, _) = edges(&runtime, "timeline").expect("the conversation");
    assert!(top > window, "it is in sight");
    assert!(edges(&runtime, "earlier").is_none_or(|(_, end)| end <= window));
}

#[test]
fn several_long_turns_in_a_row_load_until_the_window_is_full() {
    let mut runtime = scene("one-fold");
    let whole = turns(&runtime, &[150; 30]);
    let (pages, left_out) = opens(&mut runtime, &whole, 75, 60);
    assert!(left_out > 0, "not the whole thread, in {pages} pages");
    let (window, _) = edges(&runtime, "timeline").expect("the conversation");
    assert!(edges(&runtime, "earlier").is_none_or(|(_, end)| end <= window));
    for turn in [27, 28, 29] {
        assert!(edges(&runtime, &format!("ask-{turn}")).is_some(), "{turn}");
    }
}

#[test]
fn what_is_read_stays_where_it_is_while_steps_come_that_do_not_show() {
    let mut runtime = scene("one-fold");
    let whole = turns(&runtime, &[300]);
    shows(&mut runtime, part(&whole, 227));
    let before = edges(&runtime, "answer-0").expect("the answer");
    for left_out in [167, 107, 47] {
        shows(&mut runtime, part(&whole, left_out));
        assert_eq!(edges(&runtime, "answer-0"), Some(before), "{left_out}");
        assert!(says(&runtime, "Loading earlier messages…"), "{left_out}");
    }
}

#[test]
fn a_thread_opened_before_there_is_a_connection_loads_on_when_it_comes() {
    let mut runtime = scene("one-fold");
    let whole = turns(&runtime, &[2, 300]);
    let connects = |to: State| move |view: &mut View| view.connection = to;
    sees(&mut runtime, connects(State::Connecting { failures: 0 }));
    shows(&mut runtime, part(&whole, 231));
    // What is asked now nobody hears.
    let before = asked(&runtime);
    sees(&mut runtime, connects(State::Connected { failures: 0 }));
    assert_eq!(asked(&runtime), before + 1);
}

/// The clock stands still, so an ask that was lost would keep the next one back.
#[test]
fn a_reader_at_the_top_before_there_is_a_connection_gets_the_page_when_it_comes() {
    let mut runtime = scene("one-fold");
    let whole = turns(&runtime, &[2; 40]);
    let connects = |to: State| move |view: &mut View| view.connection = to;
    sees(&mut runtime, connects(State::Connecting { failures: 0 }));
    shows(&mut runtime, part(&whole, 40));
    let before = asked(&runtime);
    runtime.wheel(600.0, 400.0, 100_000.0);
    drawn(&mut runtime);
    assert!(edges(&runtime, "earlier").is_some(), "at the top");
    assert_eq!(asked(&runtime), before, "nobody would hear it");
    sees(&mut runtime, connects(State::Connected { failures: 0 }));
    assert_eq!(asked(&runtime), before + 1);
}

#[test]
fn a_page_that_failed_is_asked_for_by_a_press_only_and_then_it_goes_on() {
    let mut runtime = scene("one-fold");
    let whole = turns(&runtime, &[2, 300]);
    shows(&mut runtime, part(&whole, 231));
    let before = asked(&runtime);
    let of = |older: Older| {
        let mut thread = part(&whole, 231);
        thread.older = older;
        thread
    };
    let failed = |older: Older| {
        let mut thread = of(older);
        let why = "The server did not answer in time.".to_owned();
        thread.older_why = Some(Arc::new(Unloaded { why, again: true }));
        thread
    };
    shows(&mut runtime, of(Older::Loading));
    shows(&mut runtime, failed(Older::Failed));
    let why = "Couldn't load earlier messages: The server did not answer in time.";
    assert!(says(&runtime, why));
    assert_eq!(asked(&runtime), before);
    runtime.click("earlier");
    settle(&mut runtime);
    assert_eq!(asked(&runtime), before + 1);
    shows(&mut runtime, failed(Older::Loading));
    assert!(says(&runtime, why), "until the answer");
    assert!(says(&runtime, "Retrying…"));
    runtime.click("earlier");
    settle(&mut runtime);
    assert_eq!(asked(&runtime), before + 1, "not twice");
    shows(&mut runtime, part(&whole, 171));
    assert_eq!(asked(&runtime), before + 2);
}

#[test]
fn the_conversation_beside_it_loads_on_too() {
    let mut runtime = scene("one-fold");
    let whole = turns(&runtime, &[2, 300]);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let left = main.pane();
        main.open_beside("t4", Direction::Right);
        main.focus_pane(left);
    });
    let there = |older: Older, left_out: usize| {
        let mut thread = part(&whole, left_out);
        "t4".clone_into(&mut thread.id);
        thread.older = older;
        let one = Beside {
            thread: Arc::new(thread),
            changes: None,
            no_repository: false,
            details: Arc::default(),
        };
        move |view: &mut View| view.beside = Arc::new([("t4".to_owned(), one)].into())
    };
    let asked = |runtime: &Runtime<App>| {
        { actions(runtime).iter() }
            .filter(|action| matches!(action, Action::LoadOlderOf(thread) if thread == "t4"))
            .count()
    };
    sees(&mut runtime, there(Older::More, 231));
    assert_eq!(asked(&runtime), 1);
    for (page, left_out) in [(2, 171), (3, 111), (4, 51)] {
        sees(&mut runtime, there(Older::Loading, left_out + 60));
        sees(&mut runtime, there(Older::More, left_out));
        assert_eq!(asked(&runtime), page);
    }
}

/// One turn of a wheel that turns 60 times a second, and the frame after it.
fn turn(runtime: &mut Runtime<App>) {
    runtime.wheel(600.0, 400.0, 120.0);
    crate::later(FRAME);
    runtime.frame(FRAME);
}

/// The web app asks 2,400 points before the top at the most, which a fast wheel is through before
/// the page is there.
#[test]
fn a_fast_wheel_asks_long_before_the_top_and_once() {
    let mut runtime = crate::scene_timed("one-fold", crate::goes_on);
    let whole = turns(&runtime, &[2; 300]);
    shows(&mut runtime, part(&whole, 600));
    drawn(&mut runtime);
    let before = asked(&runtime);
    let asks = (0..400).any(|_| {
        turn(&mut runtime);
        asked(&runtime) > before
    });
    assert!(asks, "it is asked for");
    let mut loading = part(&whole, 600);
    loading.older = Older::Loading;
    let there = |runtime: &Runtime<App>| {
        let (window, _) = edges(runtime, "timeline").expect("the conversation");
        edges(runtime, "earlier").is_some_and(|(_, end)| end > window)
    };
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        view.thread = Some(Arc::new(loading));
        main.show_at_once(view);
    });
    let left = (0..400).take_while(|_| {
        turn(&mut runtime);
        !there(&runtime)
    });
    let left = left.count();
    assert!(left > 30, "only {left} turns before the top");
    assert_eq!(asked(&runtime), before + 1, "one page at a time");
}

#[test]
fn a_thread_that_is_only_opened_loads_no_page_ahead() {
    let mut runtime = crate::scene_timed("one-fold", crate::goes_on);
    let whole = turns(&runtime, &[2; 300]);
    let before = asked(&runtime);
    shows(&mut runtime, part(&whole, 600));
    crate::double_press::wait(&mut runtime, 3.0);
    assert_eq!(asked(&runtime), before);
}
