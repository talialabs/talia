//! A PDF in the file view: the process that reads it, and what is done with its pages.

use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use rune::{Env, Key, KeyEvent, Mods, Runtime, clipboard};
use talia_native::app::App;
use talia_native::app::pdf::Status;
use talia_native::pdf::host::{Heard, Lost, Patience, Worker};
use talia_native::pdf::wire::{Ask, Said};
use talia_native::pdf_scenes::{MANUAL, made, made_sized};
use talia_native::{SIZE, host_with};
use talia_native_client::Store;
use talia_native_testing::{Home, Server};

use crate::server::{now, until};
use crate::window::main_of;
use crate::{FRAME, enter, scene, settle};

/// The app, which is also the worker.
const PROGRAM: &str = env!("CARGO_BIN_EXE_talia-native");

/// A PDF under the password "horn" (`data/locked_pdf.py`).
const LOCKED: &[u8] = include_bytes!("../data/locked.pdf");

/// Long enough for a busy machine; no test waits it out.
fn patient() -> Patience {
    let long = Duration::from_secs(120);
    Patience {
        open: long,
        draw: long,
        text: long,
    }
}

fn worker(program: &str, patience: Patience) -> (Worker, mpsc::Receiver<Heard>) {
    let (heard, said) = mpsc::channel();
    let worker = Worker::start(Path::new(program), 1, patience, heard, None).expect("it starts");
    (worker, said)
}

fn answer(said: &mpsc::Receiver<Heard>) -> Result<Said, Lost> {
    said.recv_timeout(Duration::from_secs(120))
        .expect("an answer")
        .1
}

fn open(bytes: &[u8], password: &str) -> Ask {
    Ask::Open {
        password: password.into(),
        bytes: bytes.to_vec(),
    }
}

fn words(said: Result<Said, Lost>) -> String {
    let Ok(Said::Text { runs, .. }) = said else {
        panic!("{said:?}");
    };
    for run in &runs {
        assert_eq!(
            run.xs.len(),
            run.text.trim_end_matches('\n').chars().count() + 1
        );
        assert!(run.xs.is_sorted() && run.top < run.bottom, "{run:?}");
    }
    runs.iter().map(|run| run.text.as_str()).collect()
}

