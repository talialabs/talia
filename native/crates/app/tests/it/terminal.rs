//! A terminal in its tab below its thread: what its keys send, the question before it is closed, and one shell of
//! the real server from the first letter to the last.

use std::cell::Cell;
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
use rune::PointerButton;
use rune::{ClipboardContent, Env, Key, KeyEvent, Mods, Runtime, WheelEvent};
use serde_json::{Value, json};
use talia_native::app::right::Surface;
use talia_native::app::{App, Main, Server};
use talia_native::{SIZE, host_with, terminal_scenes};
use talia_native_client::Store;
use talia_native_client::connection::State as Connection;
use talia_native_client::tabs::{Content, Tab};
use talia_native_client::terminal::Color;
use talia_native_client::terminal::kept::Split;
use talia_native_client::thread::Kind;
use talia_native_client::{Action, Call, Event, NOT_REACHED, News, Refusal};
use talia_native_testing::{Home, PATIENCE, Server as Talia};

use crate::held_keys::has_the_keyboard;
use crate::{FRAME, enter, scene, scene_timed, settle};

const SCREEN: &str = "screen:term-1";

/// The payloads of the calls of one method that the app has asked for.
pub(crate) fn calls(runtime: &Runtime<App>, method: &str) -> Vec<Value> {
    let main = runtime.state.main().expect("the main screen");
    let Server::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    let payload = |action: &Action| match action {
        Action::Call { call, .. } if call.method == method => Some(call.payload.clone()),
        _ => None,
    };
    actions.iter().filter_map(payload).collect()
}

fn typed(runtime: &Runtime<App>) -> String {
    calls(runtime, "terminal.write")
        .iter()
        .filter_map(|payload| payload["data"].as_str())
        .collect()
}

/// Answers every call that waits, so that what came after it is asked for.
pub(crate) fn answer(runtime: &mut Runtime<App>) {
    let waiting: Vec<(u64, Value)> = {
        let main = runtime.state.main().expect("the main screen");
        let Server::Scripted(actions) = &main.server else {
            panic!("a scripted server");
        };
        { actions.iter() }
            .filter_map(|action| match action {
                Action::Call { number, call, .. } => Some((*number, nothing(call.method))),
                _ => None,
            })
            .collect()
    };
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        for (number, value) in waiting {
            let answer = Ok(value);
            main.heard(Event::Answered { number, answer });
        }
    });
    settle(runtime);
}

/// An answer that says nothing: an empty object where the method answers with an object.
pub(crate) fn nothing(method: &str) -> Value {
    match method {
        "terminal.open" | "assets.createUrl" | "orchestration.dispatchCommand" => json!({}),
        _ => Value::Null,
    }
}

fn key(runtime: &mut Runtime<App>, key: Key, mods: Mods) {
    runtime.key(KeyEvent { key, mods });
    settle(runtime);
}

/// The key of a terminal's tab.
fn tab(runtime: &Runtime<App>, terminal: &str) -> String {
    let main = runtime.state.main().expect("main");
    let surface = format!("terminal:{terminal}");
    let is_it =
        |tab: &&Tab| matches!(&tab.content, Content::Surface { surface: of, .. } if *of == surface);
    let mut panes = main.panes().into_iter();
    let found = panes.find_map(|pane| {
        main.with_pane(pane, |main| {
            let tabs = &main.tab_pane()?.tabs;
            tabs.iter().find(is_it).map(|tab| tab.id.clone())
        })?
    });
    format!("thread-tab:{}", found.expect("a tab"))
}

/// The path of its cross.
fn cross(runtime: &Runtime<App>, terminal: &str) -> String {
    let tab = format!("{}/", tab(runtime, terminal));
    let elements = runtime.elements();
    let mut paths = elements.iter().map(|one| one.path.to_string());
    let found = paths.find(|path| path.contains(&tab) && path.ends_with("/close"));
    found.expect("a cross")
}

fn close(runtime: &mut Runtime<App>, terminal: &str) {
    let cross = cross(runtime, terminal);
    runtime.click(&cross);
    settle(runtime);
}

/// The pane is as wide as it is, so the shell is told how many letters fit.
#[test]
fn the_view_tells_the_shell_its_size() {
    let mut runtime = scene("terminal");
    answer(&mut runtime);
    let sizes = calls(&runtime, "terminal.resize");
    let size = sizes.last().expect("the measured size");
    let cols = size["cols"].as_u64().expect("columns");
    let rows = size["rows"].as_u64().expect("rows");
    assert!((80..=200).contains(&cols), "{cols} columns");
    assert!((8..=40).contains(&rows), "{rows} rows");

    // The panel takes some of its width.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.open_surface(Surface::Diff);
    });
    settle(&mut runtime);
    let narrower = calls(&runtime, "terminal.resize");
    assert!(narrower.last().expect("a size")["cols"].as_u64() < Some(cols));
}

/// `filesystem.getMetadata` takes paths only: a field the contract does not have is dropped unread.
#[test]
fn a_hovered_path_is_asked_about_by_its_path_alone() {
    let mut runtime = scene("tools");
    runtime.update(|app, _| terminal_scenes::open(app, false, "see /etc/hosts\r\n"));
    settle(&mut runtime);
    answer(&mut runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.terminal_point("term-1", 6, 0);
    });
    settle(&mut runtime);
    let asked = calls(&runtime, "filesystem.getMetadata");
    assert_eq!(asked.last(), Some(&json!({"paths": ["/etc/hosts"]})));
}

#[test]
fn keys_go_to_the_shell_but_for_those_of_terminals() {
    let mut runtime = scene("terminal");
    answer(&mut runtime);
    runtime.click(SCREEN);
    settle(&mut runtime);
    // Off a Mac, Control comes with `cmd`, and its letter as a command.
    let ctrl = Mods {
        cmd: true,
        ctrl: true,
        ..Mods::default()
    };
    // Ctrl+D and Ctrl+W are not among them: off a Mac they split and close the terminal, as in
    // the web app.
    for letter in ['c', 'b', 'v'] {
        key(&mut runtime, Key::Command(letter), ctrl);
    }
    key(&mut runtime, Key::Tab, Mods::default());
    key(&mut runtime, Key::Escape, Mods::default());
    key(&mut runtime, Key::Up, Mods::default());
    key(&mut runtime, Key::Text("é".to_owned()), Mods::default());
    key(&mut runtime, Key::Enter, Mods::default());
    assert_eq!(typed(&runtime), "\x03\x02\x16\t\x1b\x1b[Aé\r");
    let main = runtime.state.main().expect("main");
    assert_eq!(main.held_terminal(), Some("term-1"));

    // ⌘W, and Ctrl+W elsewhere, asks to close it (`terminal.close`).
    let command = Mods {
        cmd: true,
        logo: cfg!(target_os = "macos"),
        ctrl: !cfg!(target_os = "macos"),
        ..Mods::default()
    };
    key(&mut runtime, Key::Command('w'), command);
    assert!(runtime.find("close-confirm").is_some());
}

#[test]
fn a_terminal_is_closed_only_after_the_question() {
    let mut runtime = scene("terminal");
    answer(&mut runtime);
    close(&mut runtime, "term-1");
    assert!(calls(&runtime, "terminal.close").is_empty());
    // Return says no.
    assert!(has_the_keyboard(&runtime, "close-cancel"));
    runtime.click("close-cancel");
    settle(&mut runtime);
    assert!(runtime.find("close-confirm").is_none());
    assert!(runtime.find(SCREEN).is_some());

    close(&mut runtime, "term-1");
    runtime.click("close-confirm");
    settle(&mut runtime);
    let closed = calls(&runtime, "terminal.close");
    assert_eq!(closed.len(), 1);
    assert_eq!(closed[0]["terminalId"], "term-1");
    assert_eq!(closed[0]["deleteHistory"], true);
    assert_eq!(runtime.state.main().expect("main").held_terminal(), None);
    assert_eq!(runtime.state.main().expect("main").panes().len(), 1);
}

