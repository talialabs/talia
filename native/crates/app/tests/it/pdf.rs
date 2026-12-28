//! A PDF in the file view: the process that reads it, and what is done with its pages.

use std::cell::Cell;
use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use rune::{Env, Key, KeyEvent, Mods, Runtime, clipboard};
use talia_native::app::pdf::{Open, Status};
use talia_native::app::{App, PaneId};
use talia_native::composer;
use talia_native::pdf::host::{Heard, Lost, Patience, Worker};
use talia_native::pdf::wire::{Ask, Said};
use talia_native::pdf_scenes::{MANUAL, made, made_sized};
use talia_native::{SIZE, host_with, scenes};
use talia_native_client::Store;
use talia_native_client::tabs::Where;
use talia_native_testing::{Home, Server};

use crate::server::{now, until};
use crate::window::main_of;
use crate::{FRAME, enter, scene_timed, settle};

/// The app, which is also the worker.
pub(crate) const PROGRAM: &str = env!("CARGO_BIN_EXE_talia-native");

/// A PDF under the password "horn" (`data/locked_pdf.py`).
const LOCKED: &[u8] = include_bytes!("../data/locked.pdf");

/// A program that ends without a word.
pub(crate) const ENDS: &str = if cfg!(target_os = "macos") {
    "/usr/bin/false"
} else {
    "/bin/false"
};