#[test]
fn the_worker_opens_draws_and_reads_a_document() {
    let (worker, said) = worker(PROGRAM, patient());
    worker.ask(open(&made(MANUAL), ""));
    let Ok(Said::Pages { sizes, total }) = answer(&said) else {
        panic!("no pages");
    };
    assert_eq!((sizes.len(), total), (3, 3));
    assert_eq!(sizes[0], (420.0, 595.0));

    worker.ask(Ask::Draw {
        page: 0,
        scale: 2.0,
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
    assert_eq!((width, height), (840, 1190));
    // Paper with ink on it.
    assert_eq!(rgba[..4], [255, 255, 255, 255]);
    assert!(rgba.as_chunks::<4>().0.iter().any(|pixel| pixel[0] < 80));

    worker.ask(Ask::Text { page: 1 });
    assert_eq!(
        words(answer(&said)),
        "Oil\nA full tank burns for fourteen hours.\nFill it by day, never while the lamp is lit.\n"
    );

    worker.ask(Ask::Draw {
        page: 99,
        scale: 1.0,
    });
    assert_eq!(answer(&said), Ok(Said::Failed { page: 99 }));
}

#[test]
fn a_huge_page_is_drawn_with_no_more_pixels_than_the_limit() {
    let (worker, said) = worker(PROGRAM, patient());
    worker.ask(open(&made_sized(&[&["Far"]], 100_000, 100_000), ""));
    assert!(matches!(answer(&said), Ok(Said::Pages { total: 1, .. })));
    worker.ask(Ask::Draw {
        page: 0,
        scale: 4.0,
    });
    let Ok(Said::Drawn { width, height, .. }) = answer(&said) else {
        panic!("no picture");
    };
    assert!(u64::from(width) * u64::from(height) <= 8_000_000);
    assert!(width > 2_000, "{width}");
}

#[test]
fn what_is_no_pdf_is_said_to_be_none_and_a_locked_one_wants_its_password() {
    for bytes in [&b"not a pdf"[..], &made(MANUAL)[..60], &[]] {
        let (worker, said) = worker(PROGRAM, patient());
        worker.ask(open(bytes, ""));
        assert_eq!(answer(&said), Ok(Said::Broken), "{bytes:?}");
    }

    let (worker, said) = worker(PROGRAM, patient());
    worker.ask(open(LOCKED, ""));
    assert_eq!(answer(&said), Ok(Said::Locked));
    // The file is not sent again.
    worker.ask(open(&[], "wrong"));
    assert_eq!(answer(&said), Ok(Said::Locked));
    worker.ask(open(&[], "horn"));
    assert!(matches!(answer(&said), Ok(Said::Pages { total: 1, .. })));
    worker.ask(Ask::Text { page: 0 });
    assert_eq!(words(answer(&said)), "The lamp of the lighthouse\n");
}

#[test]
fn a_worker_that_takes_too_long_or_ends_is_let_go() {
    let none = Patience {
        open: Duration::ZERO,
        ..patient()
    };
    let (slow, said) = worker(PROGRAM, none);
    slow.ask(open(&made(MANUAL), ""));
    assert_eq!(answer(&said), Err(Lost::Slow));

    let (gone, said) = worker("false", patient());
    gone.ask(open(&made(MANUAL), ""));
    assert_eq!(answer(&said), Err(Lost::Crashed));

    let (running, said) = worker(PROGRAM, patient());
    running.ask(open(&made(MANUAL), ""));
    assert!(answer(&said).is_ok());
    let process = running.id();
    drop(running);
    if cfg!(target_os = "linux") {
        assert!(!Path::new(&format!("/proc/{process}")).exists());
    }
}

fn press(runtime: &mut Runtime<App>, key: Key) {
    runtime.key(KeyEvent::from(key));
    settle(runtime);
}

fn command(runtime: &mut Runtime<App>, letter: char) {
    let mods = Mods {
        cmd: true,
        logo: cfg!(target_os = "macos"),
        ..Mods::default()
    };
    let mut event = KeyEvent::from(Key::Command(letter));
    event.mods = mods;
    runtime.key(event);
    settle(runtime);
}

fn click(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    runtime.click(key);
    settle(runtime);
}

fn shows(runtime: &Runtime<App>, words: &str) -> bool {
    let elements = runtime.elements();
    elements
        .iter()
        .any(|one| one.label.as_deref() == Some(words) || one.text.as_deref() == Some(words))
}

fn texts(runtime: &Runtime<App>) -> Vec<String> {
    let elements = runtime.elements();
    elements.into_iter().filter_map(|one| one.text).collect()
}

/// Where an element is drawn: left, top, width and height.
fn rect(runtime: &Runtime<App>, key: &str) -> [f32; 4] {
    let elements = runtime.elements();
    let found = elements.iter().find(|one| one.key.as_deref() == Some(key));
    found.unwrap_or_else(|| panic!("no {key}")).rect
}

#[test]
fn pages_are_stepped_through_zoomed_and_searched_and_marked_words_copied() {
    let mut runtime = scene("pdf");
    assert!(shows(&runtime, "1 / 3 pages"), "{:?}", texts(&runtime));
    let drawn = main_of(&runtime).pdf_open("docs/manual.pdf");
    assert!(drawn.is_some_and(|open| open.pages.contains_key(&0)));
    assert!(shows(&runtime, "Page 1"));
    click(&mut runtime, "pdf-next");
    assert!(shows(&runtime, "2 / 3 pages"), "{:?}", texts(&runtime));
    click(&mut runtime, "pdf-previous");
    assert!(shows(&runtime, "1 / 3 pages"), "{:?}", texts(&runtime));

    assert!(shows(&runtime, "Fit width"));
    let wide = rect(&runtime, "pdf-page:1");
    click(&mut runtime, "pdf-zoom-out");
    assert!(
        texts(&runtime).iter().any(|text| text.ends_with('%')),
        "{:?}",
        texts(&runtime)
    );
    assert!(rect(&runtime, "pdf-page:1")[2] < wide[2]);
    click(&mut runtime, "pdf-fit");
    assert!((rect(&runtime, "pdf-page:1")[2] - wide[2]).abs() < 1.0);

    // ⌘F: the pages that hold the words are counted, and gone through.
    command(&mut runtime, 'f');
    assert!(runtime.find("pdf-find").is_some());
    for letter in "lamp".chars() {
        press(&mut runtime, Key::Text(letter.to_string()));
    }
    assert!(shows(&runtime, "1/2"), "{:?}", texts(&runtime));
    press(&mut runtime, Key::Enter);
    assert!(shows(&runtime, "2/2"), "{:?}", texts(&runtime));
    assert!(shows(&runtime, "2 / 3 pages"), "{:?}", texts(&runtime));
    click(&mut runtime, "pdf-find-next");
    assert!(shows(&runtime, "1/2"), "{:?}", texts(&runtime));
    press(&mut runtime, Key::Escape);
    assert!(runtime.find("pdf-find").is_none());

    // A drag over the second line marks its words.
    let page = rect(&runtime, "pdf-page:1");
    let scale = page[2] / 420.0;
    let (from, to, y) = (
        page[0] + 30.0 * scale,
        page[0] + 400.0 * scale,
        page[1] + 111.0 * scale,
    );
    runtime.pointer_move(from, y);
    settle(&mut runtime);
    runtime.pointer_down(from, y);
    settle(&mut runtime);
    runtime.pointer_move(to, y);
    settle(&mut runtime);
    runtime.pointer_up(to, y);
    settle(&mut runtime);
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    command(&mut runtime, 'c');
    assert_eq!(
        board.text().as_deref().map(String::as_str),
        Some("It is lit at dusk and put out at dawn.")
    );
}

#[test]
fn a_pdf_of_a_real_servers_project_is_shown_and_its_worker_ends_with_the_view() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let folder = home.path().join("project");
    std::fs::create_dir_all(folder.join("docs")).expect("folders");
    std::fs::write(folder.join("docs/manual.pdf"), made(MANUAL)).expect("a file");
    std::fs::write(folder.join("README.md"), "A lighthouse.\n").expect("a file");
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "opening the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some())
    });

    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.set_pdf_program(PROGRAM.into(), patient());
        main.open_project_file("docs/manual.pdf", None, true);
    });
    until(&mut runtime, "the pages", |runtime| {
        let main = runtime.state.main();
        let open = main.and_then(|main| main.pdf_open("docs/manual.pdf"));
        open.is_some_and(|open| open.pages.contains_key(&0) && open.texts.contains_key(&0))
    });
    assert!(shows(&runtime, "1 / 3 pages"), "{:?}", texts(&runtime));
    let process = main_of(&runtime).pdf_worker().expect("a worker");

    // Another file in its place: the worker is gone.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_project_file("README.md", None, true);
    });
    settle(&mut runtime);
    assert!(main_of(&runtime).pdf_worker().is_none());
    assert!(!matches!(
        main_of(&runtime).pdf("docs/manual.pdf"),
        Some(Status::Open(_))
    ));
    if cfg!(target_os = "linux") {
        assert!(!Path::new(&format!("/proc/{process}")).exists());
    }
    drop(runtime);
    tokio.block_on(server.kill());
}
