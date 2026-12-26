//! The shortcuts, each with the event a real keyboard sends: with ⌘ or Ctrl a letter comes as a
//! command, not as text.

use std::cell::RefCell;
use std::rc::Rc;

use rune::{Env, Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use talia_native::app::right::Surface;
use talia_native::app::{App, Main, Server};
use talia_native::menu;
use talia_native::{SIZE, host_with, scenes};
use talia_native_client::send::Picture;
use talia_native_client::shortcuts::{self, Rule};
use talia_native_client::{Action, Session, Store};

use crate::{beside, scene, settle};

/// ⌘ on a Mac and Ctrl elsewhere, with a letter.
fn command(letter: char) -> KeyEvent {
    let mac = cfg!(target_os = "macos");
    KeyEvent {
        key: Key::Command(letter),
        mods: Mods {
            cmd: true,
            ctrl: !mac,
            logo: mac,
            ..Mods::default()
        },
    }
}

fn shift(mut event: KeyEvent) -> KeyEvent {
    event.mods.shift = true;
    event
}

fn alt(mut event: KeyEvent) -> KeyEvent {
    event.mods.alt = true;
    event
}

fn press(runtime: &mut Runtime<App>, event: KeyEvent) {
    runtime.key(event);
    settle(runtime);
}

fn main_of(runtime: &Runtime<App>) -> &Main {
    runtime.state.main().expect("the main screen")
}

/// The kinds of the commands that were sent, but for the word that a thread was looked at.
fn commands(runtime: &Runtime<App>) -> Vec<(String, String)> {
    let Server::Scripted(actions) = &main_of(runtime).server else {
        panic!("a scripted server");
    };
    let sent = actions.iter().filter_map(|action| match action {
        Action::Call { call, .. } => Some(&call.payload),
        _ => None,
    });
    let word = |payload: &Value, name: &str| payload[name].as_str().unwrap_or_default().to_owned();
    sent.map(|payload| (word(payload, "type"), word(payload, "threadId")))
        .filter(|(kind, _)| !kind.is_empty() && kind != "thread.visit")
        .collect()
}

#[test]
fn a_thread_is_begun_with_n_and_with_shift_o() {
    for key in [command('n'), shift(command('o'))] {
        let mut runtime = scene("tools");
        let open = main_of(&runtime).thread_id().map(str::to_owned);
        press(&mut runtime, key);
        crate::take_the_current(&mut runtime);
        assert!(main_of(&runtime).new_draft().is_some());
        assert_ne!(main_of(&runtime).thread_id().map(str::to_owned), open);
    }
}

#[test]
fn the_open_thread_is_settled_and_pinned() {
    for (letter, kind) in [('s', "thread.settle"), ('p', "thread.pin")] {
        let mut runtime = scene("tools");
        let open = main_of(&runtime).thread_id().expect("a thread").to_owned();
        press(&mut runtime, shift(command(letter)));
        assert_eq!(commands(&runtime), [(kind.to_owned(), open)]);
    }
}

#[test]
fn the_diff_is_opened_the_panel_hidden_and_the_tab_closed() {
    let mut runtime = scene("tools");
    press(&mut runtime, command('d'));
    assert_eq!(main_of(&runtime).surface(), Some(&Surface::Diff));
    assert!(!beside::shown(&runtime).is_empty());
    press(&mut runtime, alt(command('b')));
    assert!(beside::shown(&runtime).is_empty());
    press(&mut runtime, alt(command('b')));
    assert!(!beside::shown(&runtime).is_empty());
    press(&mut runtime, command('w'));
    assert!(beside::shown(&runtime).is_empty());
    assert_eq!(main_of(&runtime).surface(), None);
}

#[test]
fn a_terminal_is_opened_and_hidden() {
    for key in [command('j'), alt(command('t'))] {
        let mut runtime = scene("tools");
        press(&mut runtime, key.clone());
        let main = main_of(&runtime);
        let terminal = main.held_terminal().expect("a terminal").to_owned();
        assert_eq!(main.panes().len(), 2, "below its thread");
        assert!(beside::shown(&runtime).is_empty());
        // The terminal has the keyboard now: the app's key is pressed from outside it.
        runtime.update(|_, tx| tx.blur());
        press(&mut runtime, key.clone());
        assert_eq!(main_of(&runtime).held_terminal(), None);
        assert_eq!(main_of(&runtime).panes().len(), 1);
        // It comes back as it was.
        press(&mut runtime, key);
        assert_eq!(main_of(&runtime).held_terminal(), Some(terminal.as_str()));
        assert_eq!(main_of(&runtime).panes().len(), 2);
    }
}

#[test]
fn a_picture_is_pasted() {
    let mut runtime = scene("tools");
    runtime.state.clipboard = || Picture::new("shot.png", b"\x89PNG\r\n\x1a\n".to_vec());
    runtime.click("message");
    press(&mut runtime, command('v'));
    assert_eq!(main_of(&runtime).pictures().len(), 1);
}

/// A key without ⌘ or Ctrl: the keyboard gives its letter as text.
fn typed(letter: char) -> KeyEvent {
    KeyEvent::from(Key::Text(letter.to_string()))
}

#[test]
fn the_letters_of_the_launcher_open_what_they_stand_by() {
    for (letter, terminal) in [('t', true), ('d', false)] {
        let mut runtime = scene("tools");
        beside::new_tab(&mut runtime);
        assert!(runtime.find("open:d").is_some());
        press(&mut runtime, typed(letter));
        let main = main_of(&runtime);
        assert_eq!(main.held_terminal().is_some(), terminal);
        assert_eq!(main.surface() == Some(&Surface::Diff), !terminal);
        // It has taken the new tab's place.
        assert_eq!(main.panes().len(), 1);
        assert_eq!(main.tab_pane().expect("tabs").tabs.len(), 2);
        assert!(runtime.find("open:d").is_none());
    }
}

#[test]
fn the_launcher_has_two_columns_and_the_arrows_go_through_them() {
    let mut runtime = scene("tools");
    beside::new_tab(&mut runtime);
    let letters: Vec<char> = ('a'..='z')
        .filter(|letter| runtime.find(&format!("open:{letter}")).is_some())
        .collect();
    let at = |runtime: &Runtime<App>, letter: char| {
        let key = format!("/open:{letter}");
        let row = { runtime.elements().into_iter() }.find(|one| one.path.ends_with(&key));
        row.expect("a row").rect
    };
    let order: Vec<char> = "btfdplmas"
        .chars()
        .filter(|letter| letters.contains(letter))
        .collect();
    assert!(order.len() > 4, "{order:?}");
    for (nth, &letter) in order.iter().enumerate() {
        let (this, first) = (at(&runtime, letter), at(&runtime, order[0]));
        assert_eq!(this[0] > first[0] + 1.0, nth % 2 == 1, "{letter}");
        assert!((this[2] - first[2]).abs() < 1.0, "{letter}");
        let left = at(&runtime, order[nth - nth % 2]);
        assert!((this[1] - left[1]).abs() < 1.0, "{letter}");
    }
    let focused = |runtime: &Runtime<App>| {
        let row = { runtime.elements().into_iter() }.find(|one| one.focused);
        let path = row.expect("a row with the keyboard").path;
        path.rsplit('/').next().unwrap_or_default().to_owned()
    };
    let go = |runtime: &mut Runtime<App>, key: Key| {
        press(runtime, KeyEvent::from(key));
        focused(runtime)
    };
    let row = |nth: usize| format!("open:{}", order[nth]);
    // From the tab itself to its first row, and round to the last.
    assert_eq!(go(&mut runtime, Key::Down), row(0));
    // The pages stand under them.
    assert!(go(&mut runtime, Key::Up).starts_with("start-page:"));
    assert_eq!(go(&mut runtime, Key::Right), row(0));
    assert_eq!(go(&mut runtime, Key::Right), row(1));
    assert_eq!(go(&mut runtime, Key::Down), row(3));
    assert_eq!(go(&mut runtime, Key::Left), row(2));
    assert_eq!(go(&mut runtime, Key::Up), row(0));
    // Enter is the row's own. Without a browser to offer the terminal is the first.
    assert_eq!(focused(&runtime), "open:t");
    press(&mut runtime, KeyEvent::from(Key::Enter));
    assert!(main_of(&runtime).held_terminal().is_some());
}

#[test]
fn p_in_the_launcher_opens_the_threads_pull_request() {
    let mut runtime = scene("pull");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_diff();
    });
    settle(&mut runtime);
    beside::new_tab(&mut runtime);
    // It has a tab already, which is gone to; the new one closes.
    press(&mut runtime, typed('p'));
    assert!(runtime.find("new-tab-list").is_none());
    let surface = main_of(&runtime).surface().cloned();
    assert!(
        matches!(surface, Some(Surface::PullRequest { number: 12, .. })),
        "{surface:?}"
    );
}