/// The server closes the shells of a settled thread itself and keeps what they printed.
#[test]
fn a_shell_the_server_closed_keeps_its_history() {
    let mut runtime = scene("terminal");
    answer(&mut runtime);
    let main = runtime.state.main().expect("the main screen");
    let Server::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    let attached = actions.iter().rev().find_map(|action| match action {
        Action::Follow { number, follow } if follow.method == "terminal.attach" => Some(*number),
        _ => None,
    });
    let number = attached.expect("the terminal is followed");
    let closed = json!({"type": "closed", "threadId": "t1", "terminalId": "term-1"});
    runtime.update(|app, _| {
        let news = News::Values(vec![closed]);
        { app.main_mut().expect("main") }.heard(Event::Streamed { number, news });
    });
    settle(&mut runtime);
    assert!(runtime.find(SCREEN).is_none(), "its tab goes");
    assert!(calls(&runtime, "terminal.close").is_empty());
}

#[test]
fn a_close_that_is_not_answered_is_not_sent_again() {
    let mut runtime = scene("terminal");
    answer(&mut runtime);
    close(&mut runtime, "term-1");
    runtime.click("close-confirm");
    settle(&mut runtime);
    let main = runtime.state.main().expect("main");
    let Server::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    let (number, call) = { actions.iter() }
        .find_map(|action| match action {
            Action::Call { number, call } if call.method == "terminal.close" => {
                Some((*number, call.clone()))
            }
            _ => None,
        })
        .expect("the shell is told to end");
    assert_eq!(call, Call::change("terminal.close", call.payload.clone()));
    runtime.update(|app, _| {
        let refusal = Refusal {
            tag: NOT_REACHED.to_owned(),
            text: "Not connected.".to_owned(),
        };
        let answer = Err(refusal);
        let main = app.main_mut().expect("main");
        main.heard(Event::Answered { number, answer });
    });
    settle(&mut runtime);
    let main = runtime.state.main().expect("main");
    let said = "The server did not answer: the terminal's shell may still be running.";
    assert_eq!(main.notices_said()[0].1, said);
}

#[test]
fn a_terminal_that_is_still_opening_is_closed_only_after_the_question() {
    let mut runtime = scene("tools");
    runtime.update(|app, _| app.main_mut().expect("main").new_terminal());
    settle(&mut runtime);
    assert_eq!(calls(&runtime, "terminal.open").len(), 1);
    let main = runtime.state.main().expect("main");
    let terminal = main.held_terminal().expect("a terminal").to_owned();
    close(&mut runtime, &terminal);
    assert!(runtime.find("close-confirm").is_some());
    runtime.click("close-confirm");
    settle(&mut runtime);
    assert_eq!(runtime.state.main().expect("main").held_terminal(), None);
    assert_eq!(runtime.state.main().expect("main").panes().len(), 1);
    // The shell that opens after all is ended.
    assert!(calls(&runtime, "terminal.close").is_empty());
    answer(&mut runtime);
    assert_eq!(calls(&runtime, "terminal.close").len(), 1);
}

#[test]
fn the_question_is_about_the_terminal_it_will_close() {
    let mut runtime = scene("terminal");
    answer(&mut runtime);
    let main = runtime.state.main().expect("main");
    let thread = main.thread_id().expect("a thread").to_owned();
    let Server::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    let metadata = { actions.iter() }
        .find_map(|action| match action {
            Action::Follow { number, follow } if follow.method == "subscribeTerminalMetadata" => {
                Some(*number)
            }
            _ => None,
        })
        .expect("the list is followed");
    runtime.update(|app, _| {
        let news = News::Values(vec![json!({"type": "snapshot", "terminals": [{
            "threadId": thread, "terminalId": "term-1", "label": "cargo",
            "hasRunningSubprocess": true,
        }]})]);
        let main = app.main_mut().expect("main");
        main.heard(Event::Streamed {
            number: metadata,
            news,
        });
    });
    settle(&mut runtime);
    close(&mut runtime, "term-1");
    runtime.update(|app, _| app.main_mut().expect("main").open_thread("t2"));
    settle(&mut runtime);
    assert!(
        runtime
            .elements()
            .iter()
            .any(|one| { one.accessible_name.as_deref() == Some("Close \"cargo\"?") })
    );
    runtime.click("close-confirm");
    settle(&mut runtime);
    let closed = calls(&runtime, "terminal.close");
    assert_eq!(closed.len(), 1);
    assert_eq!(closed[0]["threadId"], thread.as_str());
}

#[test]
fn a_terminal_stays_while_the_server_cannot_be_told_to_end_it() {
    let mut runtime = scene("terminal");
    answer(&mut runtime);
    let gone = |runtime: &mut Runtime<App>, state: Connection| {
        runtime.update(|app, _| app.main_mut().expect("main").view.connection = state);
        settle(runtime);
    };
    let away = Connection::Connecting { failures: 1 };

    gone(&mut runtime, away.clone());
    close(&mut runtime, "term-1");
    assert!(runtime.find("close-confirm").is_none());
    assert!(runtime.find(SCREEN).is_some());
    let main = runtime.state.main().expect("main");
    let said = "Not connected: the terminal stays open until its shell can be ended.";
    assert_eq!(main.notices_said()[0].1, said);

    // Nor when the connection is lost while the question is open.
    gone(&mut runtime, Connection::Connected { failures: 0 });
    close(&mut runtime, "term-1");
    gone(&mut runtime, away);
    runtime.click("close-confirm");
    settle(&mut runtime);
    assert!(runtime.find(SCREEN).is_some());
    assert!(calls(&runtime, "terminal.close").is_empty());
}

/// Ctrl+Shift with a letter off a Mac, ⌘ with it on one.
fn command_letter(runtime: &mut Runtime<App>, letter: char) {
    let mac = cfg!(target_os = "macos");
    let mods = Mods {
        cmd: true,
        logo: mac,
        ctrl: !mac,
        shift: !mac,
        ..Mods::default()
    };
    key(runtime, Key::Command(letter), mods);
}

fn named(runtime: &Runtime<App>, name: &str) -> bool {
    let elements = runtime.elements();
    let mut names = elements
        .iter()
        .filter_map(|one| one.accessible_name.as_deref());
    names.any(|one| one == name)
}

#[test]
fn the_search_counts_its_matches_and_steps_through_them() {
    let mut runtime = scene("terminal");
    answer(&mut runtime);
    runtime.click(SCREEN);
    settle(&mut runtime);
    command_letter(&mut runtime, 'f');
    assert!(runtime.find("terminal-find:term-1").is_some());
    let count = |runtime: &Runtime<App>| {
        let main = runtime.state.main().expect("main");
        main.terminal_find("term-1").expect("the bar").count()
    };
    assert_eq!(count(&runtime), "");
    for letter in "signal".chars() {
        key(&mut runtime, Key::Text(letter.to_string()), Mods::default());
    }
    // The newest first; what is typed does not reach the shell.
    assert_eq!(count(&runtime), "3/3");
    key(&mut runtime, Key::Enter, Mods::default());
    assert_eq!(count(&runtime), "1/3");
    let shift = Mods {
        shift: true,
        ..Mods::default()
    };
    key(&mut runtime, Key::Enter, shift);
    assert_eq!(count(&runtime), "3/3");
    runtime.click("find-previous:term-1");
    settle(&mut runtime);
    assert_eq!(count(&runtime), "2/3");
    let main = runtime.state.main().expect("main");
    assert_eq!(main.terminal_selected("term-1").as_deref(), Some("signal"));
    assert_eq!(typed(&runtime), "");

    // Escape gives the keyboard back to the shell, and Ctrl+C is the shell's again.
    key(&mut runtime, Key::Escape, Mods::default());
    assert!(runtime.find("terminal-find:term-1").is_none());
    let ctrl = Mods {
        cmd: true,
        ctrl: true,
        ..Mods::default()
    };
    key(&mut runtime, Key::Command('c'), ctrl);
    assert_eq!(typed(&runtime), "\x03");
}

