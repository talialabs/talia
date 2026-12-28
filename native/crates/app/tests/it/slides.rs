//! A PowerPoint presentation in the file view: the process that reads it, and what is done with its
//! slides.

use std::cell::Cell;
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use rune::{Key, KeyEvent, Mods, Runtime, clipboard};
use talia_native::app::App;
use talia_native::app::pdf::Open;
use talia_native::pdf::host::{Heard, Lost, Patience, Worker};
use talia_native::pdf::wire::{Ask, Said};
use talia_native::scenes;
use talia_native::sheets_scenes::locked;
use talia_native::slides::Slides;
use talia_native::slides_scenes::{Made, ROUND, SAID, harbour, made};
use talia_native_office::Refused;

use crate::file_tools::{arrive, asks_again};
use crate::pdf::{ENDS, PROGRAM, click, kill, patient, rect, shows, texts};
use crate::server::until;
use crate::window::main_of;
use crate::{scene, scene_timed, settle};

thread_local! {
    /// How long after the scene's noon it is.
    static LATER: Cell<i64> = const { Cell::new(0) };
}

const PATH: &str = "docs/harbour.pptx";

fn worker() -> (Worker<Slides>, mpsc::Receiver<Heard<Slides>>) {
    let (heard, said) = mpsc::channel();
    let worker = Worker::start(Path::new(PROGRAM), 1, patient(), heard, None).expect("it starts");
    (worker, said)
}

fn answer(said: &mpsc::Receiver<Heard<Slides>>) -> Result<Said, Lost> {
    let heard = said.recv_timeout(Duration::from_secs(120));
    heard.expect("an answer").1
}

fn open(bytes: &[u8]) -> Ask {
    Ask::Open {
        password: String::new(),
        bytes: bytes.to_vec().into(),
    }
}

