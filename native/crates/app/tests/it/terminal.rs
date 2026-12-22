//! A terminal in the panel: what its keys send, the question before it is closed, and one shell of
//! the real server from the first letter to the last.

use std::time::{Duration, Instant};

use rune::{Env, Key, KeyEvent, Mods, Runtime};
use serde_json::Value;
use talia_native::app::right::Surface;
use talia_native::app::{App, Server};
use talia_native::{SIZE, host_with};
use talia_native_client::Store;
use talia_native_client::terminal::Color;
use talia_native_client::{Action, Event};
use talia_native_testing::{Home, PATIENCE, Server as Talia};

use crate::{FRAME, enter, scene, settle};

const SCREEN: &str = "screen:term-1";

/// The payloads of the calls of one method that the app has asked for.
fn calls(runtime: &Runtime<App>, method: &str) -> Vec<Value> {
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
fn answer(runtime: &mut Runtime<App>) {
    let numbers: Vec<u64> = {
        let main = runtime.state.main().expect("the main screen");
        let Server::Scripted(actions) = &main.server else {
            panic!("a scripted server");
        };
        { actions.iter() }
            .filter_map(|action| match action {
                Action::Call { number, .. } => Some(*number),
                _ => None,
            })
            .collect()
    };
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        for number in numbers {
            let answer = Ok(Value::Null);
            main.heard(Event::Answered { number, answer });
        }
    });
    settle(runtime);
}

fn key(runtime: &mut Runtime<App>, key: Key, mods: Mods) {
    runtime.key(KeyEvent { key, mods });
    settle(runtime);
}

/// The panel is as wide as it is, so the shell is told how many letters fit.
#[test]
fn the_view_tells_the_shell_its_size() {
    let mut runtime = scene("terminal");
    answer(&mut runtime);
    let sizes = calls(&runtime, "terminal.resize");
    let size = sizes.last().expect("the measured size");
    let cols = size["cols"].as_u64().expect("columns");
    let rows = size["rows"].as_u64().expect("rows");
    assert!((40..=90).contains(&cols), "{cols} columns");
    assert!((30..=60).contains(&rows), "{rows} rows");

    // A wider panel has more columns.
    runtime.update(|app, _| app.main_mut().expect("main").resize_panel(0.65));
    settle(&mut runtime);
    let wider = calls(&runtime, "terminal.resize");
    assert!(wider.last().expect("a size")["cols"].as_u64() > Some(cols));
}

#[test]
fn keys_go_to_the_shell_also_those_the_app_uses() {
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
    for letter in ['c', 'd', 'w', 'b', 'v'] {
        key(&mut runtime, Key::Command(letter), ctrl);
    }
    key(&mut runtime, Key::Tab, Mods::default());
    key(&mut runtime, Key::Escape, Mods::default());
    key(&mut runtime, Key::Up, Mods::default());
    key(&mut runtime, Key::Text("é".to_owned()), Mods::default());
    key(&mut runtime, Key::Enter, Mods::default());
    assert_eq!(typed(&runtime), "\x03\x04\x17\x02\x16\t\x1b\x1b[Aé\r");
    let main = runtime.state.main().expect("main");
    assert_eq!(
        main.surface(),
        Some(&Surface::Terminal("term-1".to_owned()))
    );

    // With ⌘ it is the app's: ⌘W asks to close the tab.
    let command = Mods {
        cmd: true,
        logo: true,
        ..Mods::default()
    };
    key(&mut runtime, Key::Command('w'), command);
    assert!(runtime.find("close-confirm").is_some());
}