#[test]
fn a_selection_goes_into_the_message_with_its_record() {
    let mut runtime = scene("terminal");
    answer(&mut runtime);
    let (x, y) = runtime.find(SCREEN).expect("the grid");
    let press = |runtime: &mut Runtime<App>| {
        runtime.secondary_down(x, y);
        runtime.secondary_up(x, y);
        settle(runtime);
    };
    press(&mut runtime);
    assert!(named(&runtime, "Jump to latest"));
    runtime.click("terminal-menu-Select all");
    settle(&mut runtime);
    press(&mut runtime);
    runtime.click("terminal-menu-Add to chat");
    settle(&mut runtime);
    // Into the conversation, which has the keyboard now.
    let main = runtime.state.main().expect("main");
    assert_eq!(main.held_terminal(), None);
    let words = main.draft_words();
    assert!(words.starts_with("[Terminal 1 lines 1-"), "{words}");
    assert!(
        words.contains("](t3-context://v1/terminal/terminal_"),
        "{words}"
    );
    let records = main.context_records(&words);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["terminalId"], "term-1");
    assert!(
        records[0]["text"]
            .as_str()
            .is_some_and(|text| text.starts_with("keeper@lighthouse")),
        "{}",
        records[0]
    );
    // A chip in the field, not the link.
    assert!(
        !main.draft.text.contains("t3-context"),
        "{}",
        main.draft.text
    );
    assert_eq!(main.terminal_selected("term-1"), None);

    // It goes with the message.
    runtime.click("message");
    settle(&mut runtime);
    key(&mut runtime, Key::Enter, Mods::default());
    let main = runtime.state.main().expect("main");
    let Server::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    let sent = { actions.iter() }
        .find_map(|action| match action {
            Action::Send { message, .. } => Some(message.clone()),
            _ => None,
        })
        .expect("the message is sent");
    let context = sent.context.expect("a context");
    let records = context["records"].as_array().expect("records");
    assert_eq!(records.len(), 1, "{}", sent.text);
}

#[test]
fn an_entry_that_has_nothing_to_take_does_nothing() {
    let mut runtime = scene("terminal");
    answer(&mut runtime);
    let (x, y) = runtime.find(SCREEN).expect("the grid");
    runtime.secondary_down(x, y);
    runtime.secondary_up(x, y);
    settle(&mut runtime);
    runtime.click("terminal-menu-Add to chat");
    settle(&mut runtime);
    assert_eq!(runtime.state.main().expect("main").draft_words(), "");
}

/// The middle of a cell of the grid, a quarter from its left or right edge.
fn point(runtime: &Runtime<App>, key: &str, col: u16, row: u16, right: bool) -> (f32, f32) {
    let grid = runtime.elements();
    let grid = { grid.iter() }
        .find(|one| one.key.as_deref() == Some(key))
        .expect("the grid");
    let main = runtime.state.main().expect("main");
    let wide = main.terminal.cell_width().expect("a letter was measured");
    let across = f32::from(col) + if right { 0.75 } else { 0.25 };
    let x = grid.rect[0] + 12.0 + across * wide;
    let y = grid.rect[1] + 8.0 + (f32::from(row) + 0.5) * 17.0;
    (x, y)
}

fn drag(runtime: &mut Runtime<App>, from: (f32, f32), to: (f32, f32)) {
    runtime.pointer_down(from.0, from.1);
    runtime.frame(FRAME);
    runtime.pointer_move(to.0, to.1);
    runtime.frame(FRAME);
    runtime.pointer_up(to.0, to.1);
    settle(runtime);
}

fn copied(runtime: &mut Runtime<App>) -> Option<String> {
    let shift = Mods {
        cmd: true,
        ctrl: true,
        shift: true,
        ..Mods::default()
    };
    key(runtime, Key::Command('c'), shift);
    runtime.take_copy_request().map(|write| write.to_string())
}

fn first_line(runtime: &Runtime<App>) -> String {
    let main = runtime.state.main().expect("main");
    let screen = &main.terminal("term-1").expect("a terminal").screen;
    screen.text().lines().next().unwrap_or_default().to_owned()
}

#[test]
fn what_scrolled_away_comes_back_and_is_selected_copied_and_pasted() {
    let mut runtime = scene("tools");
    let history: String = (1..=200)
        .map(|line| format!("line {line} of it\r\n"))
        .collect();
    runtime.update(|app, _| terminal_scenes::open(app, false, &history));
    settle(&mut runtime);
    answer(&mut runtime);
    let end = first_line(&runtime);

    let (x, y) = runtime.find(SCREEN).expect("the grid");
    // Ten lines of 17 points; positive moves the words down, towards what scrolled away.
    runtime.wheel_event(WheelEvent::new(0.0, 170.0).at(x, y));
    settle(&mut runtime);
    let number = |line: &str| {
        let word = line.split(' ').nth(1);
        word.and_then(|word| word.parse::<u32>().ok())
            .unwrap_or_default()
    };
    assert_eq!(number(&first_line(&runtime)) + 10, number(&end));

    // A drag selects, two presses a word.
    let from = point(&runtime, SCREEN, 0, 0, false);
    let to = point(&runtime, SCREEN, 3, 1, true);
    drag(&mut runtime, from, to);
    let top = number(&first_line(&runtime));
    let selected = copied(&mut runtime).expect("copied");
    assert_eq!(selected, format!("line {top} of it\nline"));
    let word = point(&runtime, SCREEN, 1, 2, false);
    for _ in 0..2 {
        runtime.pointer_down(word.0, word.1);
        runtime.frame(FRAME);
        runtime.pointer_up(word.0, word.1);
        runtime.frame(FRAME);
    }
    assert_eq!(copied(&mut runtime).as_deref(), Some("line"));
    // A single click selects nothing.
    let elsewhere = point(&runtime, SCREEN, 8, 4, false);
    drag(&mut runtime, elsewhere, elsewhere);
    assert_eq!(copied(&mut runtime), None);

    // Paste goes to the shell, and the screen to its end.
    let shift = Mods {
        cmd: true,
        ctrl: true,
        shift: true,
        ..Mods::default()
    };
    key(&mut runtime, Key::Command('v'), shift);
    let asked = runtime.take_clipboard_read_requests();
    let read = asked.first().expect("the clipboard is read");
    runtime.complete_clipboard_read(read.id, ClipboardContent::new("echo one\necho two"));
    settle(&mut runtime);
    assert_eq!(typed(&runtime), "echo one\recho two");
    assert_eq!(first_line(&runtime), end);
}

/// Chosen in a new tab, it takes that one's place and has the keyboard.
#[test]
fn a_terminal_from_a_new_tab_has_the_keyboard() {
    let mut runtime = scene("light");
    crate::beside::new_tab(&mut runtime);
    runtime.click("open:t");
    settle(&mut runtime);
    let main = runtime.state.main().expect("main");
    let shown: Vec<_> = { main.panes().into_iter() }
        .map(|pane| main.with_pane(pane, |main| main.held_terminal().map(str::to_owned)))
        .collect();
    assert_eq!(main.panes().len(), 1, "{shown:?}");
    assert!(main.held_terminal().is_some(), "{shown:?}");
    key(&mut runtime, Key::Text("a".to_owned()), Mods::default());
    answer(&mut runtime);
    key(&mut runtime, Key::Text("b".to_owned()), Mods::default());
    assert!(typed(&runtime).ends_with('b'), "{:?}", typed(&runtime));
}