#[test]
fn a_letter_typed_elsewhere_opens_nothing() {
    let mut runtime = scene("tools");
    press(&mut runtime, command('d'));
    beside::new_tab_in_panel(&mut runtime);
    runtime.click("message");
    press(&mut runtime, typed('t'));
    assert_eq!(main_of(&runtime).held_terminal(), None);
    assert!(runtime.find("new-tab-list").is_some());
    assert_eq!(&*main_of(&runtime).draft.text, "t");
}

#[test]
fn escape_puts_the_launcher_away() {
    let mut runtime = scene("tools");
    press(&mut runtime, command('d'));
    beside::new_tab(&mut runtime);
    assert!(runtime.find("open:d").is_some());
    press(&mut runtime, KeyEvent::from(Key::Escape));
    assert!(runtime.find("open:d").is_none());
    // It was a tab of the conversation's, which is seen again; the panel stays.
    assert_eq!(main_of(&runtime).surface(), None);
    assert!(runtime.find("message").is_some());
    assert_eq!(beside::shown(&runtime), ["diff"]);
}

fn pick(runtime: &mut Runtime<App>, title: &str) {
    let items = menu::items(true, false, shortcuts::defaults());
    let item = items.iter().find(|item| item.title() == title);
    let item = item.unwrap_or_else(|| panic!("no entry {title}"));
    runtime.update(|app, tx| assert!(item.invoke(app, tx), "{title} is off"));
    settle(runtime);
}

