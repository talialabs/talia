//! The keys for threads: next, previous, by number; the arrows in the search.

use rune::{Env, Key, KeyEvent, Mods, Runtime};
use serde_json::json;
use talia_native::app::App;
use talia_native::app::settings::Page;
use talia_native::{SIZE, host_with, scenes};
use talia_native_client::shell::Section;
use talia_native_client::{Machine, Store};
use talia_native_testing::{Home, Server};

use crate::server::{now, until};
use crate::window::main_of;
use crate::{FRAME, enter, scene, settle};

/// ⌘ on macOS, Control elsewhere, as the window system reports it.
pub(crate) fn primary() -> Mods {
    Mods {
        cmd: true,
        ctrl: !cfg!(target_os = "macos"),
        logo: cfg!(target_os = "macos"),
        ..Mods::default()
    }
}

fn press(runtime: &mut Runtime<App>, key: Key, mods: Mods) {
    runtime.key(KeyEvent { key, mods });
    settle(runtime);
}

pub(crate) fn letter(runtime: &mut Runtime<App>, letter: char) {
    press(runtime, Key::Command(letter), primary());
}

pub(crate) fn step(runtime: &mut Runtime<App>, back: bool) {
    let mods = Mods {
        shift: true,
        ..primary()
    };
    press(runtime, Key::Command(if back { '{' } else { '}' }), mods);
}

fn open(runtime: &Runtime<App>) -> &str {
    main_of(runtime).thread_id().expect("an open thread")
}

fn focused(runtime: &Runtime<App>) -> String {
    let elements = runtime.elements();
    let focused = elements.iter().find(|element| element.focused);
    focused
        .map(|element| element.path.clone())
        .unwrap_or_default()
}

#[test]
fn next_and_previous_go_down_and_up_the_sidebar_from_the_message_field_too() {
    let mut runtime = scene("tools");
    let order = main_of(&runtime).listed_order();
    assert!(order.len() > 3, "{order:?}");
    let at = order
        .iter()
        .position(|id| id == open(&runtime))
        .expect("listed");
    runtime.click("message");
    step(&mut runtime, false);
    assert_eq!(open(&runtime), order[(at + 1) % order.len()]);
    step(&mut runtime, true);
    assert_eq!(open(&runtime), order[at]);
    // Control and Tab do the same.
    let control = Mods {
        ctrl: true,
        cmd: !cfg!(target_os = "macos"),
        ..Mods::default()
    };
    press(&mut runtime, Key::Tab, control);
    assert_eq!(open(&runtime), order[(at + 1) % order.len()]);
    press(
        &mut runtime,
        Key::Tab,
        Mods {
            shift: true,
            ..control
        },
    );
    assert_eq!(open(&runtime), order[at]);
    // Nothing of this is typed, and the message field has the keyboard.
    assert_eq!(&*main_of(&runtime).draft.text, "");
    assert!(
        focused(&runtime).contains("/message/"),
        "{}",
        focused(&runtime)
    );
}

#[test]
fn a_number_opens_the_thread_in_that_place_and_a_folded_shelf_is_not_counted() {
    let mut runtime = scene("tools");
    let order = main_of(&runtime).listed_order();
    letter(&mut runtime, '3');
    assert_eq!(open(&runtime), order[2]);
    letter(&mut runtime, '1');
    assert_eq!(open(&runtime), order[0]);
    // The settled threads are folded away, until their shelf is opened.
    assert!(!order.iter().any(|id| id == "t7"), "{order:?}");
    runtime.click("Settled");
    settle(&mut runtime);
    let opened = main_of(&runtime).listed_order();
    assert!(opened.len() > order.len() && opened.iter().any(|id| id == "t7"));
    // There is no tenth place, and a number past the end does nothing.
    let before = open(&runtime).to_owned();
    letter(&mut runtime, '9');
    if opened.len() < 9 {
        assert_eq!(open(&runtime), before);
    }
}

/// The result of the search that Return opens.
fn found(runtime: &Runtime<App>) -> Option<String> {
    runtime.state.found_result(main_of(runtime))
}

