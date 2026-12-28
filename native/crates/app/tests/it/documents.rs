//! A Word document in the file view: the process that reads it, and what is done with its pages.

use std::cell::Cell;
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use rune::{Key, KeyEvent, Mods, Runtime, clipboard};
use talia_native::app::App;
use talia_native::app::pdf::Open;
use talia_native::documents::Documents;
use talia_native::documents_scenes::{KEEPING, harbour, made, paragraph, section};
use talia_native::pdf::host::{Heard, Lost, Patience, Worker};
use talia_native::pdf::wire::{Ask, Said};
use talia_native::scenes;
use talia_native::sheets_scenes::locked;
use talia_native_office::Refused;

use crate::file_tools::{arrive, asks_again};
use crate::pdf::{ENDS, PROGRAM, click, patient, rect, shows, texts};
use crate::server::until;
use crate::window::main_of;
use crate::{scene, scene_timed, settle};

thread_local! {
    /// How long after the scene's noon it is.
    static LATER: Cell<i64> = const { Cell::new(0) };
}

const PATH: &str = "docs/harbour.docx";

fn worker() -> (Worker<Documents>, mpsc::Receiver<Heard<Documents>>) {
    let (heard, said) = mpsc::channel();
    let worker = Worker::start(Path::new(PROGRAM), 1, patient(), heard, None).expect("it starts");
    (worker, said)
}

fn answer(said: &mpsc::Receiver<Heard<Documents>>) -> Result<Said, Lost> {
    let heard = said.recv_timeout(Duration::from_secs(120));
    heard.expect("an answer").1
}

fn open(bytes: &[u8]) -> Ask {
    Ask::Open {
        password: String::new(),
        bytes: bytes.to_vec().into(),
    }
}

fn read(said: Result<Said, Lost>) -> String {
    let Ok(Said::Text { runs, .. }) = said else {
        panic!("no words: {said:?}");
    };
    runs.iter().map(|run| run.text.as_str()).collect()
}

#[test]
fn the_worker_opens_draws_and_reads_a_document() {
    let (worker, said) = worker();
    worker.ask(open(&harbour()));
    let whole = Said::Document {
        sizes: vec![[816.0, 1056.0], [816.0, 1056.0], [1056.0, 816.0]],
        total: 3,
        is_cut: false,
    };
    assert_eq!(answer(&said), Ok(whole));

    worker.ask(Ask::Draw {
        page: 2,
        scale: 1.0,
    });
    let Ok(Said::Drawn {
        width,
        height,
        rgba,
        ..
    }) = answer(&said)
    else {
        panic!("no picture");
    };
    assert_eq!((width, height), (1056, 816));
    let pixels = rgba.as_chunks::<4>().0;
    assert_eq!(pixels[0], [255; 4]);
    // The heading.
    assert!(pixels.contains(&[0x2f, 0x54, 0x96, 255]));

    worker.ask(Ask::Text { page: 0 });
    let words = read(answer(&said));
    assert!(
        words.starts_with(&format!("Lamps of the harbour\n{KEEPING}\n")),
        "{words}"
    );
    assert!(words.contains("North pier\n12\nyes\n") && words.ends_with("Harbour office\n"));
    worker.ask(Ask::Draw {
        page: 9,
        scale: 1.0,
    });
    let beyond = Said::Failed {
        page: 9,
        text: false,
    };
    assert_eq!(answer(&said), Ok(beyond));
}

/// The pages far from the last one are not held: they are laid out when they are asked for.
#[test]
fn the_worker_goes_through_a_long_document_and_back() {
    let next = r#"<w:p><w:r><w:br w:type="page"/></w:r></w:p>"#;
    let pages: String = (0..260)
        .map(|page| format!("{}{next}", paragraph("", &format!("Lamp {page} of many"))))
        .collect();
    let (worker, said) = worker();
    worker.ask(open(&made(&format!("{pages}{}", section(12_240, 15_840)))));
    let Ok(Said::Document { total, .. }) = answer(&said) else {
        panic!("no pages");
    };
    assert!(total >= 260, "{total}");
    for page in [250, 0, 251, 120] {
        worker.ask(Ask::Text { page });
        let words = read(answer(&said));
        assert!(words.contains(" of many\n"), "{page} {words}");
        worker.ask(Ask::Draw { page, scale: 0.5 });
        let drawn = answer(&said);
        assert!(matches!(drawn, Ok(Said::Drawn { .. })), "{page}");
    }
}

#[test]
fn a_locked_document_and_what_is_none_are_refused() {
    for (bytes, why) in [
        (locked(), Refused::Locked),
        (b"The lamp".to_vec(), Refused::Damaged),
    ] {
        let (worker, said) = worker();
        worker.ask(open(&bytes));
        assert_eq!(answer(&said), Ok(Said::Refused(why)));
    }
}

fn press(runtime: &mut Runtime<App>, key: Key) {
    runtime.key(KeyEvent::from(key));
    settle(runtime);
}

fn command(runtime: &mut Runtime<App>, letter: char) {
    let mut event = KeyEvent::from(Key::Command(letter));
    event.mods = Mods {
        cmd: true,
        logo: cfg!(target_os = "macos"),
        ..Mods::default()
    };
    runtime.key(event);
    settle(runtime);
}

fn document(runtime: &Runtime<App>) -> Option<&Open> {
    runtime.state.main()?.pdf_open(PATH)
}