/// A new tab from a surface that shares its thread's pane opens as much as one from the thread.
#[test]
fn a_new_tab_from_a_terminal_opens_things_for_its_thread() {
    let mut runtime = scene("light");
    crate::beside::new_tab(&mut runtime);
    let offered = |runtime: &Runtime<App>| -> Vec<char> {
        let letters = 'a'..='z';
        letters
            .filter(|letter| runtime.find(&format!("open:{letter}")).is_some())
            .collect()
    };
    let from_thread = offered(&runtime);
    assert!(from_thread.contains(&'t'), "{from_thread:?}");
    runtime.click("open:t");
    settle(&mut runtime);
    // The key is the shell's while the terminal has the keyboard.
    runtime.click("new-tab");
    settle(&mut runtime);
    assert_eq!(offered(&runtime), from_thread);
    runtime.click("open:t");
    settle(&mut runtime);
    let main = runtime.state.main().expect("main");
    assert!(
        main.held_terminal()
            .is_some_and(|it| it.starts_with("term-2"))
    );
    assert_eq!(main.panes().len(), 1);
}

#[test]
fn several_terminals_have_numbers_and_each_its_own_shell() {
    let mut runtime = scene("terminal");
    answer(&mut runtime);
    runtime.update(|app, _| app.main_mut().expect("main").new_terminal());
    settle(&mut runtime);
    answer(&mut runtime);
    let opened = calls(&runtime, "terminal.open");
    assert_eq!(opened.len(), 2);
    let second = opened[1]["terminalId"].as_str().expect("an id");
    assert!(second.starts_with("term-2"), "{second}");
    let main = runtime.state.main().expect("main");
    // Both in the pane below the thread.
    assert_eq!(main.panes().len(), 2);
    assert_eq!(main.tab_pane().expect("a pane").tabs.len(), 2);
    assert_eq!(main.held_terminal(), Some(second));
    assert_eq!(main.terminal_title(second), "Terminal 2");
    // What is typed goes to the one that is shown.
    runtime.click(&format!("screen:{second}"));
    settle(&mut runtime);
    key(&mut runtime, Key::Text("a".to_owned()), Mods::default());
    let writes = calls(&runtime, "terminal.write");
    assert_eq!(writes.last().expect("a write")["terminalId"], second);
    let first = tab(&runtime, "term-1");
    runtime.click(&first);
    settle(&mut runtime);
    key(&mut runtime, Key::Text("b".to_owned()), Mods::default());
    let writes = calls(&runtime, "terminal.write");
    assert_eq!(writes.last().expect("a write")["terminalId"], "term-1");
}

fn now() -> talia_native_client::time::Millis {
    talia_native::clock()
}

/// Draws as a screen would until `done`.
fn until(runtime: &mut Runtime<App>, what: &str, done: impl Fn(&Runtime<App>) -> bool) {
    let start = Instant::now();
    while !done(runtime) {
        assert!(start.elapsed() < PATIENCE, "{what} did not happen");
        runtime.frame(FRAME);
        crate::still::watch(runtime);
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A real server, the app signed in to it, and a terminal opened from the panel's list.
struct Real {
    tokio: tokio::runtime::Runtime,
    home: Home,
    server: Option<Talia>,
    runtime: Runtime<App>,
    id: String,
}

/// The diff opens beside the thread, and the keyboard stays with the terminal.
fn diff_beside(runtime: &mut Runtime<App>) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.add_surface("one", &Surface::Diff);
    });
}

fn shown_surface(runtime: &Runtime<App>) -> Option<String> {
    runtime.state.main()?.held_terminal().map(str::to_owned)
}