#[test]
fn a_terminal_is_closed_only_after_the_question() {
    let mut runtime = scene("terminal");
    answer(&mut runtime);
    runtime.click("tab:terminal:term-1/close");
    settle(&mut runtime);
    assert!(calls(&runtime, "terminal.close").is_empty());
    runtime.click("close-cancel");
    settle(&mut runtime);
    assert!(runtime.find("close-confirm").is_none());
    assert!(runtime.find(SCREEN).is_some());

    runtime.click("tab:terminal:term-1/close");
    settle(&mut runtime);
    runtime.click("close-confirm");
    settle(&mut runtime);
    let closed = calls(&runtime, "terminal.close");
    assert_eq!(closed.len(), 1);
    assert_eq!(closed[0]["terminalId"], "term-1");
    assert_eq!(closed[0]["deleteHistory"], true);
    assert!(runtime.find("right-panel").is_none());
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
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_shell_of_the_server_is_typed_into_resized_interrupted_and_closed() {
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

    // The panel's list opens a terminal, which has the keyboard at once.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.open_surface(Surface::Diff);
        main.right.adding = true;
    });
    until(&mut runtime, "the list", |runtime| {
        runtime.find("open:terminal:").is_some()
    });
    runtime.click("open:terminal:");
    let tab = |runtime: &Runtime<App>| {
        let main = runtime.state.main()?;
        match main.surface()? {
            Surface::Terminal(id) => Some(id.clone()),
            _ => None,
        }
    };
    let id = tab(&runtime).expect("a terminal's tab");
    assert!(id.starts_with("term-1"), "{id}");
    // The id has a random end until the server's list is there.
    let screen_of = |runtime: &Runtime<App>| {
        let main = runtime.state.main()?;
        main.terminal(&id).map(|term| term.screen.text())
    };
    until(&mut runtime, "a prompt", |runtime| {
        screen_of(runtime).is_some_and(|text| !text.trim().is_empty())
    });
    let shown = |runtime: &Runtime<App>| screen_of(runtime).unwrap_or_default();
    let until_shown = |runtime: &mut Runtime<App>, wanted: &str| {
        let start = Instant::now();
        while !shown(runtime).contains(wanted) {
            assert!(
                start.elapsed() < PATIENCE,
                "no {wanted} in:\n{}\ndraft: {:?}\nwrites: {:?} {:?}",
                shown(runtime),
                runtime.state.main().map(|main| main.draft.text.to_string()),
                runtime.state.main().and_then(|main| main.notice.clone()),
                runtime
                    .elements()
                    .iter()
                    .filter(|one| one.focused)
                    .map(|one| one.key.clone())
                    .collect::<Vec<_>>()
            );
            runtime.frame(FRAME);
            std::thread::sleep(Duration::from_millis(5));
        }
    };

    // Output, Enter and colours.
    enter(
        &mut runtime,
        "printf 'sum-%s \\033[31mred\\033[0m\\n' $((6*7))",
    );
    until_shown(&mut runtime, "sum-42 red");
    let red = {
        let main = runtime.state.main().expect("main");
        let screen = &main.terminal(&id).expect("a terminal").screen;
        let mut runs = screen.rows.iter().flat_map(|row| &row.runs);
        runs.any(|run| run.text == "red" && run.fg == Color::Indexed(1))
    };
    assert!(red, "{}", shown(&runtime));

    // Ctrl+C ends what runs.
    enter(&mut runtime, "echo go; sleep 600");
    until_shown(&mut runtime, "\ngo");
    let ctrl = Mods {
        cmd: true,
        ctrl: true,
        ..Mods::default()
    };
    runtime.key(KeyEvent {
        key: Key::Command('c'),
        mods: ctrl,
    });
    enter(&mut runtime, "echo back-$((1+1))");
    until_shown(&mut runtime, "back-2");

    // The shell knows the size of what is drawn, also after the panel is dragged.
    let told = |runtime: &mut Runtime<App>, mark: &str| {
        let main = runtime.state.main().expect("main");
        let size = main.terminal(&id).expect("a terminal").screen.size;
        enter(runtime, &format!("echo {mark} $(stty size)"));
        until_shown(runtime, &format!("{mark} {} {}", size.rows, size.cols));
        size.cols
    };
    let narrow = told(&mut runtime, "first");
    runtime.update(|app, _| app.main_mut().expect("main").resize_panel(0.7));
    runtime.frame(FRAME);
    runtime.frame(FRAME);
    let wide = told(&mut runtime, "second");
    assert!(wide > narrow, "{wide} after {narrow}");

    // Closing asks, and ends the shell.
    runtime.click(&format!("tab:terminal:{id}/close"));
    until(&mut runtime, "the question", |runtime| {
        runtime.find("close-confirm").is_some()
    });
    runtime.click("close-confirm");
    until(&mut runtime, "the tab to go", |runtime| {
        tab(runtime).is_none()
    });
    drop(runtime);
    tokio.block_on(server.kill());
}
