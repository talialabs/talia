//! A page an agent showed that this computer draws: the process that does it, what a person does
//! to the page, and what stands there when it cannot be drawn.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rune::{Key, KeyEvent, Runtime};
use talia_native::app::browser::Pressed;
use talia_native::app::html::{Place, Spot};
use talia_native::app::own_page::Failed;
use talia_native::app::{App, Main, Server};
use talia_native::html_scenes::ATTACHMENT;
use talia_native::page::host::{Lost, Worker};
use talia_native::page::wire::Ask;
use talia_native::scenes;
use talia_native_client::attached::Source;
use talia_native_client::connection::State as Connection;
use talia_native_client::tabs::Direction;
use talia_native_client::{Action, Event, NOT_REACHED, Refusal};
use talia_native_page::{Input, Keys, Look, Mouse, Size};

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

/// The conversation with the page, once it is painted. A test's app draws none by itself.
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

/// How often the server was asked for something of this page since this was last read.
fn asked_for(main: &mut Main, attachment: &str) -> usize {
    let Server::Scripted(actions) = &mut main.server else {
        panic!("a scene has no server");
    };
    let actions = std::mem::take(actions);
    let is_of = |action: &&Action| format!("{action:?}").contains(attachment);
    actions.iter().filter(is_of).count()
}

/// Where the page's element is.
fn frame(runtime: &Runtime<App>) -> [f32; 4] {
    let mut all = runtime.elements().into_iter();
    let page = all.find(|one| one.role == "document" && one.label.as_deref() == Some("Lamp hours"));
    page.expect("the page").rect
}