/// Long enough for a busy machine; no test waits it out.
pub(crate) fn patient() -> Patience {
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
        bytes: bytes.to_vec().into(),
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
    let beyond = Said::Failed {
        page: 99,
        text: false,
    };
    assert_eq!(answer(&said), Ok(beyond));

    // What the process is held to.
    if cfg!(target_os = "linux") {
        let of = |file: &str| format!("/proc/{}/{file}", worker.id());
        let limits = std::fs::read_to_string(of("limits")).expect("the limits");
        let memory = (limits.lines())
            .find(|line| line.starts_with("Max address space"))
            .expect("a line");
        assert!(memory.contains("2147483648"), "{memory}");
        let score = std::fs::read_to_string(of("oom_score_adj")).expect("a score");
        assert_eq!(score.trim(), "1000");
        assert_eq!(
            std::fs::read_link(of("cwd")).expect("a folder"),
            Path::new("/")
        );
        let environment = std::fs::read(of("environ")).expect("the environment");
        for one in environment
            .split(|byte| *byte == 0)
            .filter(|one| !one.is_empty())
        {
            assert!(one.starts_with(b"LD_LIBRARY_PATH="), "a value too many");
        }
    }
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

    let (ended, said) = worker(ENDS, patient());
    ended.ask(open(&made(MANUAL), ""));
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

/// Kills the process and returns once it has ended.
pub(crate) fn kill(process: u32) {
    let killed = std::process::Command::new("kill")
        .args(["-9", &process.to_string()])
        .status()
        .expect("kill runs");
    assert!(killed.success());
    let start = Instant::now();
    // A dead child waits to be asked after. Its other threads can end after the first, and until
    // then its pipes are open.
    let threads = || std::fs::read_dir(format!("/proc/{process}/task")).map_or(0, Iterator::count);
    while threads() > 1
        || std::fs::read_to_string(format!("/proc/{process}/stat"))
            .is_ok_and(|stat| !stat.contains(") Z "))
    {
        assert!(start.elapsed() < Duration::from_secs(60));
        std::thread::yield_now();
    }
}

#[test]
fn a_worker_that_ended_between_two_questions_is_told_apart() {
    if !cfg!(target_os = "linux") {
        return;
    }
    let (worker, said) = worker(PROGRAM, patient());
    worker.ask(open(&made(MANUAL), ""));
    assert!(answer(&said).is_ok());
    kill(worker.id());
    worker.ask(Ask::Text { page: 0 });
    assert_eq!(answer(&said), Err(Lost::Gone));
}

#[cfg(unix)]
#[test]
fn the_time_limit_holds_for_a_worker_that_does_not_read() {
    use std::os::unix::fs::PermissionsExt;

    let folder = tempfile::tempdir().expect("a folder");
    let program = folder.path().join("deaf");
    std::fs::write(&program, "#!/bin/sh\nexec /bin/sleep 600\n").expect("a script");
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).expect("runnable");
    let none = Patience {
        open: Duration::ZERO,
        ..patient()
    };
    let (deaf, said) = worker(program.to_str().expect("a path"), none);
    // More than a pipe holds.
    deaf.ask(open(&vec![b' '; 4 * 1024 * 1024], ""));
    assert_eq!(answer(&said), Err(Lost::Slow));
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

pub(crate) fn click(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    runtime.click(key);
    settle(runtime);
}

pub(crate) fn shows(runtime: &Runtime<App>, words: &str) -> bool {
    let elements = runtime.elements();
    elements
        .iter()
        .any(|one| one.label.as_deref() == Some(words) || one.text.as_deref() == Some(words))
}

pub(crate) fn texts(runtime: &Runtime<App>) -> Vec<String> {
    let elements = runtime.elements();
    elements.into_iter().filter_map(|one| one.text).collect()
}

/// Where an element is drawn: left, top, width and height.
pub(crate) fn rect(runtime: &Runtime<App>, key: &str) -> [f32; 4] {
    let elements = runtime.elements();
    let found = elements.iter().find(|one| one.key.as_deref() == Some(key));
    found.unwrap_or_else(|| panic!("no {key}")).rect
}

thread_local! {
    /// How long after the scene's noon it is.
    static LATER: Cell<i64> = const { Cell::new(0) };
}

/// The clock moves past the rest after typing.
fn rest(runtime: &mut Runtime<App>) {
    LATER.set(LATER.get() + 250);
    settle(runtime);
}

#[test]
fn pages_are_stepped_through_zoomed_and_searched_and_marked_words_copied() {
    let mut runtime = scene_timed("pdf", || scenes::NOW + LATER.get());
    // Without the tree beside it a page is too large for all three to be in sight.
    click(&mut runtime, "file-explorer");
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
    // Not until the typing has rested.
    assert!(shows(&runtime, "0/0"), "{:?}", texts(&runtime));
    rest(&mut runtime);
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

/// The second document, whose word stands on its last page.
const TIDES: &[&[&str]] = &[&["Tides"], &["High at noon."], &["The harbour bell."]];

/// The app paired with a real server, in a thread of a project that holds `manual` as
/// `docs/manual.pdf`, with the worker it is to start.
struct Served {
    runtime: Runtime<App>,
    server: Server,
    tokio: tokio::runtime::Runtime,
    _home: Home,
}

fn served(manual: &[u8]) -> Served {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let folder = home.path().join("project");
    std::fs::create_dir_all(folder.join("docs")).expect("folders");
    std::fs::write(folder.join("docs/manual.pdf"), manual).expect("a file");
    std::fs::write(folder.join("docs/tides.pdf"), made(TIDES)).expect("a file");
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
    Served {
        runtime,
        server,
        tokio,
        _home: home,
    }
}

impl Served {
    fn end(self) {
        drop(self.runtime);
        self.tokio.block_on(self.server.kill());
    }
}

fn show(runtime: &mut Runtime<App>, program: &str, patience: Patience, path: &str) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.set_pdf_program(program.into(), patience);
        main.open_project_file(path, None, true);
    });
    settle(runtime);
}

fn document(runtime: &Runtime<App>) -> Option<&Open> {
    runtime.state.main()?.pdf_open("docs/manual.pdf")
}

/// The first page is drawn and read, and nothing more is asked.
fn drawn(runtime: &Runtime<App>) -> bool {
    let idle = runtime.state.main().is_some_and(|main| !main.pdf_busy());
    idle && document(runtime)
        .is_some_and(|open| open.pages.contains_key(&0) && open.texts.contains_key(&0))
}