impl Real {
    fn new() -> Self {
        let tokio = tokio::runtime::Runtime::new().expect("a runtime");
        let home = Home::new();
        let (server, link) = tokio.block_on(async {
            let server = Talia::start(&home, 0).await;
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

        // A new tab opens a terminal, which has the keyboard at once.
        crate::settle(&mut runtime);
        crate::beside::new_tab(&mut runtime);
        runtime.click("open:t");
        // A press arranges the tabs; what a pane shows follows at the next look.
        until(&mut runtime, "a terminal's tab", |runtime| {
            shown_surface(runtime).is_some()
        });
        let id = shown_surface(&runtime).expect("a terminal's tab");
        // The id has a random end until the server's list is there.
        assert!(id.starts_with("term-1"), "{id}");
        let mut real = Self {
            tokio,
            home,
            server: Some(server),
            runtime,
            id,
        };
        real.until_shown("$");
        real
    }

    fn shown(&self) -> String {
        let main = self.runtime.state.main().expect("main");
        let term = main.terminal(&self.id);
        term.map_or_else(String::new, |term| term.screen.text())
    }

    fn until_shown(&mut self, wanted: &str) {
        let start = Instant::now();
        while !self.shown().contains(wanted) {
            assert!(
                start.elapsed() < PATIENCE,
                "no {wanted:?} in:\n{}",
                self.shown()
            );
            self.runtime.frame(FRAME);
            crate::still::watch(&self.runtime);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Gives the keyboard to another part of the tab, which [`Real::run`] then types into.
    fn use_part(&mut self, part: &str) {
        part.clone_into(&mut self.id);
        self.runtime.click(&format!("screen:{part}"));
        self.until_shown("$");
    }

    /// The app is closed and started again on the same device.
    fn restart(&mut self) {
        let store = Store::in_home(&self.home.path().join("home"));
        let host = host_with(store, now);
        self.runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
        until(&mut self.runtime, "the terminal's tab again", |runtime| {
            shown_surface(runtime).is_some()
        });
    }

    fn run(&mut self, command: &str, wanted: &str) {
        enter(&mut self.runtime, command);
        self.until_shown(wanted);
    }

    fn press(&mut self, key: Key) {
        self.runtime.key(KeyEvent {
            key,
            mods: Mods::default(),
        });
    }

    fn end(mut self) {
        drop(self.runtime);
        if let Some(server) = self.server.take() {
            self.tokio.block_on(server.kill());
        }
    }
}

#[test]
fn a_shell_of_the_server_is_typed_into_resized_interrupted_and_closed() {
    let mut real = Real::new();
    // Output, Enter and colours.
    real.run(
        "printf 'sum-%s \\033[31mred\\033[0m\\n' $((6*7))",
        "sum-42 red",
    );
    let red = {
        let main = real.runtime.state.main().expect("main");
        let screen = &main.terminal(&real.id).expect("a terminal").screen;
        let mut runs = screen.rows.iter().flat_map(|row| &row.runs);
        runs.any(|run| run.text == "red" && run.fg == Color::Indexed(1))
    };
    assert!(red, "{}", real.shown());

    // "Add to chat": the server keeps the record with the message.
    let id = real.id.clone();
    real.runtime.update(|app, tx| {
        let main = app.main_mut().expect("main");
        main.terminal_select_all(&id);
        assert!(main.terminal_add_to_chat(&id));
        // The menu goes to the conversation, too.
        main.focus_pane(main.talk_pane());
        main.send(tx);
    });
    until(
        &mut real.runtime,
        "the message with its record",
        |runtime| {
            let main = runtime.state.main().expect("main");
            let mut items = main
                .thread()
                .into_iter()
                .flat_map(|thread| thread.items.iter());
            items.any(|item| match &item.kind {
                Kind::User { text, context, .. } => {
                    let record = &context["records"][0];
                    text.contains("](t3-context://v1/terminal/")
                        && record["kind"] == "terminal"
                        && record["text"]
                            .as_str()
                            .is_some_and(|it| it.contains("sum-42 red"))
                }
                _ => false,
            })
        },
    );
    let tab = tab(&real.runtime, &real.id);
    real.runtime.click(&tab);
    settle(&mut real.runtime);
    real.runtime.click(&format!("screen:{}", real.id));

    // Ctrl+C ends what runs.
    real.run("echo go; sleep 600", "\ngo");
    let ctrl = Mods {
        cmd: true,
        ctrl: true,
        ..Mods::default()
    };
    real.runtime.key(KeyEvent {
        key: Key::Command('c'),
        mods: ctrl,
    });
    real.run("echo back-$((1+1))", "back-2");

    // The shell knows the size of what is drawn, also after something opens beside it.
    let told = |real: &mut Real, mark: &str| {
        let main = real.runtime.state.main().expect("main");
        let size = main.terminal(&real.id).expect("a terminal").screen.size;
        let said = format!("{mark} {} {}", size.rows, size.cols);
        real.run(&format!("echo {mark} $(stty size)"), &said);
        size.cols
    };
    let wide = told(&mut real, "first");
    // The thread is behind the terminal's tab, so the diff opens next to that.
    real.runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        let terminal = main.pane();
        main.open_surface(Surface::Diff);
        main.focus_pane(terminal);
    });
    settle(&mut real.runtime);
    real.runtime.click(&format!("screen:{}", real.id));
    let narrow = told(&mut real, "second");
    assert!(wide > narrow, "{narrow} after {wide}");

    // Closing asks, and ends the shell.
    let id = real.id.clone();
    let cross = cross(&real.runtime, &id);
    real.runtime.click(&cross);
    until(&mut real.runtime, "the question", |runtime| {
        runtime.find("close-confirm").is_some()
    });
    real.runtime.click("close-confirm");
    until(&mut real.runtime, "the tab to go", |runtime| {
        shown_surface(runtime).is_none()
    });
    real.end();
}

#[test]
fn full_screen_programs_take_the_screen_the_cursor_keys_and_the_mouse() {
    let mut real = Real::new();
    // `less` shows the beginning, follows the keys, and gives the screen back.
    real.run("seq 1 400 > n; echo made", "\nmade");
    enter(&mut real.runtime, "less n");
    real.until_shown("1\n2\n3\n");
    assert!(!real.shown().contains("made"), "{}", real.shown());
    real.press(Key::End);
    real.until_shown("399\n400\n");
    real.press(Key::Up);
    real.until_shown("\n399\n");
    real.press(Key::Text("q".to_owned()));
    real.until_shown("made");

    // `vim` takes the cursor keys in the form it asked for.
    enter(&mut real.runtime, "vim -u NONE -N words");
    real.until_shown("~\n~\n~");
    real.press(Key::Text("i".to_owned()));
    for letter in "helo".chars() {
        real.press(Key::Text(letter.to_string()));
    }
    real.press(Key::Left);
    real.press(Key::Text("l".to_owned()));
    real.until_shown("hello");
    real.press(Key::Escape);
    real.run(":wq", "made");
    real.run("echo saved-$(cat words)", "saved-hello");

    // A program that asks for the mouse gets the clicks.
    real.run(
        "printf '\\033[?1000h\\033[?1006h'; echo ready; cat -v",
        "\nready",
    );
    let key = format!("screen:{}", real.id);
    real.runtime.click(&key);
    real.until_shown("^[[<0;");
    real.runtime.key(KeyEvent {
        key: Key::Command('c'),
        mods: Mods {
            cmd: true,
            ctrl: true,
            ..Mods::default()
        },
    });
    real.run("printf '\\033[?1000l'; echo off", "\noff");
    real.end();
}

#[test]
fn a_terminal_is_still_there_after_the_server_was_away() {
    let mut real = Real::new();
    real.run("echo before-$((1+1))", "before-2");
    // Long enough for the server to have written what was printed.
    for _ in 0..100 {
        real.runtime.frame(FRAME);
        std::thread::sleep(Duration::from_millis(5));
    }
    let server = real.server.take().expect("a server");
    let port = server.port();
    real.tokio.block_on(server.kill());
    // Narrower while nobody is there.
    diff_beside(&mut real.runtime);
    for _ in 0..100 {
        real.runtime.frame(FRAME);
        std::thread::sleep(Duration::from_millis(5));
    }
    real.server = Some(real.tokio.block_on(Talia::start(&real.home, port)));
    let size = {
        let main = real.runtime.state.main().expect("main");
        main.terminal(&real.id).expect("a terminal").screen.size
    };
    // The new shell starts under what the old one printed.
    until(&mut real.runtime, "the new shell", |runtime| {
        let main = runtime.state.main().expect("main");
        main.view.shell.loaded
    });
    real.until_shown("before-2");
    let said = format!("after {} {}", size.rows, size.cols);
    let start = Instant::now();
    while !real.shown().contains(&said) {
        assert!(
            start.elapsed() < PATIENCE,
            "no {said:?} in:\n{}",
            real.shown()
        );
        enter(&mut real.runtime, "echo after $(stty size)");
        for _ in 0..100 {
            real.runtime.frame(FRAME);
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    real.end();
}

/// Where the pointer is on a cell of the grid, told from where the cursor is drawn.
fn cell_at(runtime: &Runtime<App>, col: u8, row: u8) -> (f32, f32) {
    let (x, y) = runtime.find("cursor").expect("a cursor");
    let main = runtime.state.main().expect("main");
    let screen = &main.terminal("term-1").expect("a terminal").screen;
    let cursor = screen.cursor.expect("a cursor");
    let wide = main.terminal.cell_width().expect("measured");
    let across = f32::from(col) - f32::from(u8::try_from(cursor.col).expect("near"));
    let down = f32::from(row) - f32::from(u8::try_from(cursor.row).expect("near"));
    (x + across * wide, y + down * 17.0)
}

/// Answers the last call of one method.
fn answer_last(runtime: &mut Runtime<App>, method: &str, value: Value) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let Server::Scripted(actions) = &main.server else {
            panic!("a scripted server");
        };
        let number = { actions.iter().rev() }
            .find_map(|action| match action {
                Action::Call { number, call } if call.method == method => Some(*number),
                _ => None,
            })
            .expect("such a call");
        let answer = Ok(value);
        main.heard(Event::Answered { number, answer });
    });
    settle(runtime);
}

fn press_at(runtime: &mut Runtime<App>, (x, y): (f32, f32)) {
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    settle(runtime);
}

#[test]
fn a_path_is_a_link_once_the_server_says_the_file_is_there() {
    let mut runtime = scene("terminal");
    answer(&mut runtime);
    runtime.update(|app, _| {
        let config = json!({"availableEditors": ["vscode"]});
        app.main_mut().expect("main").set_config(&config);
    });
    settle(&mut runtime);
    let path = cell_at(&runtime, 25, 4);
    runtime.pointer_move(path.0, path.1);
    settle(&mut runtime);
    let asked = calls(&runtime, "filesystem.getMetadata");
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0]["paths"], json!(["/work/lighthouse/src/lib.rs"]));
    assert!(runtime.find("link:4").is_none());

    let entries = json!({"entries": [{"kind": "file"}]});
    answer_last(&mut runtime, "filesystem.getMetadata", entries);
    assert!(runtime.find("link:4").is_some());
    press_at(&mut runtime, path);
    let opened = calls(&runtime, "shell.openInEditor");
    assert_eq!(opened.len(), 1);
    assert_eq!(opened[0]["cwd"], "/work/lighthouse/src/lib.rs");
    assert_eq!(opened[0]["editor"], "vscode");
    // Nothing is typed, and nothing is selected.
    assert_eq!(typed(&runtime), "");
    assert!(runtime.find("selected:4").is_none());

    // Elsewhere there is no link.
    let words = cell_at(&runtime, 1, 4);
    runtime.pointer_move(words.0, words.1);
    settle(&mut runtime);
    assert!(runtime.find("link:4").is_none());
}

