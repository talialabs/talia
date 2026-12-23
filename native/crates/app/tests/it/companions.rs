//! Terminals as tabs below their thread: where they open, and that they go and come with it.

use rune::{Key, KeyEvent, Mods, Runtime};
use talia_native::app::App;
use talia_native::app::right::Surface;

use crate::window::main_of;
use crate::{scene, settle};

fn command(runtime: &mut Runtime<App>, letter: char) {
    let mods = Mods {
        cmd: true,
        ctrl: !cfg!(target_os = "macos"),
        logo: cfg!(target_os = "macos"),
        ..Mods::default()
    };
    let key = Key::Command(letter);
    runtime.key(KeyEvent { key, mods });
    settle(runtime);
}

fn open(runtime: &mut Runtime<App>, thread: &str) {
    runtime.update(|app, _| app.main_mut().expect("main").open_thread(thread));
    settle(runtime);
}

/// A terminal below the open thread, by its id.
fn terminal(runtime: &mut Runtime<App>) -> String {
    runtime.update(|app, _| app.main_mut().expect("main").new_terminal());
    settle(runtime);
    held(runtime).expect("a terminal")
}

fn held(runtime: &Runtime<App>) -> Option<String> {
    main_of(runtime).held_terminal().map(str::to_owned)
}

/// What each pane shows: a thread, and which of its terminals instead of the conversation.
fn shown(runtime: &Runtime<App>) -> Vec<(String, Option<String>)> {
    let main = main_of(runtime);
    let shows = |main: &talia_native::app::Main| {
        let thread = main.thread_id().unwrap_or_default().to_owned();
        (thread, main.held_terminal().map(str::to_owned))
    };
    let panes = main.panes().into_iter();
    panes
        .filter_map(|pane| main.with_pane(pane, shows))
        .collect()
}

/// The rectangle of what has this key.
fn rect(runtime: &Runtime<App>, key: &str) -> [f32; 4] {
    let elements = runtime.elements();
    let found = { elements.iter() }.find(|one| one.key.as_deref() == Some(key));
    found.unwrap_or_else(|| panic!("no {key}")).rect
}

#[test]
fn a_terminal_opens_below_its_thread_with_the_keyboard() {
    let mut runtime = scene("tools");
    let thread = main_of(&runtime).thread_id().expect("a thread").to_owned();
    command(&mut runtime, 'j');
    let id = held(&runtime).expect("a terminal");
    let below = Some(id.clone());
    assert_eq!(shown(&runtime), [(thread.clone(), None), (thread, below)]);
    // The conversation stays, with its field, above it.
    let [_, field, _, high] = rect(&runtime, "message");
    let [_, screen, _, _] = rect(&runtime, &format!("screen:{id}"));
    assert!(field + high <= screen, "{field} {high} {screen}");
    let elements = runtime.elements();
    let focused = elements
        .iter()
        .find(|one| one.focused)
        .expect("the keyboard");
    assert!(focused.path.contains(&id), "{}", focused.path);
}

#[test]
fn the_terminals_go_with_their_thread_and_come_back_with_it() {
    let mut runtime = scene("tools");
    let thread = main_of(&runtime).thread_id().expect("a thread").to_owned();
    let first = terminal(&mut runtime);
    let second = terminal(&mut runtime);
    assert_ne!(first, second);
    let before = shown(&runtime);
    assert_eq!(before.len(), 2);

    // A click in the list, while a terminal has the keyboard, is about the conversation.
    open(&mut runtime, "t2");
    assert_eq!(shown(&runtime), [("t2".to_owned(), None)]);
    open(&mut runtime, &thread);
    let after = shown(&runtime);
    assert_eq!(after.len(), 2);
    assert_eq!(after[0], (thread.clone(), None));
    assert_eq!(after[1].0, thread);
    let main = main_of(&runtime);
    assert_eq!(main.held_terminal(), None, "the conversation is worked for");
    let below = main.panes()[1];
    let count = main.with_pane(below, |main| {
        main.tab_pane().map_or(0, |pane| pane.tabs.len())
    });
    assert_eq!(count, Some(2));
}

