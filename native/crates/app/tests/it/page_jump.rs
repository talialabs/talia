//! A thread with pages opens, and nothing that is on the screen moves because one was drawn.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rune::Runtime;
use serde_json::json;
use talia_native::app::html::{Place, Spot};
use talia_native::app::{App, Main, Server};
use talia_native::html_scenes::{MANY, many, one_of_many, text_of_many};
use talia_native::scenes;
use talia_native_client::attached::{File, Source};
use talia_native_client::{Action, Event, Store};
use talia_native_page::Held;

use crate::{FRAME, scene_with, settle};

const PROGRAM: &str = env!("CARGO_BIN_EXE_talia-native");
const THREAD: &str = "t-pages";
const LONGEST: Duration = Duration::from_secs(60);
/// What is late may still come for so long.
const AFTER: Duration = Duration::from_millis(200);

thread_local! {
    static NOW: Cell<i64> = const { Cell::new(scenes::NOW) };
    /// The app's clock goes slower by this, for a renderer or a machine that is slow.
    static PACE: Cell<i64> = const { Cell::new(1) };
}

/// What was seen of a thread that opened.
#[derive(Debug, Default)]
struct Seen {
    /// Until its words were on the screen, and until every page there was drawn, in milliseconds.
    words: Option<f64>,
    pages: Option<f64>,
    /// By how many points what is on the screen moved, all told, and how often.
    moved: f32,
    times: usize,
    /// Of so many pages the height is known.
    known: usize,
}

/// The rows with words on the screen that can be seen, and how far down they start.
fn rows(runtime: &Runtime<App>) -> HashMap<String, f32> {
    let all = runtime.elements().into_iter();
    all.filter(|one| one.opacity * one.layer_opacity > 0.01)
        .filter_map(|one| Some((one.key?, one.rect[1])))
        .filter(|(key, _)| {
            let of = ["ask-", "lead-", "after-", "own-page-Spot"];
            of.iter().any(|of| key.starts_with(of))
        })
        .collect()
}

/// What of the window the conversation has, about.
const ON: std::ops::Range<f32> = 40.0..700.0;

/// How far what was on the screen moved from one picture to the next. What is gone from the list
/// altogether went over the edge at least.
fn moved(before: &HashMap<String, f32>, now: &HashMap<String, f32>) -> f32 {
    let seen = before.iter().filter(|(_, top)| ON.contains(top));
    let by = seen.map(|(key, was)| match now.get(key) {
        Some(top) => (top - was).abs(),
        None => (was - ON.start).min(ON.end - was),
    });
    by.fold(0.0, f32::max)
}

fn spot(main: &Main) -> Spot {
    Spot {
        pane: main.pane(),
        place: Place::Conversation,
    }
}

/// Whether every page that is on the screen is drawn.
fn is_drawn(runtime: &Runtime<App>) -> bool {
    let main = runtime.state.main().expect("the main screen");
    let own = &main.html.own;
    (0..MANY).any(|at| {
        let shown = own.get(spot(main), &one_of_many(at));
        shown.is_some_and(|shown| !shown.strips.is_empty())
    }) && !main.own_pages_wait()
}

/// Where the server has a page.
fn address(attachment: &str) -> String {
    format!("/api/assets/made-up/{attachment}")
}

/// A server that answers each question after `delay`.
#[derive(Default)]
struct Slow {
    waiting: Vec<(Instant, Event)>,
}

impl Slow {
    fn answer(&mut self, runtime: &mut Runtime<App>, delay: Duration) {
        let main = runtime.state.main_mut().expect("the main screen");
        let Server::Scripted(actions) = &mut main.server else {
            panic!("a scene has no server");
        };
        let due = Instant::now() + delay;
        for action in std::mem::take(actions) {
            let event = match action {
                Action::Call { number, call } if call.method == "assets.createUrl" => {
                    // The project's picture is asked for in the same way.
                    let Some(id) = call.payload["resource"]["attachmentId"].as_str() else {
                        continue;
                    };
                    let answer = Ok(json!({"relativeUrl": address(id), "expiresAt": scenes::NOW}));
                    Event::Answered { number, answer }
                }
                Action::Fetch {
                    number,
                    source: Source::Path(path),
                    ..
                } => {
                    let Some(at) = (0..MANY).find(|at| address(&one_of_many(*at)) == path) else {
                        continue;
                    };
                    let bytes = text_of_many(at).into_bytes().into();
                    let file = File {
                        bytes,
                        decoded: None,
                    };
                    Event::Fetched {
                        number,
                        file: Ok(file),
                    }
                }
                _ => continue,
            };
            self.waiting.push((due, event));
        }
        let now = Instant::now();
        let (due, rest) = { std::mem::take(&mut self.waiting) }
            .into_iter()
            .partition(|(due, _)| *due <= now);
        self.waiting = rest;
        let due: Vec<(Instant, Event)> = due;
        if !due.is_empty() {
            runtime.update(|app, _| {
                let main = app.main_mut().expect("the main screen");
                due.into_iter().for_each(|(_, event)| main.heard(event));
            });
        }
    }
}