#[test]
fn the_worker_opens_draws_and_reads_a_presentation() {
    let (worker, said) = worker();
    worker.ask(open(&harbour()));
    let Ok(Said::Slides { size, slides }) = answer(&said) else {
        panic!("no slides");
    };
    assert_eq!(size, [960.0, 540.0]);
    let hidden: Vec<bool> = slides.iter().map(|slide| slide.is_hidden).collect();
    assert_eq!(hidden, [false, false, false, true]);
    assert_eq!(slides[1].notes, SAID);

    worker.ask(Ask::Draw {
        page: 0,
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
    assert_eq!((width, height), (960, 540));
    let pixels = rgba.as_chunks::<4>().0;
    // The night and the lamp.
    assert_eq!(pixels[0], [0x1f, 0x38, 0x64, 255]);
    assert!(pixels.contains(&[0xff, 0xc0, 0x00, 255]));

    worker.ask(Ask::Text { page: 1 });
    let Ok(Said::Text { runs, .. }) = answer(&said) else {
        panic!("no words");
    };
    let words: String = runs.iter().map(|run| run.text.as_str()).collect();
    assert_eq!(words, format!("The evening round\n{}\n", ROUND.join("\n")));
    worker.ask(Ask::Draw {
        page: 9,
        scale: 1.0,
    });
    let beyond = Said::Failed {
        page: 9,
        text: false,
    };
    assert_eq!(answer(&said), Ok(beyond));

    // It is held to what the process for a workbook is.
    if cfg!(target_os = "linux") {
        let limits = std::fs::read_to_string(format!("/proc/{}/limits", worker.id()));
        let limits = limits.expect("the limits");
        let memory = (limits.lines())
            .find(|line| line.starts_with("Max address space"))
            .expect("a line");
        assert!(memory.contains("3221225472"), "{memory}");
    }
}

#[test]
fn a_locked_presentation_and_what_is_none_are_refused() {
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

fn drag(runtime: &mut Runtime<App>, from: [f32; 2], to: [f32; 2]) {
    runtime.pointer_move(from[0], from[1]);
    settle(runtime);
    runtime.pointer_down(from[0], from[1]);
    settle(runtime);
    runtime.pointer_move(to[0], to[1]);
    settle(runtime);
    runtime.pointer_up(to[0], to[1]);
    settle(runtime);
}

#[test]
fn every_slide_is_gone_to_by_button_and_by_key_and_back() {
    let mut runtime = scene("file-slides");
    let runtime = &mut runtime;
    assert!(shows(runtime, "1 / 4 slides"), "{:?}", texts(runtime));
    assert!(document(runtime).is_some_and(|open| open.pages.contains_key(&0)));
    assert!(shows(runtime, "Slide 1") && shows(runtime, SAID));
    assert!(shows(runtime, "Hidden slide"));
    // The notes stand between their slide and the next.
    let [slide, notes, next] =
        ["pdf-page:2", "slide-notes:2", "pdf-page:3"].map(|key| rect(runtime, key));
    assert!(slide[1] + slide[3] <= notes[1] && notes[1] + notes[3] <= next[1]);

    // Also the last ones, which the end of the document keeps from the top.
    for at in 2..=4 {
        click(runtime, "pdf-next");
        assert!(shows(runtime, &format!("{at} / 4 slides")), "{at}");
    }
    for at in (1..=3).rev() {
        click(runtime, "pdf-previous");
        assert!(shows(runtime, &format!("{at} / 4 slides")), "{at}");
    }
    // The keys are the slides' once one of them is pressed.
    click(runtime, "pdf-page:1");
    for (forward, back) in [(Key::PageDown, Key::PageUp), (Key::Right, Key::Left)] {
        for at in 2..=4 {
            press(runtime, forward.clone());
            assert!(shows(runtime, &format!("{at} / 4 slides")), "{at}");
        }
        press(runtime, forward);
        assert!(shows(runtime, "4 / 4 slides"));
        for at in (1..=3).rev() {
            press(runtime, back.clone());
            assert!(shows(runtime, &format!("{at} / 4 slides")), "{at}");
        }
    }
}

#[test]
fn slides_are_zoomed_searched_and_their_words_copied() {
    let mut runtime = scene_timed("file-slides", || scenes::NOW + LATER.get());
    let runtime = &mut runtime;
    let wide = rect(runtime, "pdf-page:1")[2];
    click(runtime, "pdf-zoom-in");
    assert!(rect(runtime, "pdf-page:1")[2] > wide);
    click(runtime, "pdf-fit");
    assert!((rect(runtime, "pdf-page:1")[2] - wide).abs() < 1.0);

    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    let page = rect(runtime, "pdf-page:2");
    let scale = page[2] / 960.0;
    let open = document(runtime).expect("it is open");
    let line = open.texts[&1][1].clone();
    let y = page[1] + f32::midpoint(line.top, line.bottom) * scale;
    let [from, to] = [30.0, 900.0].map(|x| [page[0] + x * scale, y]);
    drag(runtime, from, to);
    command(runtime, 'c');
    let copied = board.text().as_deref().cloned();
    assert_eq!(copied.as_deref(), Some(ROUND[0]));

    // Notes that are marked after them are what is copied then.
    let [left, top, wide, high] = rect(runtime, "slide-notes:2");
    let middle = top + high / 2.0;
    drag(runtime, [left + 1.0, middle], [left + wide - 1.0, middle]);
    command(runtime, 'c');
    let copied = board.text().as_deref().cloned().unwrap_or_default();
    assert!(!copied.is_empty() && SAID.contains(&copied), "{copied}");

    command(runtime, 'f');
    assert!(shows(runtime, "Find in slides"));
    for letter in "ferry".chars() {
        press(runtime, Key::Text(letter.to_string()));
    }
    LATER.set(LATER.get() + 250);
    settle(runtime);
    assert!(shows(runtime, "1/1"), "{:?}", texts(runtime));
    assert!(shows(runtime, "3 / 4 slides"), "{:?}", texts(runtime));
    press(runtime, Key::Escape);
    assert!(runtime.find("pdf-find").is_none());
}

/// Another width breaks the notes elsewhere, which moves every slide after them.
#[test]
fn a_slide_after_long_notes_stays_where_it_is_when_the_width_changes() {
    let notes = "Hold up the old lamp and wait for the questions. ".repeat(12);
    let slides: Vec<Made> = (0..12)
        .map(|_| Made {
            shapes: String::new(),
            is_hidden: false,
            notes: &notes,
        })
        .collect();
    let mut runtime = scene("file-slides");
    let runtime = &mut runtime;
    asks_again(runtime);
    arrive(runtime, &made(&slides));
    for _ in 0..7 {
        click(runtime, "pdf-next");
    }
    let top = |runtime: &Runtime<App>| rect(runtime, "pdf-page:8")[1];
    let before = top(runtime);
    for key in ["pdf-zoom-out", "pdf-zoom-out", "pdf-fit", "file-explorer"] {
        click(runtime, key);
        assert!(
            shows(runtime, "8 / 12 slides"),
            "{key} {:?}",
            texts(runtime)
        );
        assert!(
            (top(runtime) - before).abs() < 2.0,
            "{key} {}",
            top(runtime)
        );
    }
    // A screen reader's scroll is none of the app's, and is not taken back.
    runtime.update(|app, tx| {
        let place = app.main_mut().expect("the main screen").place();
        tx.scroll_by_f64(format!("pdf-pages:{place}"), None, Some(-60.0));
    });
    settle(runtime);
    assert!(
        (top(runtime) - before - 60.0).abs() < 2.0,
        "{}",
        top(runtime)
    );
    click(runtime, "pdf-next");
    assert!(shows(runtime, "8 / 12 slides"), "{:?}", texts(runtime));
    assert!((top(runtime) - before).abs() < 2.0, "{}", top(runtime));
    // It is read again and comes back to the same slide.
    asks_again(runtime);
    arrive(runtime, &made(&slides));
    assert!(shows(runtime, "8 / 12 slides"), "{:?}", texts(runtime));
    assert!((top(runtime) - before).abs() < 2.0, "{}", top(runtime));
}

#[test]
fn a_presentation_that_cannot_be_shown_says_why() {
    let runtime = scene("file-slides-locked");
    let said = "This file is locked with a password. Open it in another app.";
    assert!(shows(&runtime, said), "{:?}", texts(&runtime));
    let mut runtime = scene("file-slides-large");
    let said = "This presentation is too large to preview.";
    assert!(shows(&runtime, said));
    click(&mut runtime, "slides-anyway");
    assert!(!shows(&runtime, said));
}

#[test]
fn a_presentation_of_a_message_is_shown() {
    let runtime = scene("file-slides-attachment");
    assert!(shows(&runtime, "harbour.pptx") && shows(&runtime, "1 / 4 slides"));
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

/// Its first slide is here, and nothing more is asked.
fn drawn(runtime: &Runtime<App>) -> bool {
    !main_of(runtime).pdf_busy()
        && document(runtime).is_some_and(|open| open.pages.contains_key(&0))
}

#[test]
fn a_lost_process_costs_a_slide_at_most_and_ends_with_the_view() {
    let mut runtime = scene("file-slides");
    let runtime = &mut runtime;
    reads_with(runtime, ENDS, patient());
    until(runtime, "the failure", |runtime| {
        shows(runtime, "This presentation could not be loaded.")
    });
    reads_with(runtime, PROGRAM, patient());
    until(runtime, "the slides", drawn);
    let failed = "This slide could not be drawn.";
    assert!(!shows(runtime, failed));

    // Ended while nothing was asked of it: another takes its place.
    if cfg!(target_os = "linux") {
        let process = main_of(runtime).pdf_worker().expect("a worker");
        kill(process);
        click(runtime, "pdf-zoom-in");
        until(runtime, "another process", |runtime| {
            drawn(runtime) && main_of(runtime).pdf_worker() != Some(process)
        });
        assert!(!shows(runtime, failed));
    }

    // Too slow over a slide: that one is given up.
    let hurried = Patience {
        draw: Duration::ZERO,
        ..patient()
    };
    reads_with(runtime, PROGRAM, hurried);
    until(runtime, "a slide given up", |runtime| {
        shows(runtime, failed)
    });

    // Another tab in its place: the process is gone.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_project_file("README.md", None, true);
    });
    settle(runtime);
    assert!(main_of(runtime).pdf_worker().is_none());
}
