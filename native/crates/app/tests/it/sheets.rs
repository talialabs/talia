//! An Excel workbook in the file view: the process that reads it, and what is done with its cells.

use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use rune::{Key, KeyEvent, Mods, Runtime, clipboard};
use talia_native::app::App;
use talia_native::pdf::host::{Heard, Lost, Patience, Worker};
use talia_native::sheets::wire::{Ask, Said, Sheets, TILE};
use talia_native::sheets_scenes::{lamps, locked};
use talia_native_sheets::Refused;

use crate::file_tools::{arrive, asks_again};
use crate::pdf::{ENDS, PROGRAM, click, kill, patient, rect, shows, texts};
use crate::server::until;
use crate::window::main_of;
use crate::{scene, settle};

fn worker() -> (Worker<Sheets>, mpsc::Receiver<Heard<Sheets>>) {
    let (heard, said) = mpsc::channel();
    let worker = Worker::start(Path::new(PROGRAM), 1, patient(), heard, None).expect("it starts");
    (worker, said)
}

fn answer(said: &mpsc::Receiver<Heard<Sheets>>) -> Result<Said, Lost> {
    let heard = said.recv_timeout(Duration::from_secs(120));
    heard.expect("an answer").1
}

#[test]
fn the_worker_opens_draws_and_reads_a_workbook() {
    let (worker, said) = worker();
    worker.ask(Ask::Open(lamps().into()));
    let opened = Said::Open {
        names: vec!["Lamps".into(), "Oil".into()],
        active: 0,
    };
    assert_eq!(answer(&said), Ok(opened));

    worker.ask(Ask::Layout(0));
    let Ok(Said::Layout(0, Some(layout))) = answer(&said) else {
        panic!("no layout");
    };
    assert_eq!(layout.frozen, [2, 1]);
    assert_eq!(layout.merged, [[0, 0, 0, 3]]);
    worker.ask(Ask::Layout(7));
    assert_eq!(answer(&said), Ok(Said::Layout(7, None)));

    worker.ask(Ask::Draw(0, [0, 0]));
    let Ok(Said::Drawn {
        width,
        height,
        rgba,
        ..
    }) = answer(&said)
    else {
        panic!("no picture");
    };
    assert_eq!([width, height], TILE.map(|side| side * 2));
    let pixels = rgba.as_chunks::<4>().0;
    // The names of the columns stand on blue, the rest on paper.
    assert!(pixels.contains(&[0x2f, 0x55, 0x97, 255]));
    assert!(pixels.contains(&[255, 255, 255, 255]));
    worker.ask(Ask::Draw(7, [0, 0]));
    assert_eq!(answer(&said), Ok(Said::NotDrawn(7, [0, 0])));

    worker.ask(Ask::Words(1, [0, 0, 1, 1]));
    let words = Some("Barrel\tLitres\nThe old one\t1,240.50".to_owned());
    assert_eq!(answer(&said), Ok(Said::Words(1, [0, 0, 1, 1], words)));

    // What the process is held to.
    if cfg!(target_os = "linux") {
        let of = |file: &str| format!("/proc/{}/{file}", worker.id());
        let limits = std::fs::read_to_string(of("limits")).expect("the limits");
        let memory = (limits.lines())
            .find(|line| line.starts_with("Max address space"))
            .expect("a line");
        assert!(memory.contains("3221225472"), "{memory}");
        let folder = std::fs::read_link(of("cwd")).expect("a folder");
        assert_eq!(folder, Path::new("/"));
        let environment = std::fs::read(of("environ")).expect("the environment");
        for one in environment.split(|byte| *byte == 0) {
            let name = String::from_utf8_lossy(one);
            let name = name.split('=').next().unwrap_or_default();
            // What finds the fonts of the computer.
            let kept = ["", "LD_LIBRARY_PATH", "HOME"].contains(&name)
                || name.starts_with("XDG_")
                || name.starts_with("FONTCONFIG_");
            assert!(kept, "{name}");
        }
    }
}