#[test]
fn every_entry_of_the_menu_bar_does_something() {
    for item in menu::items(true, false, shortcuts::defaults()) {
        // Backspace alone cannot be a menu's key: every field would lose it. ⌘W closes a tab.
        let keyless = ["Delete", "Close Window"].contains(&item.title());
        let keys = item.key_equivalent_shortcut();
        assert_eq!(keys.is_none(), keyless, "{}", item.title());
    }
    let mut runtime = scene("tools");

    pick(&mut runtime, "Settings…");
    assert!(main_of(&runtime).settings_page().is_some());
    let mut runtime = scene("tools");

    pick(&mut runtime, "Toggle Sidebar");
    assert!(main_of(&runtime).sidebar_hidden);
    pick(&mut runtime, "Toggle Sidebar");
    assert!(!main_of(&runtime).sidebar_hidden);

    pick(&mut runtime, "Toggle Diff");
    assert_eq!(main_of(&runtime).surface(), Some(&Surface::Diff));
    pick(&mut runtime, "Toggle Right Panel");
    assert!(beside::shown(&runtime).is_empty());
    pick(&mut runtime, "Toggle Right Panel");
    assert!(!beside::shown(&runtime).is_empty());
    pick(&mut runtime, "Toggle Terminal");
    assert!(main_of(&runtime).held_terminal().is_some());
    assert!(!beside::shown(&runtime).is_empty());
    pick(&mut runtime, "Toggle Terminal");
    assert_eq!(main_of(&runtime).held_terminal(), None);

    let open = main_of(&runtime).thread_id().map(str::to_owned);
    pick(&mut runtime, "New Thread");
    crate::take_the_current(&mut runtime);
    assert!(main_of(&runtime).new_draft().is_some());
    assert_ne!(main_of(&runtime).thread_id().map(str::to_owned), open);
}

#[test]
fn delete_in_the_menu_bar_takes_out_what_is_chosen_in_a_field_only() {
    let mut runtime = scene("tools");
    runtime.click("message");
    runtime.paste_content(rune::ClipboardContent::new("one two"));
    settle(&mut runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.draft.set_selection(3, 7);
    });
    pick(&mut runtime, "Delete");
    assert_eq!(main_of(&runtime).draft.text, "one");

    runtime.update(|_, tx| tx.blur());
    settle(&mut runtime);
    pick(&mut runtime, "Delete");
    assert_eq!(main_of(&runtime).draft.text, "one");
}

