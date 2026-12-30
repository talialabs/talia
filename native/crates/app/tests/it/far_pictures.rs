//! The pictures of a server that is not on this computer: what is asked for, and in which order
//! (`viewer/ahead.rs`). The server answers only when a test says so.

use std::sync::Arc;

use rune::Runtime;
use talia_native::app::App;
use talia_native::viewer_scenes::serve;
use talia_native_client::client::InUse;
use talia_native_client::thread::{Item, Kind};

use crate::conversation::{pictures_asked, sent_in, twelve_pictures};
use crate::window::main_of;
use crate::{goes_on, later, scene_timed, settle};

/// Another computer in the home network, and a server on this one.
const FAR: &str = "http://192.168.1.20:3773";
const NEAR: &str = "http://127.0.0.1:3773";

/// So many messages with a picture each, `shot-0` the oldest.
const PICTURES: usize = 24;

fn place(id: &str) -> usize {
    id["shot-".len()..].parse().expect("its place")
}

/// A thread of [`PICTURES`] pictures from a server at `origin`, opened at its end.
fn opened(origin: &str) -> Runtime<App> {
    let mut runtime = scene_timed("sent-pictures", goes_on);
    let sent: Item = sent_in(main_of(&runtime).view.thread.as_ref().expect("a thread"));
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.view.way = Some(InUse {
            saved: origin.to_owned(),
            origin: origin.to_owned(),
            refused: Vec::new(),
            pairs: false,
        });
        main.open_thread("t3");
        let mut view = main.view.clone();
        let mut thread = (**view.thread.as_ref().expect("a thread")).clone();
        thread.id = "t3".to_owned();
        let both = [twelve_pictures(&sent, "old"), twelve_pictures(&sent, "new")];
        let items = both.concat().into_iter().enumerate().map(|(at, mut item)| {
            let one = Arc::make_mut(&mut item);
            one.id = format!("sent-{at}");
            one.message = Some(one.id.clone());
            if let Kind::User { attachments, .. } = &mut one.kind {
                attachments[0]["id"] = format!("shot-{at}").into();
            }
            item
        });
        thread.items = items.collect::<Vec<_>>().into();
        view.thread = Some(Arc::new(thread));
        main.show_at_once(view);
    });
    settle(&mut runtime);
    runtime
}

/// The places of the pictures that were asked for so far, in their order.
fn asked(runtime: &Runtime<App>) -> Vec<usize> {
    let asked = pictures_asked(runtime).into_iter();
    let ours = asked.filter(|id| id.starts_with("shot-"));
    let places = ours.map(|id| place(&id));
    places.filter(|at| *at < PICTURES).collect()
}

/// The server answers all that was asked, and the app looks again.
fn served(runtime: &mut Runtime<App>) {
    runtime.update(|app, tx| {
        serve(app.main_mut().expect("the main screen"));
        talia_native::app::poll(app, 0.0, tx);
    });
    settle(runtime);
}

/// Until the app asks for no more.
fn all_served(runtime: &mut Runtime<App>) {
    let mut before = usize::MAX;
    while before != asked(runtime).len() {
        before = asked(runtime).len();
        served(runtime);
    }
}

fn wheel(runtime: &mut Runtime<App>, by: f32) {
    runtime.wheel(800.0, 450.0, by);
    settle(runtime);
}

/// Opened and left alone. Returns those that were asked for, the lowest first.
fn left_alone(origin: &str) -> (Runtime<App>, Vec<usize>) {
    let mut runtime = opened(origin);
    all_served(&mut runtime);
    later(10.0);
    served(&mut runtime);
    let mut seen = asked(&runtime);
    seen.sort_unstable();
    (runtime, seen)
}

#[test]
fn from_another_computer_only_what_is_just_beyond_the_screen_is_got_ahead() {
    // While those on the screen are on their way.
    let first = asked(&opened(FAR));
    let (_, far) = left_alone(FAR);
    let (_, near) = left_alone(NEAR);
    let (top, count) = (far[0], far.len());
    assert!(count < 8, "{far:?}");
    assert_eq!(far, (top..PICTURES).collect::<Vec<_>>());
    // The highest of them is off the screen, and waited for those on it.
    assert!(!first.is_empty() && !first.contains(&top), "{first:?}");
    // A server on this computer: more above what is on the screen follow.
    assert!(near.len() >= count + 6, "{near:?}");
    assert_eq!(near, (near[0]..PICTURES).collect::<Vec<_>>());
}

#[test]
fn a_first_small_scroll_from_rest_shows_no_empty_box() {
    let (mut runtime, _) = left_alone(FAR);
    // Less than the margin, and the server says nothing more.
    wheel(&mut runtime, 200.0);
    // The boxes that wait, by the height of their middle: under -60 none of them shows.
    let shown: Vec<f32> = (0..PICTURES)
        .filter_map(|at| runtime.find(&format!("picture-room:shot-{at}")))
        .map(|(_, middle)| middle)
        .filter(|middle| *middle > -60.0)
        .collect();
    assert!(shown.is_empty(), "{shown:?}");
}

#[test]
fn a_slow_scroll_gets_the_next_ones_above_and_stops_with_it() {
    let (mut runtime, seen) = left_alone(FAR);
    let top = seen[0];
    // Somewhat past the next picture.
    for _ in 0..3 {
        wheel(&mut runtime, 120.0);
        served(&mut runtime);
    }
    later(1.0);
    all_served(&mut runtime);
    let mut new = asked(&runtime).split_off(seen.len());
    new.sort_unstable();
    // Those that came near the screen, and at most one beyond them.
    assert!((1..=3).contains(&new.len()), "{new:?}");
    assert_eq!(new, (top - new.len()..top).collect::<Vec<_>>());
    later(10.0);
    all_served(&mut runtime);
    assert_eq!(asked(&runtime).len(), seen.len() + new.len());
}

#[test]
fn a_flick_asks_for_few_on_the_way_and_for_those_where_it_ends() {
    let (mut runtime, seen) = left_alone(FAR);
    // Nothing comes while it flies.
    for _ in 0..40 {
        wheel(&mut runtime, 600.0);
    }
    let flying = asked(&runtime).split_off(seen.len());
    // Three at a time.
    assert!(flying.len() <= 3, "{flying:?}");
    assert!(!flying.contains(&0), "{flying:?}");
    later(1.0);
    all_served(&mut runtime);
    let mut there = asked(&runtime).split_off(seen.len() + flying.len());
    there.sort_unstable();
    // The first messages, which are on the screen now; those passed over are not asked for.
    assert_eq!(there.first(), Some(&0), "{there:?}");
    assert!(there.len() < 8, "{there:?}");
    assert_eq!(there, (0..there.len()).collect::<Vec<_>>());
    let all = asked(&runtime);
    assert!(all.len() < PICTURES, "{all:?}");

    // And back: what is here is not asked for again, and again only few on the way.
    for _ in 0..40 {
        wheel(&mut runtime, -600.0);
    }
    later(1.0);
    all_served(&mut runtime);
    let mut every = asked(&runtime);
    let count = every.len();
    every.sort_unstable();
    every.dedup();
    assert_eq!(every.len(), count, "each once");
    assert!(count < PICTURES, "{every:?}");
}
