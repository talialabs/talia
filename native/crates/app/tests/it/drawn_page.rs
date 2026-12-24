//! A page an agent showed that this computer draws: the process that does it, what a person does
//! to the page, and the server's picture where it cannot be drawn.

use std::cell::Cell;
use std::path::PathBuf;
use std::time::Duration;

use rune::Runtime;
use talia_native::app::html::{Place, Spot};
use talia_native::app::{App, Server};
use talia_native::html_scenes::ATTACHMENT;
use talia_native::scenes;
use talia_native_client::Action;
use talia_native_client::attached::Source;

use crate::server::until;
use crate::{scene_timed, settle};

/// The app, which is also the worker.
const PROGRAM: &str = env!("CARGO_BIN_EXE_talia-native");

thread_local! {
    static NOW: Cell<i64> = const { Cell::new(scenes::NOW) };
}

fn spot(runtime: &Runtime<App>) -> Spot {
    Spot {
        pane: runtime.state.main().expect("the main screen").pane(),
        place: Place::Conversation,
    }
}

/// The page's strips as they were painted, one under another.
fn painted(runtime: &Runtime<App>) -> Vec<u8> {
    let main = runtime.state.main().expect("the main screen");
    let shown = main.html.own.get(spot(runtime), ATTACHMENT);
    let strips = shown.expect("it is open").strips.values();
    strips.flat_map(|strip| strip.pixels.rgba()).collect()
}

fn is_painted(runtime: &Runtime<App>) -> bool {
    let main = runtime.state.main().expect("the main screen");
    let shown = main.html.own.get(spot(runtime), ATTACHMENT);
    shown.is_some_and(|shown| !shown.strips.is_empty()) && !main.own_pages_wait()
}

/// The conversation with the page, once it is painted. A test's app draws none by itself, so the
/// scene has first asked for the server's picture.
fn open() -> Runtime<App> {
    let mut runtime = scene_timed("html-page-here-dark", || NOW.get());
    pictures(&mut runtime);
    draw_with(&mut runtime);
    until(&mut runtime, "the page", is_painted);
    settle(&mut runtime);
    runtime
}

fn draw_with(runtime: &mut Runtime<App>) {
    // Long enough for a busy machine; no test waits it out.
    let patience = Duration::from_secs(120);
    let main = runtime.state.main_mut().expect("the main screen");
    main.set_page_program(PathBuf::from(PROGRAM), patience);
    settle(runtime);
}

/// The pictures of pages the server was asked for since this was last read.
fn pictures(runtime: &mut Runtime<App>) -> usize {
    let main = runtime.state.main_mut().expect("the main screen");
    let Server::Scripted(actions) = &mut main.server else {
        panic!("a scene has no server");
    };
    let actions = std::mem::take(actions);
    let is_picture = |action: &&Action| {
        matches!(action, Action::Fetch { source: Source::Own(path), .. }
            if path.starts_with("/api/talia/"))
    };
    actions.iter().filter(is_picture).count()
}

/// Where the page's element is.
fn frame(runtime: &Runtime<App>) -> [f32; 4] {
    let mut all = runtime.elements().into_iter();
    let page = all.find(|one| one.role == "document" && one.label.as_deref() == Some("Lamp hours"));
    page.expect("the page").rect
}

/// Whether the server's picture has the page's place.
fn is_picture(runtime: &Runtime<App>) -> bool {
    let mut all = runtime.elements().into_iter();
    all.any(|one| one.key.as_deref() == Some("wait-0"))
}

/// A place in the page: a part of its width, and so far down.
fn at(runtime: &Runtime<App>, along: f32, down: f32) -> (f32, f32) {
    let [left, top, wide, _] = frame(runtime);
    (left + wide * along, top + down)
}

fn kill(runtime: &mut Runtime<App>) {
    let main = runtime.state.main().expect("the main screen");
    let worker = main.page_worker().expect("a process");
    let killed = std::process::Command::new("kill")
        .args(["-9", &worker.to_string()])
        .status()
        .expect("kill runs");
    assert!(killed.success());
    let is_other = move |runtime: &Runtime<App>| {
        let main = runtime.state.main().expect("the main screen");
        main.page_worker() != Some(worker)
    };
    until(runtime, "that it is noticed", is_other);
}

#[test]
fn a_page_is_drawn_here_and_no_picture_is_asked_for() {
    let mut runtime = open();
    assert!(!is_picture(&runtime));
    assert_eq!(pictures(&mut runtime), 0);
    let main = runtime.state.main().expect("the main screen");
    let shown = main.html.own.get(spot(&runtime), ATTACHMENT);
    let (wide, tall) = shown.and_then(|one| one.size()).expect("a size");
    let rect = frame(&runtime);
    let is_as_large = (rect[2] - wide).abs() < 1.0 && (rect[3] - tall).abs() < 1.0;
    assert!(is_as_large, "{rect:?} {wide} {tall}");
    let pixels = painted(&runtime);
    // The bars are there, in the colours of the theme.
    let blue = pixels.as_chunks::<4>().0.iter();
    let blue = blue.filter(|pixel| pixel[2] > 200 && pixel[0] < 100);
    assert!(blue.count() > 1000);
}

#[test]
fn the_mouse_and_the_page_know_of_each_other() {
    let mut runtime = open();
    let still = painted(&runtime);
    // Over a lamp's row its script shows the hours.
    let (x, y) = at(&runtime, 0.3, 105.0);
    runtime.pointer_move(x, y);
    until(&mut runtime, "the page's own words", |runtime| {
        painted(runtime) != still
    });
    // Over what has a `title` the app shows it, once the mouse rests.
    let (x, y) = at(&runtime, 0.85, 40.0);
    runtime.pointer_move(x, y);
    settle(&mut runtime);
    until(&mut runtime, "the title's words", |runtime| {
        NOW.set(NOW.get() + 100);
        runtime.find("page-hint").is_some()
    });
    runtime.pointer_move(1.0, 1.0);
    until(&mut runtime, "that all is as it was", |runtime| {
        painted(runtime) == still
    });
    settle(&mut runtime);
    assert!(runtime.find("page-hint").is_none());
}

#[test]
fn a_page_that_needs_a_browser_is_the_servers_picture() {
    let mut runtime = open();
    let words = "<canvas></canvas>".to_owned();
    let main = runtime.state.main_mut().expect("the main screen");
    main.own_text(ATTACHMENT, Some(words));
    settle(&mut runtime);
    until(&mut runtime, "that it is refused", |runtime| {
        let main = runtime.state.main().expect("the main screen");
        !main.html.own.draws(ATTACHMENT)
    });
    settle(&mut runtime);
    assert!(is_picture(&runtime));
}

#[test]
fn a_page_outlives_its_process_once() {
    let mut runtime = open();
    let before = painted(&runtime);
    kill(&mut runtime);
    // What was painted stays, and the next process goes on with it.
    assert!(painted(&runtime) == before);
    let main = runtime.state.main().expect("the main screen");
    assert!(main.html.own.draws(ATTACHMENT));
    kill(&mut runtime);
    settle(&mut runtime);
    let main = runtime.state.main().expect("the main screen");
    assert!(!main.html.own.draws(ATTACHMENT));
    assert!(is_picture(&runtime));
}