#[test]
fn a_locked_workbook_and_what_is_none_are_refused() {
    for (bytes, why) in [
        (locked(), Refused::Locked),
        (b"a,b\n1,2\n".to_vec(), Refused::Damaged),
    ] {
        let (worker, said) = worker();
        worker.ask(Ask::Open(bytes.into()));
        assert_eq!(answer(&said), Ok(Said::Refused(why)));
    }
}

fn press(runtime: &mut Runtime<App>, key: Key, mods: Mods) {
    let mut event = KeyEvent::from(key);
    event.mods = mods;
    runtime.key(event);
    settle(runtime);
}

const SHIFT: Mods = Mods {
    shift: true,
    ..Mods::NONE
};

/// What ⌘C, or Ctrl+C, gives the clipboard.
fn copied(runtime: &mut Runtime<App>) -> Option<String> {
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    let mods = Mods {
        cmd: true,
        logo: cfg!(target_os = "macos"),
        ..Mods::default()
    };
    press(runtime, Key::Command('c'), mods);
    board.text().as_deref().cloned()
}

fn has(runtime: &Runtime<App>, key: &str) -> bool {
    let elements = runtime.elements();
    elements.iter().any(|one| one.key.as_deref() == Some(key))
}

/// Presses a cell of the part that scrolls, this far from where that begins.
fn press_cell(runtime: &mut Runtime<App>, x: f32, y: f32) {
    let [left, top, ..] = rect(runtime, "sheet-cells");
    runtime.pointer_move(left + x, top + y);
    settle(runtime);
    runtime.pointer_down(left + x, top + y);
    settle(runtime);
    runtime.pointer_up(left + x, top + y);
    settle(runtime);
}

#[test]
fn a_workbook_shows_its_sheets_and_its_cells_are_marked_and_copied() {
    let mut runtime = scene("file-workbook");
    assert!(shows(&runtime, "Lamps") && shows(&runtime, "Oil"));
    assert!(has(&runtime, "tile:0:0"), "{:?}", texts(&runtime));
    // The first column and two rows stay: the scrolled part begins with B3.
    press_cell(&mut runtime, 5.0, 5.0);
    assert_eq!(copied(&mut runtime).as_deref(), Some("South pier"));
    press(&mut runtime, Key::Right, Mods::default());
    press(&mut runtime, Key::Down, SHIFT);
    press(&mut runtime, Key::Right, SHIFT);
    assert_eq!(copied(&mut runtime).as_deref(), Some("10\t4.50\n11\t4.95"));
    // Up into the merged title: all of it is taken.
    press(&mut runtime, Key::Up, Mods::default());
    press(&mut runtime, Key::Up, Mods::default());
    press(&mut runtime, Key::Up, Mods::default());
    press(&mut runtime, Key::Up, Mods::default());
    let title = copied(&mut runtime).unwrap_or_default();
    assert_eq!(title.trim_end(), "Lamps of the harbour");

    click(&mut runtime, "sheet-tab:1");
    click(&mut runtime, "sheet-all");
    let all = copied(&mut runtime).unwrap_or_default();
    assert!(all.starts_with("Barrel\tLitres\t"), "{all}");
    press(&mut runtime, Key::Escape, Mods::default());
    assert!(!has(&runtime, "sheet-marked"));
    click(&mut runtime, "sheet-column:1");
    let column = copied(&mut runtime).unwrap_or_default();
    assert!(column.starts_with("Litres\n1,240.50\n"), "{column}");
}

#[test]
fn frozen_cells_stay_and_each_sheet_keeps_its_place() {
    let mut runtime = scene("file-workbook");
    let head = rect(&runtime, "sheet-top");
    let cells = rect(&runtime, "sheet-cells");
    press_cell(&mut runtime, 5.0, 5.0);
    let command = Mods {
        cmd: true,
        logo: cfg!(target_os = "macos"),
        ..Mods::default()
    };
    press(&mut runtime, Key::Down, command);
    let below = rect(&runtime, "sheet-cells")[1];
    assert!(below < cells[1] - 200.0, "{below} {cells:?}");
    assert_eq!(rect(&runtime, "sheet-top"), head);
    assert!(has(&runtime, "sheet-row:81") && !has(&runtime, "sheet-row:3"));
    click(&mut runtime, "sheet-tab:1");
    click(&mut runtime, "sheet-tab:0");
    assert_eq!(rect(&runtime, "sheet-cells")[1], below);
}