#[test]
fn the_arrows_choose_a_result_of_the_search() {
    let mut runtime = scene("tools");
    runtime.click("search");
    settle(&mut runtime);
    assert!(
        focused(&runtime).contains("search"),
        "{}",
        focused(&runtime)
    );
    for letter in "harbour".chars() {
        press(&mut runtime, Key::Text(letter.to_string()), Mods::default());
    }
    let first = found(&runtime).expect("a result");
    press(&mut runtime, Key::Down, Mods::default());
    let second = found(&runtime).expect("a result");
    assert_ne!(first, second);
    press(&mut runtime, Key::Up, Mods::default());
    assert_eq!(found(&runtime), Some(first));
    press(&mut runtime, Key::Down, Mods::default());
    press(&mut runtime, Key::Enter, Mods::default());
    assert_eq!(open(&runtime), second);
    // The search stays, as in the web app.
    assert_eq!(&*main_of(&runtime).search.text, "harbour");
    assert!(
        focused(&runtime).contains("/message/"),
        "{}",
        focused(&runtime)
    );
    // Escape empties the search, and the next one leaves it.
    runtime.click("search");
    settle(&mut runtime);
    press(&mut runtime, Key::Text("h".into()), Mods::default());
    press(&mut runtime, Key::Escape, Mods::default());
    assert_eq!(&*main_of(&runtime).search.text, "");
    assert!(
        focused(&runtime).contains("search"),
        "{}",
        focused(&runtime)
    );
    press(&mut runtime, Key::Escape, Mods::default());
    assert!(
        focused(&runtime).contains("/message/"),
        "{}",
        focused(&runtime)
    );
}

#[test]
fn the_keys_are_left_alone_while_the_settings_are_in_front() {
    let mut runtime = scene("tools");
    let before = open(&runtime).to_owned();
    runtime
        .state
        .main_mut()
        .expect("main")
        .open_settings(Page::Appearance);
    settle(&mut runtime);
    letter(&mut runtime, '3');
    step(&mut runtime, false);
    letter(&mut runtime, 'n');
    assert_eq!(open(&runtime), before);
}

#[test]
fn the_users_own_keys_from_the_server_are_honoured() {
    let mut runtime = scene("tools");
    let order = main_of(&runtime).listed_order();
    let main = runtime.state.main_mut().expect("main");
    main.configured(&json!({"type": "snapshot", "config": {}}));
    main.configured(
        &json!({"type": "keybindingsUpdated", "payload": {"keybindings": [
            {"command": "thread.jump.1", "shortcut": {"key": "u", "modKey": true, "altKey": true}},
        ]}}),
    );
    letter(&mut runtime, '3');
    assert_eq!(open(&runtime), order[2]);
    press(
        &mut runtime,
        Key::Command('u'),
        Mods {
            alt: true,
            ..primary()
        },
    );
    assert_eq!(open(&runtime), order[0]);
    // Its default is gone with it.
    letter(&mut runtime, '3');
    letter(&mut runtime, '1');
    assert_eq!(open(&runtime), order[2]);
}

/// The keys are this computer's, whatever server the thread in front is of.
#[test]
fn a_binding_of_this_computer_holds_while_another_server_has_the_keyboard() {
    let mut runtime = scene("tools");
    runtime.update(|app, _| {
        app.put_aside_scripted("env-here");
        let (_, fill) = { scenes::ALL.iter() }
            .find(|(name, _)| *name == "tools")
            .expect("the scene");
        fill(app);
        app.name_scripted("env-far");
        let known = |id: &str, origin: &str| Machine {
            environment_id: id.to_owned(),
            label: id.to_owned(),
            origin: origin.to_owned(),
            current: id == "env-far",
        };
        app.machines.known = vec![
            known("env-far", "https://far.example.test"),
            known("env-here", "http://127.0.0.1:4000"),
        ];
        let here = app.scripted_aside("env-here").expect("this computer");
        here.set_config(
            &json!({"keybindings": [{"command": "appearance.cycle", "shortcut": {
            "key": "f9", "metaKey": false, "ctrlKey": false, "shiftKey": false,
            "altKey": false, "modKey": false}}]}),
        );
    });
    settle(&mut runtime);
    let before = (runtime.state.appearance(), runtime.state.black_chrome());
    press(&mut runtime, Key::Function(9), Mods::default());
    let after = (runtime.state.appearance(), runtime.state.black_chrome());
    assert_ne!(after, before, "the key bound on this computer");
}

#[test]
fn return_in_the_message_field_still_sends_after_a_jump() {
    let mut runtime = scene("tools");
    let order = main_of(&runtime).listed_order();
    letter(&mut runtime, '2');
    enter(&mut runtime, "Hello");
    settle(&mut runtime);
    assert_eq!(open(&runtime), order[1]);
    assert_eq!(&*main_of(&runtime).draft.text, "");
}

#[test]
fn a_key_written_in_the_servers_keybindings_file_works_in_the_window() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let keybindings = home.path().join("base/userdata/keybindings.json");
    let own = json!([{"key": "mod+alt+u", "command": "chat.new"}]);
    std::fs::write(keybindings, own.to_string()).expect("the file");
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the user's keys and the project", |runtime| {
        runtime.state.main().is_some_and(|main| {
            let bindings = &main.server_config().value()["keybindings"];
            let own = bindings.as_array().is_some_and(|rules| {
                rules
                    .iter()
                    .any(|rule| rule["command"] == "chat.new" && rule["shortcut"]["key"] == "u")
            });
            own && !main.view.shell.projects.is_empty()
        })
    });
    assert_eq!(main_of(&runtime).thread_id(), None);
    runtime.key(KeyEvent {
        key: Key::Command('u'),
        mods: Mods {
            alt: true,
            ..primary()
        },
    });
    until(&mut runtime, "a new thread", |runtime| {
        runtime
            .state
            .main()
            .is_some_and(|main| main.new_draft().is_some())
    });
    drop(runtime);
    tokio.block_on(async { drop(server) });
}