/// The app with another thread open, whose files are in `folder`.
fn app(folder: &Path) -> Runtime<App> {
    let mut runtime = scene_with(folder.to_owned(), "html-page", (1280.0, 800.0), || {
        NOW.get()
    });
    let main = runtime.state.main_mut().expect("the main screen");
    main.load_page_heights(Store::new(folder));
    // To measure with a renderer that was built for people.
    let program = std::env::var("PAGE_PROGRAM").unwrap_or_else(|_| PROGRAM.to_owned());
    main.set_page_program(PathBuf::from(program), Duration::from_secs(120));
    settle(&mut runtime);
    runtime
}

/// Opens the thread and looks at every picture of it, until a little after `done`, or for a while.
fn open(runtime: &mut Runtime<App>, delay: Duration, done: impl Fn(&Seen) -> bool) -> Seen {
    let start = Instant::now();
    runtime.update(|app, tx| {
        let main = app.main_mut().expect("the main screen");
        main.open_thread(THREAD);
        let mut view = main.view.clone();
        view.thread = Some(Arc::new(many(THREAD)));
        main.show(view, tx);
    });
    let mut server = Slow::default();
    let mut seen = Seen::default();
    let mut before = HashMap::new();
    let mut last = Instant::now();
    let began = NOW.get();
    let pace = PACE.get();
    let mut end = start + LONGEST;
    let mut is_done = false;
    while Instant::now() < end {
        server.answer(runtime, delay);
        NOW.set(began + i64::try_from(start.elapsed().as_millis()).expect("short") / pace);
        let step = std::mem::replace(&mut last, Instant::now()).elapsed();
        runtime.frame(step.as_secs_f32().into());
        let now = start.elapsed().as_secs_f64() * 1_000.0;
        let rows = rows(runtime);
        if rows.values().any(|top| ON.contains(top)) {
            seen.words.get_or_insert(now);
        }
        if seen.words.is_some() && is_drawn(runtime) {
            seen.pages.get_or_insert(now);
        }
        let by = moved(&before, &rows);
        if by > 0.5 {
            seen.moved += by;
            seen.times += 1;
        }
        before = rows;
        let main = runtime.state.main().expect("the main screen");
        let own = &main.html.own;
        let known = |at: &usize| own.room(spot(main), &one_of_many(*at), 0.0).1.is_some();
        seen.known = (0..MANY).filter(known).count();
        if !is_done && done(&seen) {
            is_done = true;
            end = Instant::now() + AFTER;
        }
        std::thread::sleep(Duration::from_millis(4));
    }
    seen
}

/// Scrolls up through the whole thread, and says by how much rows moved against each other.
fn read_up(runtime: &mut Runtime<App>) -> f32 {
    let mut jumped = 0.0_f32;
    let mut before = rows(runtime);
    for _ in 0..200 {
        runtime.wheel(600.0, 400.0, 60.0);
        for _ in 0..3 {
            runtime.frame(FRAME);
            let now = rows(runtime);
            let seen = before.iter().filter(|(_, top)| ON.contains(top));
            let by = seen.filter_map(|(key, was)| Some(now.get(key)? - was));
            let (least, most) = by.fold((f32::MAX, f32::MIN), |(least, most), by| {
                (least.min(by), most.max(by))
            });
            jumped = jumped.max(most - least);
            before = now;
        }
        std::thread::sleep(Duration::from_millis(4));
    }
    let top = before.get("ask-0").expect("the first message is there");
    assert!(ON.contains(top), "not the top of the thread: {before:?}");
    jumped
}

const FAST: Duration = Duration::from_millis(2);
const SLOW: Duration = Duration::from_millis(600);

#[test]
fn nothing_moves_when_the_pages_of_a_thread_are_drawn() {
    PACE.set(100);
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = app(folder.path());
    let seen = open(&mut runtime, FAST, |seen| seen.pages.is_some());
    assert_eq!(seen.times, 0, "{seen:?}");
    // The heights are kept, so that not even a server that takes long moves anything later.
    let main = runtime.state.main_mut().expect("the main screen");
    main.keep_page_heights();
    drop(runtime);
    PACE.set(1);
    let mut runtime = app(folder.path());
    let seen = open(&mut runtime, SLOW, |seen| seen.pages.is_some());
    assert_eq!(seen.times, 0, "{seen:?}");
    let (words, pages) = (seen.words.expect("words"), seen.pages.expect("pages"));
    assert!(words + 500.0 < pages, "the words waited: {seen:?}");
}

#[test]
fn a_slow_server_does_not_hold_up_a_thread_with_pages() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = app(folder.path());
    let slow = Duration::from_secs(3_600);
    let seen = open(&mut runtime, slow, |seen| seen.words.is_some());
    assert_eq!(seen.pages, None);
}