#[test]
fn paste_as_text_in_the_menu_bar_leaves_the_links_out() {
    let mut runtime = scene("tools");
    let board = rune::clipboard::memory();
    runtime.use_clipboard(&board);
    let html = r#"<p>see <a href="https://example.com/manual">the manual</a></p>"#;
    board.set_content(rune::ClipboardContent::new("see the manual").with_html(html));
    runtime.click("message");
    pick(&mut runtime, "Paste as Text");
    assert_eq!(main_of(&runtime).draft.text, "see the manual");

    // A field that has no such key of its own, and a side chat's.
    runtime.click("search");
    pick(&mut runtime, "Paste as Text");
    assert_eq!(main_of(&runtime).search.text, "see the manual");

    let mut runtime = scene("side-pictures");
    runtime.use_clipboard(&board);
    runtime.click("side-field-aside");
    pick(&mut runtime, "Paste as Text");
    let side = main_of(&runtime).side_chat("aside").expect("a side chat");
    assert!(
        side.field.text.ends_with("see the manual"),
        "{}",
        side.field.text
    );
}

/// The keys an entry of the menu bar shows under these rules.
fn shown(rules: &[Rule], title: &str) -> Option<String> {
    let items = menu::items(true, false, rules);
    let item = items.iter().find(|item| item.title() == title);
    let keys = item.expect("an entry").key_equivalent_shortcut();
    keys.map(|keys| keys.to_string())
}

#[test]
fn the_menu_bar_shows_the_users_keys() {
    let keys = |key: &str, alt: bool| {
        json!({"key": key, "metaKey": false, "ctrlKey": false, "shiftKey": false,
            "altKey": alt, "modKey": true})
    };
    let never = json!({"type": "identifier", "name": "false"});
    let rules = shortcuts::rules(&json!([
        {"command": "sidebar.toggle", "shortcut": keys("arrowup", true)},
        // Taken away, and its usual key given to another command.
        {"command": "diff.toggle", "shortcut": keys("d", false), "whenAst": never},
        {"command": "usage.open", "shortcut": keys("j", false)},
    ]));
    let same = |written: &str| {
        let keys: rune::Shortcut = written.parse().expect("keys");
        Some(keys.to_string())
    };
    assert_eq!(shown(&rules, "Toggle Sidebar"), same("mod+alt+up"));
    assert_eq!(shown(&rules, "Toggle Diff"), None);
    // ⌘J is another command's now: the terminal keeps its other key.
    assert_eq!(shown(&rules, "Toggle Terminal"), same("mod+alt+t"));
    assert_eq!(shown(&rules, "New Thread"), same("mod+n"));
}

#[test]
fn without_a_server_the_entries_of_the_menu_bar_are_off() {
    let folder = tempfile::tempdir().expect("a folder");
    let store = Store::new(folder.path().to_owned());
    let host = host_with(store.clone(), || scenes::NOW);
    let mut runtime = host.headless_runtime(SIZE, Env::new(false, 1.0));
    let told = Rc::new(RefCell::new(Vec::new()));
    let hears = told.clone();
    runtime.state.menu_bar = Some(Box::new(move |paired, _| hears.borrow_mut().push(paired)));
    // Only what is the window's own works then.
    let window = [
        "Actual Size",
        "Zoom In",
        "Zoom Out",
        "Toggle Full Screen",
        "Paste as Text",
        "Delete",
        "Close Window",
    ];
    for item in menu::items(false, false, shortcuts::defaults()) {
        let title = item.title();
        assert_eq!(item.is_enabled(), window.contains(&title), "{title}");
    }
    // A session that was kept: the app begins with its server, though it does not answer.
    store
        .save(&Session {
            origin: "http://127.0.0.1:1".to_owned(),
            environment_id: "env".to_owned(),
            label: "beacon".to_owned(),
            token: "none".into(),
        })
        .expect("kept");
    runtime.update(|app, _| app.resume());
    runtime.update(|app, _| app.add_machine());
    assert_eq!(*told.borrow(), [true, false]);
}