/// The drafts stand above the threads, with the Working section and without it: the number keys and
/// the next-thread key go there first, and a running thread is drawn in both.
#[test]
fn a_draft_is_first_in_both_forms_of_the_list() {
    for shelved in [true, false] {
        let mut runtime = scene("drafts");
        let main = runtime.state.main_mut().expect("main");
        main.keep_preference("sidebarWorkingShelfEnabled", json!(shelved));
        // Not one that runs: its section would be open for it.
        main.open_thread("t3");
        settle(&mut runtime);
        let order = main_of(&runtime).listed_order();
        let drafts: Vec<String> = { main_of(&runtime).listed_drafts().into_iter() }
            .map(|draft| draft.id)
            .collect();
        assert_eq!(drafts.len(), 2);
        assert_eq!(order[..2], drafts[..]);
        letter(&mut runtime, '1');
        assert_eq!(open(&runtime), drafts[0], "shelf {shelved}");
        step(&mut runtime, false);
        assert_eq!(open(&runtime), drafts[1]);
        step(&mut runtime, false);
        assert_eq!(open(&runtime), order[2]);
        // What the keys go through is what is drawn.
        let cards: Vec<String> = { runtime.elements().into_iter() }
            .filter(|one| one.path.ends_with("/card"))
            .map(|one| one.path.clone())
            .collect();
        let rows = &main_of(&runtime).view.shell.threads;
        let running = order.iter().find(|id| {
            let found = rows.iter().find(|row| &row.id == *id);
            found.is_some_and(|row| row.section == Section::Working)
        });
        assert_eq!(
            running.is_some(),
            !shelved,
            "a folded section is not listed"
        );
        for id in order[2..].iter().take(3).chain(running) {
            let drawn = format!("/{id}/card");
            let listed = cards.iter().any(|path| path.ends_with(&drawn));
            assert!(listed, "{id} in {cards:?}");
        }
    }
}

#[test]
fn held_modifiers_show_on_each_row_the_keys_that_open_it_after_a_moment() {
    let mut runtime = scene("tools");
    let hold = |runtime: &mut Runtime<App>, mods: Mods| {
        runtime.update(move |app, tx| app.hold_modifiers(mods, tx));
        settle(runtime);
    };
    let later = |runtime: &mut Runtime<App>, after: i64| {
        runtime.update(move |app, _| {
            let now = app.time();
            app.hints_due(now + after);
        });
        settle(runtime);
    };
    let shown = |runtime: &Runtime<App>| {
        let order = main_of(runtime).listed_order().into_iter();
        order
            .map(|id| runtime.state.row_hint("", &id))
            .collect::<Vec<_>>()
    };
    hold(&mut runtime, primary());
    later(&mut runtime, 100);
    assert!(shown(&runtime).iter().all(Option::is_none), "not so soon");
    later(&mut runtime, 200);
    let first = if cfg!(target_os = "macos") {
        "⌘1"
    } else {
        "Ctrl+1"
    };
    assert_eq!(shown(&runtime)[0].as_deref(), Some(first));
    let drawn = (runtime.elements().into_iter())
        .filter(|one| one.key.as_deref() == Some("jump-hint"))
        .count();
    assert!(drawn > 1, "{drawn}");
    // With Shift too they are other keys.
    let shifted = Mods {
        shift: true,
        ..primary()
    };
    hold(&mut runtime, shifted);
    assert!(shown(&runtime).iter().all(Option::is_none));
    hold(&mut runtime, primary());
    later(&mut runtime, 200);
    hold(&mut runtime, Mods::default());
    assert!(shown(&runtime).iter().all(Option::is_none), "let go");
    drop(runtime);

    // A draft's row stands first, and has the first keys.
    let mut runtime = scene("drafts");
    hold(&mut runtime, primary());
    later(&mut runtime, 200);
    let draft = main_of(&runtime).listed_drafts()[0].id.clone();
    assert_eq!(runtime.state.row_hint("", &draft).as_deref(), Some(first));
    let elements = runtime.elements();
    let keyed = |key: &str| {
        (elements
            .iter()
            .filter(|one| one.key.as_deref() == Some(key)))
        .map(|one| one.rect)
        .collect::<Vec<_>>()
    };
    let row = keyed(&format!("draft-{draft}"))[0];
    let within = |hint: &[f32; 4]| hint[1] >= row[1] && hint[1] + hint[3] <= row[1] + row[3];
    assert!(keyed("jump-hint").iter().any(within), "on the draft's row");
}
