//! An EPUB book in the File tab, its chapters drawn by the real page worker.

use std::cell::Cell;
use std::path::PathBuf;
use std::time::Duration;

use rune::Runtime;
use talia_native::app::App;
use talia_native::app::html::{Place, Spot};
use talia_native::app::own_page::Shown;
use talia_native::app::right::Surface;
use talia_native::scenes;

use crate::file_tools::{arrive, signs};
use crate::server::until;
use crate::{scene, scene_timed, settle};

thread_local! {
    static NOW: Cell<i64> = const { Cell::new(scenes::NOW) };
}

const BOOK: &str = "books/harbour-lamp.epub";

fn reads(runtime: &Runtime<App>, words: &str) -> bool {
    let mut elements = runtime.elements().into_iter();
    elements.any(|one| one.text.as_deref() == Some(words))
}

/// The page of the book, whose name counts up.
fn shown(runtime: &Runtime<App>) -> Option<&Shown> {
    let main = runtime.state.main()?;
    let spot = Spot {
        pane: main.pane(),
        place: Place::File,
    };
    (0..200).find_map(|number| main.html.own.get(spot, &format!("book-{number}")))
}

fn tall(runtime: &Runtime<App>) -> f32 {
    let laid = shown(runtime).filter(|shown| shown.is_laid());
    laid.and_then(Shown::size).map_or(0.0, |(_, tall)| tall)
}

/// The place of the chapter's page in the window.
fn page(runtime: &Runtime<App>) -> [f32; 4] {
    let mut all = runtime.elements().into_iter();
    let page = all.find(|one| one.role == "document");
    page.expect("the chapter").rect
}

fn is_painted(runtime: &Runtime<App>) -> bool {
    let main = runtime.state.main().expect("the main screen");
    tall(runtime) > 0.0 && !main.own_pages_wait()
}

fn opened(name: &str) -> Runtime<App> {
    let mut runtime = scene_timed(name, || NOW.get());
    let main = runtime.state.main_mut().expect("the main screen");
    // Long enough for a busy machine; no test waits it out.
    let program = PathBuf::from(env!("CARGO_BIN_EXE_talia-native"));
    main.set_page_program(program, Duration::from_secs(120));
    settle(&mut runtime);
    until(&mut runtime, "the chapter", is_painted);
    settle(&mut runtime);
    runtime
}

#[test]
fn a_book_is_read_chapter_by_chapter_and_keeps_its_place() {
    let mut runtime = opened("file-book");
    let count = |of: u32| format!("Chapter {of} of 3 \u{b7} 6.40 KB");
    assert!(reads(&runtime, &count(1)), "the first");
    assert!(reads(&runtime, "The Lamp"));
    let first = tall(&runtime);
    runtime.click("book-after");
    until(&mut runtime, "the long chapter", |runtime| {
        tall(runtime) > first * 2.0
    });
    settle(&mut runtime);
    assert!(reads(&runtime, &count(2)), "the second");
    let top = page(&runtime)[1];

    // A line of the table of contents leads into the middle of it.
    let [x, y, w, h] = (runtime.elements().into_iter())
        .find(|one| one.accessible_name.as_deref() == Some("Table of contents"))
        .expect("the button")
        .rect;
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    settle(&mut runtime);
    runtime.click("chapter:2");
    until(&mut runtime, "the place in it", |runtime| {
        page(runtime)[1] < top - 500.0
    });
    settle(&mut runtime);
    let part = |runtime: &Runtime<App>| (top - page(runtime)[1]) / tall(runtime);
    let before = part(&runtime);

    // Larger text makes it longer, and the same words stay in sight.
    let long = tall(&runtime);
    runtime.click("book-larger");
    until(&mut runtime, "the larger text", |runtime| {
        tall(runtime) > long * 1.2
    });
    settle(&mut runtime);
    assert!(reads(&runtime, "125%"));
    assert!((part(&runtime) - before).abs() < 0.03, "{}", part(&runtime));

    // Another file and back: it is where it was.
    for path in ["notes/tides.md", BOOK] {
        runtime.update(move |app, _| {
            let main = app.main_mut().expect("the main screen");
            main.open_surface(Surface::File(path.to_owned()));
        });
        settle(&mut runtime);
    }
    signs(&mut runtime);
    arrive(&mut runtime, include_bytes!("../data/harbour.epub"));
    until(&mut runtime, "the chapter again", |runtime| {
        is_painted(runtime) && page(runtime)[1] < top - 500.0
    });
    settle(&mut runtime);
    assert!(reads(&runtime, &count(2)) && reads(&runtime, "125%"));
    assert!((part(&runtime) - before).abs() < 0.03, "{}", part(&runtime));

    // Back to the first, which begins at its top.
    runtime.click("book-size");
    settle(&mut runtime);
    runtime.click("book-before");
    until(&mut runtime, "the first chapter", |runtime| {
        reads(runtime, &count(1)) && tall(runtime) > 0.0 && tall(runtime) < long
    });
    settle(&mut runtime);
    assert!((page(&runtime)[1] - top).abs() < 1.0);
}

#[test]
fn a_link_of_a_chapter_leads_to_the_next_one() {
    let mut runtime = opened("file-book-attachment");
    let first = tall(&runtime);
    let [left, top, wide, high] = page(&runtime);
    // Wherever the letters of this machine have put it: the text is gone over until it is hit.
    'all: for down in (0..)
        .map(|step| step as f32 * 8.0)
        .take_while(|y| *y < high.min(560.0))
    {
        for along in (0..)
            .map(|step| step as f32 * 24.0)
            .take_while(|x| *x < wide)
        {
            let (x, y) = (left + along, top + down);
            runtime.pointer_move(x, y);
            runtime.pointer_down(x, y);
            runtime.pointer_up(x, y);
        }
        for _ in 0..6 {
            runtime.frame(crate::FRAME);
            std::thread::sleep(Duration::from_millis(3));
        }
        if tall(&runtime) > first * 2.0 {
            break 'all;
        }
    }
    until(&mut runtime, "the next chapter at its place", |runtime| {
        tall(runtime) > first * 2.0 && page(runtime)[1] < top - 500.0
    });
    settle(&mut runtime);
    let there = page(&runtime)[1];

    // Another tab and back: the book is not read again, and is where it was.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_surface(Surface::File("notes/tides.md".to_owned()));
    });
    settle(&mut runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_attachment("sent-lamp", "harbour-lamp.epub");
    });
    settle(&mut runtime);
    until(&mut runtime, "the place again", |runtime| {
        is_painted(runtime) && (page(runtime)[1] - there).abs() < 2.0
    });
}

#[test]
fn a_book_that_cannot_be_read_says_why() {
    let runtime = scene("file-book-damaged");
    assert!(reads(&runtime, "This book is damaged."));
    let mut runtime = scene("file-book-large");
    assert!(reads(&runtime, "This book is too large to preview."));
    runtime.click("book-anyway");
    settle(&mut runtime);
    assert!(reads(&runtime, "Loading..."));
}