#[test]
fn a_pdf_of_a_real_servers_project_is_shown_and_its_worker_ends_with_the_view() {
    let mut served = served(&made(MANUAL));
    let runtime = &mut served.runtime;
    show(runtime, PROGRAM, patient(), "docs/manual.pdf");
    until(runtime, "the pages", drawn);
    assert!(shows(runtime, "1 / 3 pages"), "{:?}", texts(runtime));
    let process = main_of(runtime).pdf_worker().expect("a worker");

    // Another file in its place: the worker is gone.
    show(runtime, PROGRAM, patient(), "README.md");
    assert!(main_of(runtime).pdf_worker().is_none());
    assert!(!matches!(
        main_of(runtime).pdf("docs/manual.pdf"),
        Some(Status::Open(_))
    ));
    if cfg!(target_os = "linux") {
        assert!(!Path::new(&format!("/proc/{process}")).exists());
    }
    served.end();
}

#[test]
fn a_search_goes_to_a_hit_whose_text_arrives_after_the_words_were_typed() {
    let dark: &[&str] = &["Nothing here."];
    let mut served = served(&made(&[dark, dark, dark, dark, dark, &["The beacon."]]));
    let runtime = &mut served.runtime;
    // Where the caret is when a thread has opened is a matter of timing: here it is in the
    // message, where it is on a busy machine.
    click(runtime, composer::FIELD);
    // Without the tree beside it, which leaves a page too small to hide the last one.
    show(runtime, PROGRAM, patient(), "README.md");
    click(runtime, "file-explorer");
    show(runtime, PROGRAM, patient(), "docs/manual.pdf");
    until(runtime, "the pages", drawn);
    assert!(document(runtime).is_some_and(|open| !open.texts.contains_key(&5)));

    // ⌘F is for the pane with the caret, and a file opened by a call takes it from nobody.
    click(runtime, "pdf-page:1");
    command(runtime, 'f');
    for letter in "beacon".chars() {
        press(runtime, Key::Text(letter.to_string()));
    }
    // No key and no scroll of ours from here on.
    until(runtime, "the page that holds it", |runtime| {
        shows(runtime, "6 / 6 pages")
    });
    assert!(shows(runtime, "1/1"), "{:?}", texts(runtime));
    served.end();
}

#[test]
fn a_file_gone_to_by_keys_has_the_keys_that_follow() {
    let mut served = served(&made(MANUAL));
    let runtime = &mut served.runtime;
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.set_pdf_program(PROGRAM.into(), patient());
    });
    click(runtime, composer::FIELD);
    command(runtime, 'p');
    for letter in "manual".chars() {
        press(runtime, Key::Text(letter.to_string()));
    }
    until(runtime, "the file in the list", |runtime| {
        let picker = runtime.state.main().and_then(|main| main.picker());
        picker.is_some_and(|one| !one.pending && !one.found.is_empty())
    });
    press(runtime, Key::Enter);
    until(runtime, "the pages", drawn);
    command(runtime, 'f');
    assert!(runtime.find("pdf-find").is_some(), "{:?}", texts(runtime));
    served.end();
}

#[test]
fn a_lost_worker_costs_a_page_at_most_and_a_failed_document_can_be_tried_again() {
    let mut served = served(&made(MANUAL));
    let runtime = &mut served.runtime;
    show(runtime, ENDS, patient(), "docs/manual.pdf");
    until(runtime, "the failure", |runtime| {
        shows(runtime, "Unable to open PDF.")
    });

    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.set_pdf_program(PROGRAM.into(), patient());
    });
    click(runtime, "pdf-retry");
    until(runtime, "the pages, tried again", drawn);

    // Ended while nothing was asked of it: another takes its place and no page is given up.
    if cfg!(target_os = "linux") {
        let process = main_of(runtime).pdf_worker().expect("a worker");
        kill(process);
        let scale = document(runtime).map(|open| open.pages[&0].scale);
        click(runtime, "pdf-zoom-in");
        until(runtime, "the page at the new size", |runtime| {
            drawn(runtime) && document(runtime).map(|open| open.pages[&0].scale) != scale
        });
        assert_ne!(main_of(runtime).pdf_worker(), Some(process));
        let whole = |open: &Open| open.failed.is_empty() && open.unread.is_empty();
        assert!(document(runtime).is_some_and(whole));
    }

    // Too slow over a page: the page is given up, and the rest of the document is read.
    show(runtime, PROGRAM, patient(), "README.md");
    let hurried = Patience {
        draw: Duration::ZERO,
        ..patient()
    };
    show(runtime, PROGRAM, hurried, "docs/manual.pdf");
    until(runtime, "a page given up and its text read", |runtime| {
        document(runtime)
            .is_some_and(|open| open.failed.contains(&0) && open.texts.contains_key(&0))
    });
    assert!(shows(runtime, "This PDF page could not render."));
    assert!(shows(runtime, "1 / 3 pages"), "{:?}", texts(runtime));
    served.end();
}

