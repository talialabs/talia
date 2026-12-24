//! What lies open over a running turn without being a list, a menu or a dialog (those are in
//! `escape.rs`, in every scene): Escape closes it and nothing else, wherever the keyboard is, and
//! the turn goes on. In the web app each of them hears Escape before `thread.stop` does.

use rune::{Key, KeyEvent, Runtime};
use talia_native::app::App;

use crate::escape::run_a_turn;
use crate::navigate::command;
use crate::window::{main_of, stops_of};
use crate::{FRAME, scene, settle};

struct Open {
    scene: &'static str,
    /// Opens it, where the scene does not show it open.
    opener: fn(&mut Runtime<App>),
    /// The key of what is open.
    shown: &'static str,
}

fn click(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    runtime.click(key);
    settle(runtime);
}

fn find(runtime: &mut Runtime<App>) {
    runtime.key(command('f'));
    settle(runtime);
}

/// The control with this name.
fn named(runtime: &mut Runtime<App>, name: &str) {
    let mut all = runtime.elements().into_iter();
    let found = all.find(|one| one.accessible_name.as_deref() == Some(name));
    let path = found.unwrap_or_else(|| panic!("no {name}")).path;
    runtime.click(&path);
    settle(runtime);
}

const OPEN: [Open; 6] = [
    Open {
        scene: "subagent-beside",
        opener: |runtime| click(runtime, "more"),
        shown: "option:cancel",
    },
    Open {
        scene: "lineage",
        opener: |runtime| click(runtime, "lineage-actions"),
        shown: "disconnect-session",
    },
    Open {
        scene: "turns",
        opener: find,
        shown: "thread-find",
    },
    Open {
        scene: "cite",
        opener: |runtime| {
            runtime.update(|_, tx| tx.select_all_text("text:source"));
            for _ in 0..3 {
                runtime.frame(FRAME);
            }
            settle(runtime);
        },
        shown: "cite-toolbar",
    },
    Open {
        scene: "pasted-keys",
        opener: |runtime| {
            // With words in the field Escape stops no turn from there (`composerEmpty`).
            runtime.update(|app, _| {
                let main = app.main_mut().expect("a screen");
                main.draft.replace_text("");
            });
            settle(runtime);
            click(runtime, "key-1");
        },
        shown: "card-1",
    },
    Open {
        scene: "mcp-app-side",
        opener: |runtime| named(runtime, "Delete side chat"),
        shown: "side-delete-question",
    },
];

#[derive(Clone, Copy, Debug)]
enum Keyboard {
    WhereItIs,
    MessageField,
    Nowhere,
}

fn stops(runtime: &Runtime<App>) -> usize {
    let thread = main_of(runtime).thread_id().expect("a thread").to_owned();
    stops_of(runtime, &thread).len()
}

fn options(runtime: &Runtime<App>) -> Vec<String> {
    let all = runtime.elements().into_iter().filter(|one| !one.exiting);
    let keys = all.filter_map(|one| one.key.map(|key| key.to_string()));
    keys.filter(|key| key.starts_with("option:")).collect()
}

#[test]
fn escape_closes_whatever_small_thing_is_open_and_the_turn_goes_on() {
    let mut wrong = Vec::new();
    for Open {
        scene: name,
        opener,
        shown,
    } in OPEN
    {
        for keyboard in [
            Keyboard::WhereItIs,
            Keyboard::MessageField,
            Keyboard::Nowhere,
        ] {
            let mut runtime = scene(name);
            assert!(run_a_turn(&mut runtime), "{name}: no turn");
            opener(&mut runtime);
            let open = |runtime: &Runtime<App>| match shown {
                "option:cancel" => !options(runtime).is_empty(),
                key => {
                    let mut all = runtime.elements().into_iter();
                    all.any(|one| !one.exiting && one.key.as_deref() == Some(key))
                }
            };
            assert!(open(&runtime), "{name}: {shown} is not open");
            match keyboard {
                Keyboard::WhereItIs => {}
                Keyboard::MessageField => runtime.update(|_, tx| tx.focus("message", true)),
                Keyboard::Nowhere => runtime.update(|_, tx| tx.blur()),
            }
            settle(&mut runtime);
            if shown == "cite-toolbar" && !open(&runtime) {
                // The field takes the selection with the keyboard, and the buttons go with it.
                assert!(matches!(keyboard, Keyboard::MessageField));
                continue;
            }
            assert!(
                open(&runtime),
                "{name}: {shown} closes by itself, {keyboard:?}"
            );
            let before = stops(&runtime);
            runtime.key(KeyEvent::from(Key::Escape));
            settle(&mut runtime);
            if stops(&runtime) != before {
                wrong.push(format!(
                    "{name}: {shown}, {keyboard:?}: the turn is stopped"
                ));
            }
            if open(&runtime) {
                wrong.push(format!("{name}: {shown}, {keyboard:?}: it stays open"));
            }
            // With nothing open the next one stops the turn.
            runtime.update(|_, tx| tx.focus("message", true));
            settle(&mut runtime);
            runtime.key(KeyEvent::from(Key::Escape));
            settle(&mut runtime);
            if stops(&runtime) != before + 1 {
                wrong.push(format!(
                    "{name}: {shown}, {keyboard:?}: the next Escape stops nothing"
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