#[test]
fn a_workbook_that_cannot_be_shown_says_why() {
    let runtime = scene("file-workbook-locked");
    let said = "This file is locked with a password. Open it in another app.";
    assert!(shows(&runtime, said));
    let mut runtime = scene("file-workbook-large");
    assert!(shows(&runtime, "This workbook is too large to preview."));
    click(&mut runtime, "sheets-anyway");
    assert!(!shows(&runtime, "This workbook is too large to preview."));
}

#[test]
fn a_workbook_of_a_message_is_shown() {
    let runtime = scene("file-workbook-attachment");
    assert!(shows(&runtime, "lamps.xlsx") && has(&runtime, "tile:0:0"));
    assert!(runtime.find("attachment-save").is_some());
}

fn reads_with(runtime: &mut Runtime<App>, program: &str, patience: Patience) {
    let program = program.into();
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.set_sheet_program(program, patience);
    });
    asks_again(runtime);
    arrive(runtime, &lamps());
}

/// Its first picture is here, and nothing more is asked.
fn drawn(runtime: &Runtime<App>) -> bool {
    !main_of(runtime).sheets_busy() && has(runtime, "tile:0:0")
}

#[test]
fn a_lost_process_costs_a_part_at_most_and_ends_with_the_view() {
    let mut runtime = scene("file-workbook");
    let runtime = &mut runtime;
    reads_with(runtime, ENDS, patient());
    until(runtime, "the failure", |runtime| {
        shows(runtime, "This workbook could not be loaded.")
    });
    reads_with(runtime, PROGRAM, patient());
    until(runtime, "the sheet", drawn);
    let failed = "This part could not be drawn.";
    assert!(!shows(runtime, failed));

    // Ended while nothing was asked of it: another takes its place.
    if cfg!(target_os = "linux") {
        let process = main_of(runtime).sheet_workers()[0];
        kill(process);
        click(runtime, "sheet-tab:1");
        until(runtime, "the other sheet", drawn);
        assert_ne!(main_of(runtime).sheet_workers(), [process]);
        assert!(!shows(runtime, failed));
        click(runtime, "sheet-tab:0");
        until(runtime, "the first sheet", drawn);
    }

    // Too slow over a part: that one is given up.
    let hurried = Patience {
        draw: Duration::from_millis(1),
        ..patient()
    };
    reads_with(runtime, PROGRAM, hurried);
    until(runtime, "something given up", |runtime| {
        shows(runtime, failed) || shows(runtime, "This sheet could not be shown.")
    });

    // Another tab in its place: the process is gone.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_project_file("README.md", None, true);
    });
    settle(runtime);
    assert!(main_of(runtime).sheet_workers().is_empty());
}

#[test]
fn cells_copied_while_others_are_on_their_way_are_the_ones_that_are_copied() {
    let mut runtime = scene("file-workbook");
    let runtime = &mut runtime;
    reads_with(runtime, PROGRAM, patient());
    until(runtime, "the sheet", drawn);
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    press_cell(runtime, 5.0, 5.0);
    // The second is asked for before the first is answered: nothing settles between them.
    let command = Mods {
        cmd: true,
        logo: cfg!(target_os = "macos"),
        ..Mods::default()
    };
    for (key, mods) in [
        (Key::Command('c'), command),
        (Key::Down, Mods::default()),
        (Key::Command('c'), command),
    ] {
        let mut event = KeyEvent::from(key);
        event.mods = mods;
        runtime.key(event);
    }
    until(runtime, "the second cell", |_| {
        board.text().as_deref().map(String::as_str) == Some("Fish market")
    });
}