#[test]
fn hidden_terminals_stand_behind_the_conversation() {
    let mut runtime = scene("tools");
    let id = terminal(&mut runtime);
    runtime.click("message");
    settle(&mut runtime);
    command(&mut runtime, 'j');
    let main = main_of(&runtime);
    assert_eq!(main.panes().len(), 1);
    assert_eq!(main.held_terminal(), None);
    assert_eq!(main.tab_pane().expect("tabs").tabs.len(), 2);
    command(&mut runtime, 'j');
    assert_eq!(main_of(&runtime).panes().len(), 2);
    assert_eq!(held(&runtime), Some(id));
}

#[test]
fn the_panel_of_the_thread_stays_beside_its_terminal() {
    let mut runtime = scene("tools");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.open_surface(Surface::Diff);
    });
    settle(&mut runtime);
    assert!(runtime.find("right-panel").is_some());
    let id = terminal(&mut runtime);
    assert!(runtime.find("right-panel").is_some());
    assert_eq!(main_of(&runtime).surface(), Some(&Surface::Diff));
    // The key of the changes is for the thread, whose field has the keyboard.
    command(&mut runtime, 'd');
    assert!(runtime.find("right-panel").is_none());
    command(&mut runtime, 'd');
    assert!(runtime.find("right-panel").is_some());
    // In the terminal the same key means something else (`terminal.split`).
    runtime.click(&format!("screen:{id}"));
    settle(&mut runtime);
    command(&mut runtime, 'd');
    assert!(runtime.find("right-panel").is_some());
}

#[test]
fn a_terminal_with_the_keyboard_leaves_the_app_its_keys() {
    let mut runtime = scene("tools");
    command(&mut runtime, 'j');
    let first = held(&runtime).expect("a terminal");
    let focused = |runtime: &Runtime<App>, id: &str| {
        let elements = runtime.elements();
        let focused = elements.iter().find(|one| one.focused);
        focused.is_some_and(|one| one.path.contains(id))
    };
    assert!(focused(&runtime, &first));
    // Also off a Mac, where Control with a letter is otherwise the shell's.
    command(&mut runtime, 'n');
    let second = held(&runtime).expect("another terminal");
    assert_ne!(first, second);
    assert!(focused(&runtime, &second));
    command(&mut runtime, 'j');
    assert_eq!(held(&runtime), None);
    assert_eq!(main_of(&runtime).panes().len(), 1);
}

#[test]
fn a_terminal_beside_another_thread_leaves_that_one_alone() {
    let mut runtime = scene("beside-streaming");
    let before = shown(&runtime);
    assert_eq!(before.len(), 2);
    let id = terminal(&mut runtime);
    let thread = main_of(&runtime).thread_id().expect("a thread").to_owned();
    let after = shown(&runtime);
    assert_eq!(after.len(), 3);
    assert!(before.iter().all(|one| after.contains(one)), "{after:?}");
    assert!(after.contains(&(thread, Some(id))));
    assert_eq!(main_of(&runtime).pane_columns().len(), 2);
}

/// As in the web app: only the tab that was closed goes.
#[test]
fn a_terminal_stays_when_the_tab_of_its_thread_is_closed() {
    let mut runtime = scene("tools");
    let thread = main_of(&runtime).thread_id().expect("a thread").to_owned();
    let id = terminal(&mut runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        let talk = main.panes()[0];
        let tab = main.with_pane(talk, |main| main.tab_pane()?.active.clone());
        main.close_tab(&tab.flatten().expect("the thread's tab"));
    });
    settle(&mut runtime);
    let alone = (thread.clone(), Some(id));
    assert_eq!(shown(&runtime), std::slice::from_ref(&alone));
    assert!(runtime.find("close-confirm").is_none());
    // A thread can be opened from there: it takes a tab, not the terminal's place.
    open(&mut runtime, "t2");
    let main = main_of(&runtime);
    assert_eq!(main.thread_id(), Some("t2"));
    assert_eq!(main.held_terminal(), None);
}