#[test]
fn a_path_that_is_no_file_is_no_link_and_an_early_click_waits() {
    let mut runtime = scene("terminal");
    answer(&mut runtime);
    runtime.update(|app, _| {
        let config = json!({"availableEditors": ["vscode"]});
        app.main_mut().expect("main").set_config(&config);
    });
    settle(&mut runtime);
    let path = cell_at(&runtime, 25, 4);
    press_at(&mut runtime, path);
    assert!(calls(&runtime, "shell.openInEditor").is_empty());
    let entries = json!({"entries": [{"kind": "file"}]});
    answer_last(&mut runtime, "filesystem.getMetadata", entries);
    assert_eq!(calls(&runtime, "shell.openInEditor").len(), 1);

    // Off it, and back: it is asked again, and now the file is gone.
    let words = cell_at(&runtime, 1, 4);
    runtime.pointer_move(words.0, words.1);
    runtime.pointer_move(path.0, path.1);
    settle(&mut runtime);
    let entries = json!({"entries": [null]});
    answer_last(&mut runtime, "filesystem.getMetadata", entries);
    assert!(runtime.find("link:4").is_none());
    press_at(&mut runtime, path);
    assert_eq!(calls(&runtime, "shell.openInEditor").len(), 1);
}

#[test]
fn clear_sends_the_shells_own_key() {
    let mut runtime = scene("terminal");
    answer(&mut runtime);
    runtime.click(SCREEN);
    let ctrl = Mods {
        cmd: true,
        ctrl: true,
        ..Mods::default()
    };
    key(&mut runtime, Key::Command('l'), ctrl);
    let command = Mods {
        cmd: true,
        logo: true,
        ..Mods::default()
    };
    key(&mut runtime, Key::Command('k'), command);
    assert_eq!(typed(&runtime), "\x0c\x0c");
}

#[test]
fn a_terminal_closes_at_once_when_no_question_is_wanted() {
    let mut runtime = scene("terminal");
    answer(&mut runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.open_settings(talia_native::app::settings::Page::General);
    });
    settle(&mut runtime);
    runtime.update(|_, tx| tx.scroll_center("set-terminal-close-confirmation".to_owned()));
    settle(&mut runtime);
    runtime.click("set-terminal-close-confirmation");
    settle(&mut runtime);
    runtime.update(|app, _| app.main_mut().expect("main").close_settings());
    settle(&mut runtime);
    close(&mut runtime, "term-1");
    assert!(runtime.find("close-confirm").is_none());
    assert_eq!(calls(&runtime, "terminal.close").len(), 1);
}

/// The parts of the tab that is shown, and the one in use.
fn parts(runtime: &Runtime<App>) -> (Vec<String>, String) {
    let main = runtime.state.main().expect("main");
    let tab = main.held_terminal().expect("a terminal tab");
    (main.terminal_parts(tab), main.terminal_active(tab))
}

/// Which terminal the next letter goes to.
fn written_to(runtime: &mut Runtime<App>) -> String {
    key(runtime, Key::Text("a".to_owned()), Mods::default());
    let writes = calls(runtime, "terminal.write");
    let last = writes.last().expect("a write");
    last["terminalId"].as_str().expect("an id").to_owned()
}

/// Control with a letter, off a Mac.
fn control(runtime: &mut Runtime<App>, letter: char, shift: bool) {
    let mods = Mods {
        cmd: true,
        ctrl: !cfg!(target_os = "macos"),
        logo: cfg!(target_os = "macos"),
        shift,
        ..Mods::default()
    };
    key(runtime, Key::Command(letter), mods);
}

#[test]
fn a_split_terminal_has_up_to_four_parts_each_with_its_own_shell_and_keys() {
    let mut runtime = scene("terminal");
    answer(&mut runtime);
    runtime.click(SCREEN);
    settle(&mut runtime);
    // The keys of a split are the app's also while a shell has the keyboard.
    control(&mut runtime, 'd', false);
    answer(&mut runtime);
    let (two, active) = parts(&runtime);
    assert_eq!(two.len(), 2);
    assert_eq!(active, two[1]);
    assert_eq!(typed(&runtime), "");
    // Each shell is told its own width, about half of what the one had: the old one as a new
    // size, the new one as it is opened.
    let resized = calls(&runtime, "terminal.resize");
    let opened = calls(&runtime, "terminal.open");
    let cols = |call: &Value| call["cols"].as_u64().expect("columns");
    let (whole, half) = (&resized[0], resized.last().expect("a size"));
    let new = opened.last().expect("an open");
    assert_eq!(half["terminalId"], "term-1");
    assert_eq!(new["terminalId"], two[1].as_str());
    assert!(cols(half) <= cols(whole) / 2, "{resized:?}");
    assert!(cols(new) <= cols(whole) / 2, "{new}");
    assert_eq!(written_to(&mut runtime), two[1]);
    // A press in a part makes it the one in use, and its shell gets the keys.
    runtime.click(SCREEN);
    settle(&mut runtime);
    assert_eq!(parts(&runtime).1, "term-1");
    assert_eq!(written_to(&mut runtime), "term-1");
    for _ in 0..3 {
        control(&mut runtime, 'd', true);
        answer(&mut runtime);
    }
    let (four, active) = parts(&runtime);
    assert_eq!(four.len(), 4, "{four:?}");
    assert_eq!(active, four[3]);
    assert_eq!(calls(&runtime, "terminal.open").len(), 4);
    let main = runtime.state.main().expect("main");
    assert!(!main.can_split_terminal());
    assert_eq!(main.tab_pane().expect("a pane").tabs.len(), 1);
    // One under another now: their middles are in one column.
    let middles: Vec<f32> = four
        .iter()
        .map(|one| runtime.find(&format!("screen:{one}")).expect("a part").0)
        .collect();
    assert!(
        middles.windows(2).all(|two| two[0] == two[1]),
        "{middles:?}"
    );
}

#[test]
fn closing_a_part_leaves_the_others_and_closing_the_tab_asks_once_for_all() {
    let mut runtime = scene("terminal");
    answer(&mut runtime);
    runtime.click(SCREEN);
    settle(&mut runtime);
    control(&mut runtime, 'd', false);
    answer(&mut runtime);
    control(&mut runtime, 'd', false);
    answer(&mut runtime);
    let (three, _) = parts(&runtime);

    // The first, whose id the tab keeps.
    runtime.click(SCREEN);
    settle(&mut runtime);
    control(&mut runtime, 'w', false);
    runtime.click("close-confirm");
    settle(&mut runtime);
    answer(&mut runtime);
    let closed = calls(&runtime, "terminal.close");
    assert_eq!(closed.len(), 1);
    assert_eq!(closed[0]["terminalId"], "term-1");
    let (two, active) = parts(&runtime);
    assert_eq!(two, three[1..]);
    assert_eq!(active, two[0]);
    assert_eq!(written_to(&mut runtime), two[0]);
    // The id that went is not the tab's to give out again.
    control(&mut runtime, 'n', false);
    answer(&mut runtime);
    let opened = calls(&runtime, "terminal.open");
    assert_ne!(opened.last().expect("an open")["terminalId"], "term-1");
    let first = tab(&runtime, "term-1");
    runtime.click(&first);
    settle(&mut runtime);

    close(&mut runtime, "term-1");
    let main = runtime.state.main().expect("main");
    let (title, _) = main.closing_question().expect("the question");
    assert_eq!(title, "Close 2 terminals?");
    runtime.click("close-confirm");
    settle(&mut runtime);
    assert_eq!(calls(&runtime, "terminal.close").len(), 3);
    let main = runtime.state.main().expect("main");
    assert_eq!(main.tab_pane().expect("a pane").tabs.len(), 1);
}