#[test]
fn nothing_jumps_while_the_reader_goes_up_to_pages_not_seen_yet() {
    PACE.set(100);
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = app(folder.path());
    // All of them are laid out meanwhile, though most are far above.
    open(&mut runtime, FAST, |seen| {
        seen.pages.is_some() && seen.known == MANY
    });
    let jumped = read_up(&mut runtime);
    assert!(jumped < 1.0, "by {jumped}");
}

#[test]
fn nothing_moves_in_a_thread_that_was_read_in_a_wider_window() {
    PACE.set(100);
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = app(folder.path());
    let is_known = |seen: &Seen| seen.pages.is_some() && seen.known == MANY;
    open(&mut runtime, FAST, is_known);
    leave(&mut runtime);
    runtime.set_viewport((860.0, 800.0), 1.0);
    settle(&mut runtime);
    let seen = open(&mut runtime, FAST, |seen| seen.pages.is_some());
    assert_eq!(seen.times, 0, "{seen:?}");
}

#[test]
fn a_page_that_was_used_stays_open_as_the_window_gets_narrower() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = app(folder.path());
    let is_known = |seen: &Seen| seen.pages.is_some() && seen.known == MANY;
    open(&mut runtime, FAST, is_known);
    let main = runtime.state.main_mut().expect("the main screen");
    let page = (spot(main), one_of_many(MANY - 1));
    for down in [true, false] {
        main.own_page_button(&page, 0, down, (5.0, 5.0), Held::default(), NOW.get());
    }
    read_up(&mut runtime);
    let last = |runtime: &Runtime<App>| {
        let main = runtime.state.main().expect("the main screen");
        let own = &main.html.own;
        let shown = own.get(spot(main), &one_of_many(MANY - 1));
        let is_open = shown.is_some_and(|shown| shown.is_open());
        (
            is_open,
            shown.and_then(|shown| shown.size()).map(|size| size.1),
        )
    };
    let (is_open, before) = last(&runtime);
    assert!(is_open, "it was used");
    runtime.set_viewport((860.0, 800.0), 1.0);
    let start = Instant::now();
    let began = NOW.get();
    // It is as tall as it is this wide, though the reader is far from it.
    while start.elapsed() < LONGEST && last(&runtime).1 <= before {
        NOW.set(began + i64::try_from(start.elapsed().as_millis()).expect("short"));
        runtime.frame(FRAME);
        std::thread::sleep(Duration::from_millis(4));
    }
    let (is_open, after) = last(&runtime);
    assert!(after > before, "{after:?} after {before:?}");
    assert!(is_open, "it was closed, and what was done in it is lost");
}

#[test]
fn a_thread_that_was_read_keeps_few_pictures_of_its_pages() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = app(folder.path());
    runtime.set_viewport((1280.0, 800.0), 2.0);
    settle(&mut runtime);
    open(&mut runtime, FAST, |seen| {
        seen.pages.is_some() && seen.known == MANY
    });
    read_up(&mut runtime);
    let main = runtime.state.main().expect("the main screen");
    let shown = (0..MANY).filter_map(|at| main.html.own.get(spot(main), &one_of_many(at)));
    let shown: Vec<_> = shown.collect();
    let bytes: usize = shown.iter().map(|shown| shown.bytes()).sum();
    let open = shown.iter().filter(|shown| shown.is_open()).count();
    let whole = shown.iter().filter_map(|shown| shown.size());
    let whole: f32 = whole.map(|(wide, tall)| wide * tall * 4.0 * 4.0).sum();
    let whole = whole / 1_048_576.0;
    println!("{} of {whole} MB in strips, {open} pages open", bytes >> 20);
    // Two are on the screen.
    assert!(bytes <= 40 << 20, "{bytes}");
    assert!(open <= 5, "{open}");
}

#[test]
#[ignore = "measures"]
fn how_long_a_thread_with_pages_takes_to_open() {
    for delay in [2, 40, 400] {
        let folder = tempfile::tempdir().expect("a folder");
        let delay = Duration::from_millis(delay);
        let during = |seen: &Seen| seen.pages.is_some() && seen.known == MANY;
        let mut first = app(folder.path());
        println!(
            "{delay:?} first ever: {:?}",
            open(&mut first, delay, during)
        );
        leave(&mut first);
        println!("{delay:?} again: {:?}", open(&mut first, delay, during));
        println!("{delay:?} up: {}", read_up(&mut first));
        let main = first.state.main_mut().expect("the main screen");
        main.keep_page_heights();
        drop(first);
        let mut next = app(folder.path());
        println!("{delay:?} app anew: {:?}", open(&mut next, delay, during));
    }
}

/// Goes to another thread.
fn leave(runtime: &mut Runtime<App>) {
    runtime.update(|app, tx| {
        let main = app.main_mut().expect("the main screen");
        main.open_thread("t1");
        let mut view = main.view.clone();
        let mut other = many("t1");
        other.items = other.items[..1].to_vec().into();
        view.thread = Some(Arc::new(other));
        main.show(view, tx);
    });
    settle(runtime);
}