#[test]
fn every_page_is_gone_to_by_button_and_by_key_and_back() {
    let mut runtime = scene("file-document");
    let runtime = &mut runtime;
    assert!(shows(runtime, "1 / 3 pages"), "{:?}", texts(runtime));
    assert!(document(runtime).is_some_and(|open| open.pages.contains_key(&0)));
    // Also the last one, which the end of the document keeps from the top.
    for at in 2..=3 {
        click(runtime, "pdf-next");
        assert!(shows(runtime, &format!("{at} / 3 pages")), "{at}");
    }
    for at in (1..=2).rev() {
        click(runtime, "pdf-previous");
        assert!(shows(runtime, &format!("{at} / 3 pages")), "{at}");
    }
    // The keys are the pages' once one of them is pressed.
    click(runtime, "pdf-page:1");
    for at in 2..=3 {
        press(runtime, Key::Right);
        assert!(shows(runtime, &format!("{at} / 3 pages")), "{at}");
    }
    press(runtime, Key::Right);
    assert!(shows(runtime, "3 / 3 pages"));
    for at in (1..=2).rev() {
        press(runtime, Key::Left);
        assert!(shows(runtime, &format!("{at} / 3 pages")), "{at}");
    }
}

#[test]
fn a_document_is_zoomed_searched_and_its_words_copied() {
    let mut runtime = scene_timed("file-document", || scenes::NOW + LATER.get());
    let runtime = &mut runtime;
    let wide = rect(runtime, "pdf-page:1")[2];
    click(runtime, "pdf-zoom-in");
    assert!(rect(runtime, "pdf-page:1")[2] > wide);
    click(runtime, "pdf-fit");
    assert!((rect(runtime, "pdf-page:1")[2] - wide).abs() < 1.0);

    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    let page = rect(runtime, "pdf-page:1");
    let scale = page[2] / 816.0;
    let open = document(runtime).expect("it is open");
    let line = open.texts[&0][0].clone();
    let y = page[1] + f32::midpoint(line.top, line.bottom) * scale;
    let [from, to] = [20.0, 800.0].map(|x| page[0] + x * scale);
    runtime.pointer_move(from, y);
    settle(runtime);
    runtime.pointer_down(from, y);
    settle(runtime);
    runtime.pointer_move(to, y);
    settle(runtime);
    runtime.pointer_up(to, y);
    settle(runtime);
    command(runtime, 'c');
    let copied = board.text().as_deref().cloned();
    assert_eq!(copied.as_deref(), Some("Lamps of the harbour"));

    command(runtime, 'f');
    assert!(shows(runtime, "Find in document"));
    for letter in "ferry".chars() {
        press(runtime, Key::Text(letter.to_string()));
    }
    LATER.set(LATER.get() + 250);
    settle(runtime);
    assert!(shows(runtime, "1/1"), "{:?}", texts(runtime));
    assert!(shows(runtime, "3 / 3 pages"), "{:?}", texts(runtime));
    press(runtime, Key::Escape);
    assert!(runtime.find("pdf-find").is_none());
}

#[test]
fn a_document_that_cannot_be_shown_whole_says_why() {
    let runtime = scene("file-document-locked");
    let said = "This file is locked with a password. Open it in another app.";
    assert!(shows(&runtime, said), "{:?}", texts(&runtime));
    let mut runtime = scene("file-document-large");
    let said = "This document is too large to preview.";
    assert!(shows(&runtime, said));
    click(&mut runtime, "slides-anyway");
    assert!(!shows(&runtime, said));

    let mut runtime = scene("file-document");
    let said = "Preview limited. Save it or open it in another app to read the full document.";
    assert!(!shows(&runtime, said));
    asks_again(&mut runtime);
    let long = paragraph("", &"la ".repeat(50_000));
    arrive(
        &mut runtime,
        &made(&format!("{}{long}", paragraph("", KEEPING))),
    );
    assert!(shows(&runtime, said), "{:?}", texts(&runtime));
    assert!(shows(&runtime, "1 / 1 page"), "{:?}", texts(&runtime));
}

#[test]
fn a_document_of_a_message_is_shown() {
    let runtime = scene("file-document-attachment");
    assert!(shows(&runtime, "harbour.docx") && shows(&runtime, "1 / 3 pages"));
    assert!(runtime.find("attachment-save").is_some());
}

fn reads_with(runtime: &mut Runtime<App>, program: &str, patience: Patience) {
    let program = program.into();
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.set_pdf_program(program, patience);
    });
    asks_again(runtime);
    arrive(runtime, &harbour());
}

#[test]
fn a_lost_process_costs_a_page_at_most_and_ends_with_the_view() {
    let mut runtime = scene("file-document");
    let runtime = &mut runtime;
    reads_with(runtime, ENDS, patient());
    until(runtime, "the failure", |runtime| {
        shows(runtime, "This document could not be loaded.")
    });
    reads_with(runtime, PROGRAM, patient());
    until(runtime, "the pages", |runtime| {
        !main_of(runtime).pdf_busy()
            && document(runtime).is_some_and(|open| open.pages.contains_key(&0))
    });
    let failed = "This page could not be drawn.";
    assert!(!shows(runtime, failed));

    // Too slow over a page: that one is given up.
    let hurried = Patience {
        draw: Duration::ZERO,
        ..patient()
    };
    reads_with(runtime, PROGRAM, hurried);
    until(runtime, "a page given up", |runtime| shows(runtime, failed));

    // Another tab in its place: the process is gone.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_project_file("README.md", None, true);
    });
    settle(runtime);
    assert!(main_of(runtime).pdf_worker().is_none());
}