#[test]
fn the_palette_splits_the_terminal_that_is_shown() {
    let mut runtime = scene("terminal");
    answer(&mut runtime);
    for (name, stacked) in [
        ("Split terminal", false),
        ("Split terminal vertically", true),
    ] {
        runtime.update(|app, _| app.main_mut().expect("main").open_palette(now()));
        settle(&mut runtime);
        let at = {
            let main = runtime.state.main().expect("main");
            let listed = main.palette_listed(runtime.state.appearance(), now());
            let mut rows = listed.groups.iter().flat_map(|group| &group.entries);
            rows.position(|entry| entry.name() == name)
        };
        let at = at.unwrap_or_else(|| panic!("no {name}"));
        // By the keys: a row may stand below what is shown.
        runtime.update(|app, _| app.main_mut().expect("main").palette_point(at));
        key(&mut runtime, Key::Enter, Mods::default());
        answer(&mut runtime);
        let (all, active) = parts(&runtime);
        assert_eq!(Some(&active), all.last());
        assert_eq!(written_to(&mut runtime), active);
        let main = runtime.state.main().expect("main");
        assert_eq!(main.terminal_stacked("term-1"), stacked);
    }
}

/// Terminals are numbered in each thread, so two panes can hold two of one number.
#[test]
fn each_pane_splits_and_types_into_its_own_threads_terminals() {
    let mut runtime = scene("beside-streaming");
    let main = runtime.state.main_mut().expect("main");
    let chats = main.panes();
    for pane in &chats {
        main.in_pane(*pane, Main::new_terminal);
    }
    settle(&mut runtime);
    answer(&mut runtime);
    let main = runtime.state.main().expect("main");
    let shown: Vec<_> = { main.panes().into_iter() }
        .filter_map(|pane| {
            main.with_pane(pane, |main| {
                main.held_terminal()?;
                Some((pane, main.thread_id()?.to_owned()))
            })?
        })
        .collect();
    assert_eq!(shown.len(), 2, "{shown:?}");
    for (pane, thread) in &shown {
        let main = runtime.state.main_mut().expect("main");
        main.focus_pane(*pane);
        settle(&mut runtime);
        // The key splits the terminals of the pane that has the keyboard, and no other's.
        let main = runtime.state.main_mut().expect("main");
        assert_eq!(main.terminal_parts("term-1"), ["term-1"], "{thread}");
        assert!(main.split_terminal(false).is_some(), "{thread}");
        settle(&mut runtime);
        answer(&mut runtime);
        assert_eq!(parts(&runtime).0.len(), 2);
        let opened = calls(&runtime, "terminal.open");
        assert_eq!(opened.last().expect("an open")["threadId"], thread.as_str());
    }
}

#[test]
fn a_web_link_opens_as_the_apps_other_links_do() {
    let mut runtime = scene("tools");
    runtime.update(|app, _| {
        terminal_scenes::open(app, false, "see https://example.com/notes\r\n$ ");
    });
    settle(&mut runtime);
    let link = cell_at(&runtime, 10, 0);
    runtime.pointer_move(link.0, link.1);
    settle(&mut runtime);
    press_at(&mut runtime, link);
    assert_eq!(runtime.take_url_requests(), ["https://example.com/notes"]);
}

#[test]
fn two_parts_are_two_shells_of_the_server_and_come_back_after_a_restart() {
    let mut real = Real::new();
    let first = real.id.clone();
    real.runtime.update(|app, _| {
        app.main_mut().expect("main").split_terminal(false);
    });
    until(&mut real.runtime, "the second part", |runtime| {
        parts(runtime).0.len() == 2
    });
    let second = parts(&real.runtime).0[1].clone();

    // Each shell gets what is typed into its own part, and nothing else.
    real.use_part(&second);
    real.run("echo who-${WHO:-right}", "who-right");
    real.use_part(&first);
    real.run("export WHO=left; echo who-$WHO", "who-left");
    assert!(!real.shown().contains("who-right"), "{}", real.shown());
    real.use_part(&second);
    real.run("echo still-${WHO:-unset}", "still-unset");
    assert!(!real.shown().contains("who-left"), "{}", real.shown());
    real.use_part(&first);

    // A part that the server has no shell for is left out of what comes back.
    let file = real.home.path().join("home");
    let file = Store::in_home(&file);
    let (server, mut split) = kept(&file);
    split.parts.push("term-9".to_owned());
    split.vertical = true;
    file.keep_terminal_splits(&server, &[split]).expect("kept");

    real.restart();
    until(&mut real.runtime, "the parts the server has", |runtime| {
        parts(runtime).0 == [first.clone(), second.clone()]
    });
    let main = real.runtime.state.main().expect("main");
    assert!(main.terminal_stacked(&first));
    assert_eq!(main.terminal_active(&first), first);
    // The same shells, not new ones.
    real.use_part(&first);
    real.run("echo again-$WHO", "again-left");
    real.use_part(&second);
    real.run("echo again-${WHO:-right}", "again-right");
    real.end();
}

/// Nothing moves here when the server's list comes, so nothing is measured a second time.
#[test]
fn split_shells_are_read_and_typed_into_right_after_a_restart() {
    let mut real = Real::new();
    let first = real.id.clone();
    real.run("export WHO=left; echo who-$WHO", "who-left");
    real.runtime.update(|app, _| {
        app.main_mut().expect("main").split_terminal(false);
    });
    until(&mut real.runtime, "the second part", |runtime| {
        parts(runtime).0.len() == 2
    });
    let second = parts(&real.runtime).0[1].clone();
    real.use_part(&second);
    real.run("export WHO=right; echo who-$WHO", "who-right");
    real.restart();
    for (part, who) in [(&first, "left"), (&second, "right")] {
        real.id.clone_from(part);
        real.until_shown(&format!("who-{who}"));
    }
    real.use_part(&first);
    real.run("echo again-$WHO", "again-left");
    real.use_part(&second);
    real.run("echo again-$WHO", "again-right");
    real.end();
}

/// The one split tab that the device keeps, and at which server.
fn kept(store: &Store) -> (String, Split) {
    let server = store.load().expect("a session").environment_id;
    let mut splits = store.terminal_splits(&server);
    assert_eq!(splits.len(), 1);
    (server, splits.remove(0))
}

#[test]
fn a_terminals_tab_says_what_its_shell_is_doing() {
    let mut runtime = scene("terminal");
    answer(&mut runtime);
    let thread = {
        let main = runtime.state.main().expect("main");
        main.thread_id().expect("a thread").to_owned()
    };
    let says = |runtime: &mut Runtime<App>, running: bool, exit: Value, status: &str| {
        runtime.update(|app, _| {
            app.main_mut()
                .expect("main")
                .hear_terminals(&json!({"type": "upsert", "terminal": {
                    "threadId": thread, "terminalId": "term-1", "label": "vim",
                    "hasRunningSubprocess": running, "lastCommandExitCode": exit,
                }}));
        });
        settle(runtime);
        let elements = runtime.elements();
        let tab = elements.iter().any(|one| {
            one.role == "tab"
                && one
                    .help
                    .as_deref()
                    .is_some_and(|words| words.ends_with(status))
        });
        assert!(tab, "{status}");
    };
    says(&mut runtime, true, Value::Null, "\nProcess running");
    says(&mut runtime, false, json!(1), "\nLast command failed");
    says(&mut runtime, false, json!(0), "\nIdle");
}

