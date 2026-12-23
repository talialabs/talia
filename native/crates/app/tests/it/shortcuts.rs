//! Every default key, keys that were changed, and switching between recent threads.

use rune::{Key, KeyEvent, Mods, PhysicalKeyCode, Runtime};
use serde_json::{Value, json};
use talia_native::app::right::Surface;
use talia_native::app::{App, Main};

use crate::{scene, settle};

/// ⌘ on a Mac and Ctrl elsewhere, with a key.
fn command(key: Key) -> KeyEvent {
    let mac = cfg!(target_os = "macos");
    KeyEvent {
        key,
        mods: Mods {
            cmd: true,
            ctrl: !mac,
            logo: mac,
            ..Mods::default()
        },
    }
}

fn press(runtime: &mut Runtime<App>, event: KeyEvent) {
    runtime.key(event);
    settle(runtime);
}

fn main_of(runtime: &Runtime<App>) -> &Main {
    runtime.state.main().expect("the main screen")
}

fn open(runtime: &Runtime<App>) -> String {
    main_of(runtime).thread_id().expect("a thread").to_owned()
}

/// The server says these are the user's bindings.
fn bound(runtime: &mut Runtime<App>, rules: Value) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.set_config(&json!({ "keybindings": rules }));
    });
    settle(runtime);
}

fn rule(command: &str, key: &str, primary: bool) -> Value {
    json!({"command": command, "shortcut": {"key": key, "metaKey": false, "ctrlKey": false,
        "shiftKey": false, "altKey": false, "modKey": primary}})
}

#[test]
fn a_key_changed_on_the_server_is_the_apps_at_once() {
    let mut runtime = scene("tools");
    let hidden = |runtime: &Runtime<App>| main_of(runtime).sidebar_hidden;
    press(&mut runtime, command(Key::Command('b')));
    assert!(hidden(&runtime));
    press(&mut runtime, command(Key::Command('b')));
    assert!(!hidden(&runtime));
    bound(
        &mut runtime,
        json!([
            rule("sidebar.toggle", "e", true),
            rule("diff.toggle", "f6", false)
        ]),
    );
    press(&mut runtime, command(Key::Command('b')));
    assert!(!hidden(&runtime), "the old key is free");
    press(&mut runtime, command(Key::Command('e')));
    assert!(hidden(&runtime));
    press(&mut runtime, KeyEvent::from(Key::Function(6)));
    assert_eq!(main_of(&runtime).surface(), Some(&Surface::Diff));
}

#[test]
fn back_and_forward_go_through_the_threads_that_were_open() {
    let mut runtime = scene("tools");
    let first = open(&runtime);
    press(&mut runtime, command(Key::Command('2')));
    let second = open(&runtime);
    assert_ne!(first, second);
    press(&mut runtime, command(Key::Command('[')));
    assert_eq!(open(&runtime), first);
    press(&mut runtime, command(Key::Command(']')));
    assert_eq!(open(&runtime), second);
}

#[test]
fn a_shifted_bracket_is_known_by_where_it_sits_on_another_layout() {
    let mut runtime = scene("tools");
    let first = open(&runtime);
    let mut event = command(Key::Command('ъ'));
    event.mods.shift = true;
    // The Russian letter on the key of the right bracket.
    runtime.key_with(event, PhysicalKeyCode::BracketRight, Some('ъ'));
    settle(&mut runtime);
    assert_ne!(open(&runtime), first, "the next thread");
}