/// Whether an element of this key is there.
fn has(runtime: &Runtime<App>, key: &str) -> bool {
    let mut all = runtime.elements().into_iter();
    all.any(|one| one.key.as_deref() == Some(key))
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
    assert!(!has(&runtime, "page-failed") && !has(&runtime, "page-lacks"));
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
fn a_page_with_a_film_is_shown_without_it_and_says_so() {
    let mut runtime = open();
    let words = "<p>before</p><video></video>".to_owned();
    let main = runtime.state.main_mut().expect("the main screen");
    main.own_text(ATTACHMENT, Some(words));
    settle(&mut runtime);
    until(&mut runtime, "what it lacks", |runtime| {
        let main = runtime.state.main().expect("the main screen");
        main.html.own.lacks(ATTACHMENT) == Some("it has a <video>")
    });
    until(&mut runtime, "the page", is_painted);
    settle(&mut runtime);
    assert!(has(&runtime, "page-lacks"));
    assert_eq!(pictures(&mut runtime), 0);
}

#[test]
fn a_page_whose_text_does_not_come_says_so_and_can_be_asked_again() {
    let mut runtime = open();
    let main = runtime.state.main_mut().expect("the main screen");
    main.own_text(ATTACHMENT, None);
    settle(&mut runtime);
    assert!(has(&runtime, "page-failed"));
    runtime.click("retry");
    settle(&mut runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    main.own_text(ATTACHMENT, Some("<p>here</p>".to_owned()));
    settle(&mut runtime);
    until(&mut runtime, "the page", is_painted);
    assert!(!has(&runtime, "page-failed"));
}

#[test]
fn a_page_whose_connection_broke_is_asked_for_again() {
    let mut runtime = open();
    let main = runtime.state.main_mut().expect("the main screen");
    let page = (
        Spot {
            pane: main.pane(),
            place: Place::Conversation,
        },
        "scene-late-html".to_owned(),
    );
    let size = Size {
        width: 400.0,
        scale: 1.0,
    };
    let Server::Scripted(actions) = &mut main.server else {
        panic!("a scene has no server");
    };
    actions.clear();
    main.own_page_sized(&page, size, 1.0, &Look::default(), NOW.get());
    let Server::Scripted(actions) = &mut main.server else {
        panic!("a scene has no server");
    };
    let number = actions.iter().find_map(|action| match action {
        Action::Call { number, .. } => Some(*number),
        _ => None,
    });
    let broken = Refusal {
        tag: NOT_REACHED.to_owned(),
        text: String::new(),
    };
    main.heard(Event::Answered {
        number: number.expect("it is asked for"),
        answer: Err(broken),
    });
    assert_eq!(main.html.own.failed(&page.1), None);
    asked_for(main, &page.1);
    main.own_page_sized(&page, size, 1.0, &Look::default(), NOW.get());
    assert_eq!(asked_for(main, &page.1), 1);
}

#[test]
fn a_page_that_could_not_be_loaded_is_asked_for_again_with_the_next_connection() {
    let mut runtime = open();
    let main = runtime.state.main_mut().expect("the main screen");
    main.own_text(ATTACHMENT, None);
    settle(&mut runtime);
    assert!(has(&runtime, "page-failed"));
    let main = runtime.state.main_mut().expect("the main screen");
    asked_for(main, ATTACHMENT);
    for connection in [
        Connection::Connecting { failures: 1 },
        Connection::Connected { failures: 0 },
    ] {
        let main = runtime.state.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        view.connection = connection;
        main.show_at_once(view);
        settle(&mut runtime);
    }
    assert!(!has(&runtime, "page-failed"));
    let main = runtime.state.main_mut().expect("the main screen");
    assert_eq!(asked_for(main, ATTACHMENT), 1);
}

#[test]
fn the_large_view_lays_the_page_out_again_at_every_zoom() {
    let mut runtime = open();
    runtime.click("enlarge");
    settle(&mut runtime);
    let width = |runtime: &Runtime<App>| {
        let main = runtime.state.main().expect("the main screen");
        let spot = Spot {
            pane: main.pane(),
            place: Place::Dialog,
        };
        let shown = main.html.own.get(spot, ATTACHMENT);
        shown.and_then(|shown| shown.width()).expect("a width")
    };
    let whole = width(&runtime);
    for percent in [125.0, 150.0, 175.0, 200.0, 200.0] {
        runtime.click("zoom-in");
        settle(&mut runtime);
        let wanted = whole * 100.0 / percent;
        assert!((width(&runtime) - wanted).abs() < 1.0, "{percent}");
    }
    runtime.click("zoom-reset");
    settle(&mut runtime);
    assert!((width(&runtime) - whole).abs() < 1.0);
}

/// A square that the arrow keys turn blue or red. Each picture is drawn in a frame of its own.
const GAME: &str = "<body style='margin:0'><canvas id=c width=400 height=200></canvas><script>\
    const g = c.getContext('2d');\
    const show = (ink) => requestAnimationFrame(() => {\
        g.fillStyle = ink; g.fillRect(0, 0, 400, 200) });\
    addEventListener('keydown', (e) => {\
        if (e.key === 'ArrowRight') show('blue'); if (e.key === 'ArrowLeft') show('red') });\
    show('lime')</script>";

#[test]
fn a_game_on_a_canvas_gets_the_arrow_keys() {
    let mut runtime = open();
    let main = runtime.state.main_mut().expect("the main screen");
    main.own_text(ATTACHMENT, Some(GAME.to_owned()));
    let shows = |ink: [u8; 4]| {
        move |runtime: &Runtime<App>| {
            let main = runtime.state.main().expect("the main screen");
            let shown = main.html.own.get(spot(runtime), ATTACHMENT);
            shown.is_some_and(|shown| !shown.strips.is_empty())
                && painted(runtime).as_chunks::<4>().0.contains(&ink)
        }
    };
    until(&mut runtime, "the first picture", shows([0, 255, 0, 255]));
    let (x, y) = at(&runtime, 0.1, 40.0);
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    settle(&mut runtime);
    // Whether the page wants keys is known once it has answered.
    until(&mut runtime, "that it asks for keys", |runtime| {
        let main = runtime.state.main().expect("the main screen");
        let shown = main.html.own.get(spot(runtime), ATTACHMENT);
        shown.is_some_and(|shown| shown.takes_keys == Keys::All)
    });
    runtime.key(KeyEvent::from(Key::Right));
    until(&mut runtime, "the right one", shows([0, 0, 255, 255]));
    runtime.key(KeyEvent::from(Key::Left));
    until(&mut runtime, "the left one", shows([255, 0, 0, 255]));
}

#[test]
fn a_slider_takes_only_the_keys_that_move_it() {
    let mut runtime = open();
    let main = runtime.state.main_mut().expect("the main screen");
    let slider = "<body style='margin:0'><input type=range style='width:400px;margin:0'></body>";
    main.own_text(ATTACHMENT, Some(slider.to_owned()));
    until(&mut runtime, "the page", is_painted);
    let (x, y) = at(&runtime, 0.1, 5.0);
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    settle(&mut runtime);
    until(&mut runtime, "that it asks for keys", |runtime| {
        let main = runtime.state.main().expect("the main screen");
        let shown = main.html.own.get(spot(runtime), ATTACHMENT);
        shown.is_some_and(|shown| shown.takes_keys == Keys::Steps)
    });
    let page = (spot(&runtime), ATTACHMENT.to_owned());
    let main = runtime.state.main_mut().expect("the main screen");
    for (key, pressed) in [
        (Key::Right, Pressed::Done),
        (Key::PageDown, Pressed::Done),
        (Key::Home, Pressed::Done),
        (Key::Text("a".to_owned()), Pressed::No),
        (Key::Backspace, Pressed::No),
        (Key::Tab, Pressed::No),
    ] {
        let event = KeyEvent::from(key);
        let is = main.own_page_key(&page, true, &event, scenes::NOW);
        assert_eq!(is, pressed, "{event:?}");
    }
}

#[test]
fn a_page_outlives_its_process_once() {
    let mut runtime = open();
    let before = painted(&runtime);
    kill(&mut runtime);
    // What was painted stays, and the next process goes on with it.
    assert!(painted(&runtime) == before);
    let main = runtime.state.main().expect("the main screen");
    assert_eq!(main.html.own.failed(ATTACHMENT), None);
    kill(&mut runtime);
    settle(&mut runtime);
    let main = runtime.state.main().expect("the main screen");
    assert_eq!(main.html.own.failed(ATTACHMENT), Some(Failed::Undrawn));
    assert!(has(&runtime, "page-failed"));
    assert_eq!(pictures(&mut runtime), 0);
}

#[test]
fn a_page_that_never_ends_what_it_does_by_itself_is_named() {
    let worker = Worker::start(Path::new(PROGRAM), Duration::from_secs(10), None);
    let worker = worker.expect("it starts");
    let endless = "<p>x</p><script>
        const long = () => { for (let i = 0; i < 1e6; i++); };
        setTimeout(() => { for (;;) long(); }, 200);
    </script>";
    let size = Size {
        width: 400.0,
        scale: 1.0,
    };
    for (page, html) in [(1, "<p>still</p>"), (2, endless)] {
        worker.ask(Ask::Open {
            page,
            html: html.to_owned(),
            look: Look::default(),
            size,
            beside: None,
        });
        worker.ask(Ask::Hold { page, strips: 0..1 });
    }
    let start = std::time::Instant::now();
    let lost = loop {
        if let (_, Some(lost)) = worker.take() {
            break lost;
        }
        // It waits behind the endless one, and is not to blame.
        let input = Input::Leave(Mouse::default());
        worker.ask(Ask::Act { page: 1, input });
        assert!(start.elapsed() < Duration::from_secs(60), "it goes on");
        std::thread::sleep(Duration::from_millis(20));
    };
    let named = Lost {
        over: Some(2),
        slow: true,
    };
    assert_eq!(lost, named);
}

#[test]
fn a_page_that_is_not_on_the_screen_yet_is_painted_after_a_long_rest() {
    let mut runtime = open();
    let spot = spot(&runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    for strip in 0..4 {
        main.own_page_seen(&(spot, ATTACHMENT.to_owned()), strip, false, NOW.get());
    }
    settle(&mut runtime);
    NOW.set(NOW.get() + 200_000);
    settle(&mut runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    assert_eq!(main.page_worker(), None);
    // Another one has its place above what is on the screen, and its words come later.
    let other = (spot, "scene-other-html".to_owned());
    let size = Size {
        width: 400.0,
        scale: 1.0,
    };
    main.own_page_sized(&other, size, 1.0, &Look::default(), NOW.get());
    settle(&mut runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    main.own_text(&other.1, Some("<p>x</p>".to_owned()));
    until(&mut runtime, "the other page", |runtime| {
        let main = runtime.state.main().expect("the main screen");
        let shown = main.html.own.get(spot, "scene-other-html");
        shown.is_some_and(|shown| !shown.strips.is_empty())
    });
}

#[test]
fn a_page_that_was_let_go_is_not_asked_for_again_and_again() {
    let mut runtime = open();
    let spot = spot(&runtime);
    let aside = Spot {
        place: Place::Side,
        ..spot
    };
    let size = Size {
        width: 400.0,
        scale: 1.0,
    };
    let look = Look::default();
    let main = runtime.state.main_mut().expect("the main screen");
    let late = "scene-late-html";
    main.own_page_sized(&(spot, late.to_owned()), size, 1.0, &look, NOW.get());
    for page in 0..30 {
        let page = (spot, format!("scene-{page}-html"));
        main.own_page_sized(&page, size, 1.0, &look, NOW.get());
        main.own_text(&page.1, Some("<p>x</p>".to_owned()));
    }
    // Now it is in another spot too, and its words come only then.
    main.own_page_sized(&(aside, late.to_owned()), size, 1.0, &look, NOW.get());
    asked_for(main, late);
    main.own_text(late, Some("<p>late</p>".to_owned()));
    assert_eq!(asked_for(main, late), 0);
    until(&mut runtime, "the late page", |runtime| {
        let main = runtime.state.main().expect("the main screen");
        let shown = main.html.own.get(aside, late);
        shown.is_some_and(|shown| !shown.strips.is_empty())
    });
    let main = runtime.state.main_mut().expect("the main screen");
    assert_eq!(asked_for(main, late), 0);
}

#[test]
fn a_page_let_go_for_want_of_room_is_painted_once_it_is_seen_again() {
    let mut runtime = open();
    let spot = spot(&runtime);
    let size = Size {
        width: 1200.0,
        scale: 2.0,
    };
    let look = Look::default();
    let tall = "<div style='height:3000px;background:teal'></div>";
    let pages = ["scene-one-html", "scene-two-html", "scene-three-html"];
    let pages = pages.map(|page| (spot, page.to_owned()));
    let strips = |runtime: &Runtime<App>, page: &str| {
        let main = runtime.state.main().expect("the main screen");
        let shown = main.html.own.get(spot, page).expect("it was sized");
        shown.strips.keys().copied().collect::<Vec<u32>>()
    };
    for page in &pages {
        let main = runtime.state.main_mut().expect("the main screen");
        main.own_page_sized(page, size, 2.0, &look, NOW.get());
        main.own_page_seen(page, 0, true, NOW.get());
        main.own_text(&page.1, Some(tall.to_owned()));
        until(&mut runtime, "a page", |runtime| {
            strips(runtime, &page.1) == [0, 1, 2]
        });
        let main = runtime.state.main_mut().expect("the main screen");
        main.own_page_seen(page, 0, false, NOW.get());
    }
    let first = &pages[0];
    assert!(strips(&runtime, &first.1).is_empty(), "there is no room");
    // It is near the screen while the thread scrolls, and takes no other page's room.
    for _ in 0..5 {
        let main = runtime.state.main_mut().expect("the main screen");
        main.own_page_sized(first, size, 2.0, &look, NOW.get());
        assert!(!main.own_pages_wait());
        runtime.frame(crate::FRAME);
    }
    assert!(strips(&runtime, &first.1).is_empty());
    assert_eq!(strips(&runtime, &pages[2].1), [0, 1, 2]);
    let main = runtime.state.main_mut().expect("the main screen");
    main.own_page_seen(first, 0, true, NOW.get());
    until(&mut runtime, "the first page again", |runtime| {
        strips(runtime, &first.1) == [0, 1, 2]
    });
}

#[test]
fn a_page_ends_with_its_pane() {
    let mut runtime = open();
    let spot = spot(&runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let tab = main.tab_pane().and_then(|pane| pane.shown());
        let tab = tab.expect("a tab").id.clone();
        // It has the keyboard then, and nothing of the page.
        main.open_beside("t3", Direction::Right);
        main.close_tab(&tab);
    });
    settle(&mut runtime);
    let main = runtime.state.main().expect("the main screen");
    assert!(
        main.pane_ref(spot.pane).is_none(),
        "the pane is still there"
    );
    assert!(main.html.own.get(spot, ATTACHMENT).is_none());
    // Nothing is left that needs the process.
    until(&mut runtime, "the process to end", |runtime| {
        NOW.set(NOW.get() + 30_000);
        let main = runtime.state.main().expect("the main screen");
        main.page_worker().is_none()
    });
}

#[test]
fn no_page_runs_on_a_server_that_is_put_aside() {
    let mut runtime = open();
    runtime.state.put_aside_scripted("env");
    let main = runtime.state.scripted_aside("env").expect("it is kept");
    assert_eq!(main.page_worker(), None);
    // Nor does one that comes in only now start any.
    main.own_text(ATTACHMENT, Some("<p>late</p>".to_owned()));
    assert_eq!(main.page_worker(), None);
}
