//! Made-up data for pictures of a terminal.

use rune::PointerPress;
use serde_json::json;
use talia_native_client::{Action, Event, News};

use crate::app::right::Surface;
use crate::app::{App, Main, Server};
use crate::scenes;

/// What a shell has printed: a prompt, a listing in colours, a test run.
const PRINTED: &str = concat!(
    "\x1b[32mkeeper@lighthouse\x1b[0m:\x1b[34m~/beacon\x1b[0m$ ls\r\n",
    "\x1b[34;1mdocs\x1b[0m  \x1b[34;1msrc\x1b[0m  \x1b[32;1mlight.sh\x1b[0m  Cargo.toml  README.md\r\n",
    "\x1b[32mkeeper@lighthouse\x1b[0m:\x1b[34m~/beacon\x1b[0m$ cargo test\r\n",
    "\x1b[1m\x1b[32m   Compiling\x1b[0m beacon v0.1.0\r\n",
    "\x1b[1m\x1b[32m     Running\x1b[0m unittests src/lib.rs\r\n",
    "\r\nrunning 3 tests\r\n",
    "test signal::starts_at_once ... \x1b[32mok\x1b[0m\r\n",
    "test signal::keeps_the_beat ... \x1b[32mok\x1b[0m\r\n",
    "test signal::stops_at_dawn ... \x1b[31mFAILED\x1b[0m\r\n",
    "\r\n\x1b[7m 256 \x1b[0m \x1b[38;5;208morange\x1b[0m \x1b[48;2;40;80;120m\x1b[97m blue \x1b[0m ",
    "\x1b[4munderlined\x1b[0m \x1b[2mdim\x1b[0m\r\n",
    "\x1b[32mkeeper@lighthouse\x1b[0m:\x1b[34m~/beacon\x1b[0m$ ",
);

/// The number of the last call, and of the last stream.
fn last(main: &Main, stream: bool) -> Option<u64> {
    let Server::Scripted(actions) = &main.server else {
        return None;
    };
    actions.iter().rev().find_map(|action| match action {
        Action::Call { number, .. } if !stream => Some(*number),
        Action::Follow { number, .. } if stream => Some(*number),
        _ => None,
    })
}

/// A thread with a terminal below it, its shell having printed `history`.
pub fn open(app: &mut App, dark: bool, history: &str) {
    scenes::tools(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.hear_terminals(&json!({"type": "snapshot", "terminals": []}));
    main.open_surface(Surface::Terminal("term-1".to_owned()));
    shell(main, "term-1", history);
}

/// The server answers for a shell and tells what it has printed.
pub(crate) fn shell(main: &mut Main, terminal: &str, history: &str) {
    main.terminal_measured(terminal, 60, 30);
    if let Some(number) = last(main, false) {
        let answer = Ok(json!({}));
        main.heard(Event::Answered { number, answer });
    }
    if let Some(number) = last(main, true) {
        let news = News::Values(vec![json!({"type": "snapshot", "snapshot": {
            "history": history, "status": "running",
        }})]);
        main.heard(Event::Streamed { number, news });
    }
}

pub fn terminal(app: &mut App, dark: bool) {
    open(app, dark, PRINTED);
}

/// The question before its shell is ended.
pub fn closing(app: &mut App, dark: bool) {
    terminal(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.close_terminal("term-1");
}

/// The search, at the newest of its matches.
pub fn find(app: &mut App, dark: bool) {
    terminal(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.open_terminal_find("term-1");
    if let Some(query) = main.terminal_query("term-1") {
        query.insert("signal");
    }
    main.terminal_find_changed("term-1");
}

/// The pointer over a path that the server has found.
pub fn link(app: &mut App, dark: bool) {
    terminal(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.terminal_point("term-1", 25, 4);
    if let Some(number) = last(main, false) {
        let answer = Ok(json!({"entries": [{"kind": "file"}]}));
        main.heard(Event::Answered { number, answer });
    }
}

/// The menu of a right click, with every line selected.
pub fn menu(app: &mut App, dark: bool) {
    terminal(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.terminal_select_all("term-1");
    main.open_terminal_menu("term-1", PointerPress { x: 960.0, y: 200.0 });
}

/// "Add to chat": the selection as a chip in the message field.
pub fn chat(app: &mut App, dark: bool) {
    terminal(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.terminal_select_all("term-1");
    main.terminal_add_to_chat("term-1");
}

/// Two parts beside each other, or one under the other, the first with its letters selected.
pub fn split(app: &mut App, dark: bool, stacked: bool) {
    terminal(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.terminal_select_all("term-1");
    if let Some(new) = main.split_terminal(stacked) {
        shell(
            main,
            &new,
            "keeper@lighthouse:~/beacon$ tail -f beacon.log\r\nlit\r\n",
        );
    }
    // A picture is of the first frame: the grids have the size of their part before it.
    let (cols, rows) = if stacked { (136, 6) } else { (66, 13) };
    for part in main.terminal_parts("term-1") {
        main.terminal_measured(&part, cols, rows);
    }
}