/// Puts the tab of the side panel, which has the keyboard, over its conversation.
fn split_off(runtime: &mut Runtime<App>) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let tab = main.tab_pane().and_then(|pane| pane.shown());
        let tab = tab.expect("a tab").id.clone();
        main.move_windows(std::slice::from_ref(&tab), Where::Tabs);
    });
    settle(runtime);
}

/// The panes that have a worker, with it.
fn readers(runtime: &Runtime<App>) -> Vec<(PaneId, u32)> {
    let main = main_of(runtime);
    (main.panes().into_iter())
        .filter_map(|pane| Some((pane, main.with_pane(pane, |main| main.pdf_worker())??)))
        .collect()
}

/// The pane that shows this document.
fn pane_with(runtime: &Runtime<App>, path: &str) -> PaneId {
    let main = main_of(runtime);
    let shows = |pane: &PaneId| {
        let open = main.with_pane(*pane, |main| main.pdf_open(path).is_some());
        open == Some(true)
    };
    main.panes().into_iter().find(shows).expect("a pane")
}

/// Every document on the screen is drawn and read, and nothing more is asked.
fn all_drawn(runtime: &Runtime<App>, paths: &[&str]) -> bool {
    let Some(main) = runtime.state.main() else {
        return false;
    };
    paths.iter().all(|path| {
        main.panes().into_iter().any(|pane| {
            main.with_pane(pane, |main| {
                !main.pdf_busy()
                    && main.pdf_open(path).is_some_and(|open| {
                        open.pages.contains_key(&0) && open.texts.contains_key(&0)
                    })
            }) == Some(true)
        })
    })
}

/// The full path of what has this key in a pane.
fn within(runtime: &Runtime<App>, pane: PaneId, key: &str) -> Option<String> {
    let place = main_of(runtime).pane_ref(pane)?.place();
    let inside = format!("pane:{place}/");
    let elements = runtime.elements();
    let found = elements
        .iter()
        .find(|one| one.path.contains(&inside) && one.key.as_deref() == Some(key));
    found.map(|one| one.path.to_string())
}

fn press_in(runtime: &mut Runtime<App>, pane: PaneId, key: &str) {
    let path = within(runtime, pane, key).unwrap_or_else(|| panic!("no {key}"));
    click(runtime, &path);
}

fn says_in(runtime: &Runtime<App>, pane: PaneId, words: &str) -> bool {
    let place = main_of(runtime).pane_ref(pane).expect("a pane").place();
    let inside = format!("pane:{place}/");
    let elements = runtime.elements();
    elements
        .iter()
        .any(|one| one.path.contains(&inside) && one.text.as_deref() == Some(words))
}

fn rect_in(runtime: &Runtime<App>, pane: PaneId, key: &str) -> [f32; 4] {
    let path = within(runtime, pane, key).unwrap_or_else(|| panic!("no {key}"));
    let elements = runtime.elements();
    let found = elements.iter().find(|one| *one.path == *path);
    found.expect("it was found").rect
}

fn type_in(runtime: &mut Runtime<App>, words: &str) {
    for letter in words.chars() {
        press(runtime, Key::Text(letter.to_string()));
    }
}