/// A terminal whose history is far longer than what is in sight.
fn long_history() -> Runtime<App> {
    long_history_in(scene("tools"))
}

fn long_history_in(mut runtime: Runtime<App>) -> Runtime<App> {
    let history: String = (1..=200)
        .map(|line| format!("line {line} of it\r\n"))
        .collect();
    runtime.update(|app, _| terminal_scenes::open(app, false, &history));
    settle(&mut runtime);
    answer(&mut runtime);
    runtime.click(SCREEN);
    settle(&mut runtime);
    runtime
}

fn above(runtime: &Runtime<App>) -> (usize, usize) {
    let main = runtime.state.main().expect("main");
    let screen = &main.terminal("term-1").expect("a terminal").screen;
    (screen.above, screen.history)
}

#[test]
fn control_c_copies_a_selection_only_off_a_mac() {
    let mut runtime = long_history();
    let from = point(&runtime, SCREEN, 0, 0, false);
    let to = point(&runtime, SCREEN, 3, 0, true);
    drag(&mut runtime, from, to);
    let ctrl = Mods {
        cmd: !cfg!(target_os = "macos"),
        ctrl: true,
        ..Mods::default()
    };
    let press = |runtime: &mut Runtime<App>| {
        key(runtime, Key::Command('c'), ctrl);
        runtime.take_copy_request().map(|write| write.to_string())
    };
    if cfg!(target_os = "macos") {
        assert_eq!(press(&mut runtime), None);
        assert_eq!(typed(&runtime), "\x03");
    } else {
        assert_eq!(press(&mut runtime).as_deref(), Some("line"));
        assert_eq!(typed(&runtime), "");
        // The selection is gone, so the next one is the program's.
        assert_eq!(press(&mut runtime), None);
        assert_eq!(typed(&runtime), "\x03");
    }
}

#[test]
fn the_keys_select_all_and_go_to_both_ends() {
    let mut runtime = long_history();
    let mac = cfg!(target_os = "macos");
    let jump = Mods {
        cmd: true,
        logo: mac,
        ctrl: !mac,
        shift: true,
        ..Mods::default()
    };
    key(&mut runtime, Key::Home, jump);
    let (up, history) = above(&runtime);
    assert_eq!(up, history);
    assert!(history > 100);
    key(&mut runtime, Key::End, jump);
    assert_eq!(above(&runtime).0, 0);
    command_letter(&mut runtime, 'a');
    let main = runtime.state.main().expect("main");
    let selected = main.terminal_selected("term-1").expect("all of it");
    assert!(selected.starts_with("line 1 of it\n"), "{selected}");
    assert_eq!(typed(&runtime), "");
}

#[test]
fn the_scrollbar_is_dragged_and_takes_keys() {
    let mut runtime = long_history();
    let bar = "scrollbar:term-1";
    let (x, y) = runtime.find(bar).expect("a scrollbar");
    let high = {
        let elements = runtime.elements();
        let one = elements.iter().find(|one| one.key.as_deref() == Some(bar));
        one.expect("the bar").rect[3]
    };
    // To the top of the track, then past its bottom.
    drag(&mut runtime, (x, y), (x, y - high));
    let (up, history) = above(&runtime);
    assert_eq!(up, history);
    let (x, y) = runtime.find(bar).expect("a scrollbar");
    drag(&mut runtime, (x, y - high / 2.0 + 2.0), (x, y + high));
    assert_eq!(above(&runtime).0, 0);
    assert_eq!(typed(&runtime), "");
}

#[cfg(target_os = "linux")]
#[test]
fn a_middle_click_pastes_the_terminals_selection() {
    let mut runtime = long_history();
    let from = point(&runtime, SCREEN, 0, 0, false);
    let to = point(&runtime, SCREEN, 3, 0, true);
    let (x, y) = point(&runtime, SCREEN, 8, 2, false);
    let middle = |runtime: &mut Runtime<App>| {
        runtime.button_down(x, y, PointerButton::Middle);
        runtime.button_up(x, y, PointerButton::Middle);
        settle(runtime);
    };
    // Nothing is selected: nothing is pasted.
    middle(&mut runtime);
    assert_eq!(typed(&runtime), "");
    drag(&mut runtime, from, to);
    middle(&mut runtime);
    assert_eq!(typed(&runtime), "line");
}

#[test]
fn concealed_words_do_not_go_into_the_message() {
    let mut runtime = scene("tools");
    let shown = "token: \x1b[8mnot-to-be-seen\x1b[28m end\r\n";
    runtime.update(|app, _| terminal_scenes::open(app, false, shown));
    settle(&mut runtime);
    answer(&mut runtime);
    let (x, y) = runtime.find(SCREEN).expect("the grid");
    for item in ["Select all", "Add to chat"] {
        runtime.secondary_down(x, y);
        runtime.secondary_up(x, y);
        settle(&mut runtime);
        runtime.click(&format!("terminal-menu-{item}"));
        settle(&mut runtime);
    }
    let main = runtime.state.main().expect("main");
    let records = main.context_records(&main.draft_words());
    let text = records[0]["text"].as_str().expect("the words");
    assert!(text.contains("token:") && text.contains("end"), "{text}");
    assert!(!text.contains("not-to-be-seen"), "{text}");
}

thread_local! {
    static CLOCK: Cell<i64> = const { Cell::new(NOW) };
}

const NOW: i64 = talia_native::scenes::NOW;

/// A terminal with the keyboard, on a clock the test moves.
fn timed() -> Runtime<App> {
    CLOCK.set(NOW);
    let mut runtime = long_history_in(scene_timed("tools", || CLOCK.get()));
    later(&mut runtime, 0);
    runtime
}

/// `millis` go by, and the app is woken.
fn later(runtime: &mut Runtime<App>, millis: i64) {
    CLOCK.set(CLOCK.get() + millis);
    runtime.update(|app, tx| {
        talia_native::app::poll(app, 0.0, tx);
    });
    settle(runtime);
}

#[test]
fn the_cursor_blinks_where_it_is_typed_into_and_stands_under_reduced_motion() {
    let mut runtime = timed();
    let drawn = |runtime: &Runtime<App>| runtime.find("cursor").is_some();
    assert!(drawn(&runtime));
    later(&mut runtime, 500);
    assert!(!drawn(&runtime));
    later(&mut runtime, 500);
    assert!(drawn(&runtime));
    later(&mut runtime, 500);
    assert!(!drawn(&runtime));

    runtime.set_system_reduced_motion(true);
    settle(&mut runtime);
    for _ in 0..3 {
        later(&mut runtime, 500);
        assert!(drawn(&runtime));
    }
}

#[test]
fn a_selection_held_past_an_edge_scrolls_on_until_it_is_let_go() {
    let mut runtime = timed();
    let (x, y) = point(&runtime, SCREEN, 3, 2, false);
    let top = y - 2.5 * 17.0 - 60.0;
    runtime.pointer_down(x, y);
    runtime.frame(FRAME);
    runtime.pointer_move(x, top);
    settle(&mut runtime);
    // The move itself scrolls nothing: time does, fifteen lines a tick this far out.
    assert_eq!(above(&runtime).0, 0);
    later(&mut runtime, 80);
    assert_eq!(above(&runtime).0, 15);
    later(&mut runtime, 80);
    assert_eq!(above(&runtime).0, 30);
    runtime.pointer_up(x, top);
    settle(&mut runtime);
    later(&mut runtime, 80);
    assert_eq!(above(&runtime).0, 30);
    let copied = copied(&mut runtime).expect("the selection");
    assert!(copied.lines().count() > 30, "{copied}");
}