#[test]
fn a_pdf_beside_its_conversation_stays_open_with_one_worker() {
    let mut served = served(&made(MANUAL));
    let runtime = &mut served.runtime;
    // A file opens in a pane beside its conversation.
    show(runtime, PROGRAM, patient(), "docs/manual.pdf");
    assert_eq!(main_of(runtime).panes().len(), 2);
    until(runtime, "the pages", |runtime| {
        all_drawn(runtime, &["docs/manual.pdf"])
    });
    let first = readers(runtime);
    assert_eq!(first.len(), 1, "{first:?}");
    for _ in 0..40 {
        settle(runtime);
        assert_eq!(readers(runtime), first);
    }
    let pdf = first[0].0;
    assert!(says_in(runtime, pdf, "1 / 3 pages"), "{:?}", texts(runtime));
    served.end();
}

#[test]
fn two_pdfs_beside_each_other_are_searched_scrolled_and_closed_alone() {
    let mut served = served(&made(MANUAL));
    let runtime = &mut served.runtime;
    show(runtime, PROGRAM, patient(), "docs/manual.pdf");
    // Without the tree beside them a page is too large for all three to be in sight.
    click(runtime, "file-explorer");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_project_file("docs/tides.pdf", None, false);
    });
    settle(runtime);
    split_off(runtime);
    let both = ["docs/manual.pdf", "docs/tides.pdf"];
    until(runtime, "both documents", |runtime| {
        all_drawn(runtime, &both)
    });
    let manual = pane_with(runtime, "docs/manual.pdf");
    let tides = pane_with(runtime, "docs/tides.pdf");
    let workers = readers(runtime);
    assert_eq!(workers.len(), 2, "{workers:?}");

    // One is stepped through; the other stays where it was.
    let still = rect_in(runtime, tides, "pdf-page:1");
    press_in(runtime, manual, "pdf-next");
    assert!(
        says_in(runtime, manual, "2 / 3 pages"),
        "{:?}",
        texts(runtime)
    );
    assert!(
        says_in(runtime, tides, "1 / 3 pages"),
        "{:?}",
        texts(runtime)
    );
    assert_eq!(rect_in(runtime, tides, "pdf-page:1"), still);

    // ⌘F is for the pane with the keyboard. The other gets it before the search has run, which
    // goes to its page all the same, in its own pane.
    let left = rect_in(runtime, manual, "pdf-page:2");
    press_in(runtime, tides, "pdf-count");
    command(runtime, 'f');
    assert!(within(runtime, tides, "pdf-find").is_some());
    assert!(within(runtime, manual, "pdf-find").is_none());
    type_in(runtime, "harbour");
    press_in(runtime, manual, "pdf-count");
    until(runtime, "the hit", |runtime| {
        says_in(runtime, tides, "3 / 3 pages") && says_in(runtime, tides, "1/1")
    });
    settle(runtime);
    // The last page comes up as far as the document's end lets it: into the first page's place.
    assert!(rect_in(runtime, tides, "pdf-page:3")[1] < still[1] + still[3]);
    assert_eq!(rect_in(runtime, manual, "pdf-page:2"), left);

    command(runtime, 'f');
    type_in(runtime, "lamp");
    until(runtime, "the other search", |runtime| {
        says_in(runtime, manual, "1/2")
    });
    assert!(says_in(runtime, tides, "1/1"), "{:?}", texts(runtime));
    press(runtime, Key::Escape);
    assert!(within(runtime, manual, "pdf-find").is_none());
    assert!(within(runtime, tides, "pdf-find").is_some());

    // Closing one ends its worker and leaves the other.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.in_pane(tides, |main| main.close_shown_tab());
    });
    settle(runtime);
    let left: Vec<_> = workers
        .iter()
        .filter(|one| one.0 == manual)
        .copied()
        .collect();
    assert_eq!(readers(runtime), left);
    if cfg!(target_os = "linux") {
        let gone = workers
            .iter()
            .find(|one| one.0 == tides)
            .expect("its worker");
        assert!(!Path::new(&format!("/proc/{}", gone.1)).exists());
    }
    served.end();
}
