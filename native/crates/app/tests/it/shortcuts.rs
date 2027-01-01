//! Every default key, keys that were changed, and switching between recent threads.

use rune::{Key, KeyEvent, Mods, PhysicalInput, PhysicalKeyCode, Runtime, clipboard};
use serde_json::{Value, json};
use std::sync::Arc;
use talia_native::app::notices::Notice;
use talia_native::app::right::Surface;
use talia_native::app::settings::Page;
use talia_native::app::usage::Metric;
use talia_native::app::{App, Main, Server};
use talia_native::field::Menu;
use talia_native_client::shortcuts::When;
use talia_native_client::shortcuts::when::{Change, changed};
use talia_native_client::{Action, Event, Refusal};
use talia_native_testing::Home;

use crate::server::until;
use crate::threads::on_a_real_server;
use crate::{scene, settle};

const READ_COMMANDS: &str = "workspace.layoutCommands";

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

/// The web app's `navigation.back` and `navigation.forward`, which the server still sends.
#[test]
fn back_and_forward_have_no_keys() {
    let mut runtime = scene("tools");
    bound(
        &mut runtime,
        json!([
            rule("navigation.back", "[", true),
            rule("navigation.forward", "]", true)
        ]),
    );
    press(&mut runtime, command(Key::Command('2')));
    let second = open(&runtime);
    for key in ['[', ']'] {
        press(&mut runtime, command(Key::Command(key)));
        assert_eq!(open(&runtime), second, "{key}");
    }
    runtime.click("open-usage");
    settle(&mut runtime);
    press(&mut runtime, command(Key::Command('[')));
    assert!(runtime.find("usage").is_some());
    runtime.click("close-usage");
    settle(&mut runtime);
    runtime.click("open-settings");
    settle(&mut runtime);
    let page = main_of(&runtime).settings_page();
    press(&mut runtime, command(Key::Command('[')));
    assert!(page.is_some());
    assert_eq!(main_of(&runtime).settings_page(), page);
    let rows = main_of(&runtime).binding_rows();
    assert!(
        rows.iter()
            .all(|row| !row.command.starts_with("navigation."))
    );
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

fn shift(mut event: KeyEvent) -> KeyEvent {
    event.mods.shift = true;
    event
}

fn letter(letter: char) -> KeyEvent {
    command(Key::Command(letter))
}

fn write(runtime: &mut Runtime<App>, text: &str) {
    for letter in text.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
}

/// The kinds of the commands that were sent, but for the word that a thread was looked at.
fn sent(runtime: &Runtime<App>) -> Vec<String> {
    let Server::Scripted(actions) = &main_of(runtime).server else {
        panic!("a scripted server");
    };
    let kinds = actions.iter().filter_map(|action| match action {
        Action::Call { call, .. } if call.payload["type"] == "thread.stop" => Some("stop"),
        Action::Call { call, .. } => call.payload["type"].as_str(),
        Action::Send { message, .. } => Some(if message.queue { "queue" } else { "steer" }),
        Action::Queued { into, .. } => Some(if into.is_some() { "into" } else { "drop" }),
        _ => None,
    });
    kinds
        .filter(|kind| *kind != "thread.visit")
        .map(str::to_owned)
        .collect()
}

#[test]
fn escape_stops_the_turn_and_the_other_key_sends_the_other_way() {
    let mut runtime = scene("queue");
    press(&mut runtime, KeyEvent::from(Key::Escape));
    assert_eq!(sent(&runtime), ["stop"]);
    runtime.click("message");
    write(&mut runtime, "Also the lamp.");
    settle(&mut runtime);
    let queues = main_of(&runtime).follow_up_queues(true);
    press(&mut runtime, command(Key::Enter));
    let other = if queues { "queue" } else { "steer" };
    assert_eq!(sent(&runtime), ["stop", other]);
    assert!(main_of(&runtime).draft.text.is_empty());
}

#[test]
fn escape_in_an_empty_message_field_stops_the_turn() {
    let mut runtime = scene("queue");
    runtime.click("message");
    press(&mut runtime, KeyEvent::from(Key::Escape));
    assert_eq!(sent(&runtime), ["stop"]);
}

#[test]
fn queued_messages_are_edited_and_sent_from_the_keyboard() {
    let mut runtime = scene("queue");
    runtime.click("message");
    press(
        &mut runtime,
        KeyEvent {
            key: Key::Up,
            mods: Mods {
                alt: true,
                ..Mods::default()
            },
        },
    );
    assert_eq!(&*main_of(&runtime).draft.text, "Open a pull request.");
    assert!(main_of(&runtime).editing_queued().is_some());
    // Escape leaves the edit alone, as in the web app.
    press(&mut runtime, KeyEvent::from(Key::Escape));
    assert!(main_of(&runtime).editing_queued().is_some());
    // The last of a long queue is folded away, there too.
    runtime.click("queue-more");
    settle(&mut runtime);
    runtime.click("cancel-edit");
    settle(&mut runtime);
    assert!(main_of(&runtime).editing_queued().is_none());
    press(&mut runtime, shift(command(Key::Enter)));
    assert_eq!(sent(&runtime), ["into"]);
}

#[test]
fn the_model_the_effort_and_the_access_are_chosen_from_the_keyboard() {
    let mut runtime = scene("tools");
    let menu = |runtime: &Runtime<App>| main_of(runtime).menu();
    let model = |runtime: &Runtime<App>| {
        let chosen = main_of(runtime).selection();
        chosen.expect("a model").into_owned()
    };
    press(&mut runtime, shift(letter('m')));
    assert_eq!(menu(&runtime), Some(Menu::Model));
    press(&mut runtime, letter('2'));
    assert_eq!(model(&runtime).model, "claude-sonnet-5-5");
    assert_eq!(menu(&runtime), None);
    press(&mut runtime, shift(letter('e')));
    assert_eq!(menu(&runtime), Some(Menu::Options));
    press(&mut runtime, shift(letter('a')));
    assert_eq!(menu(&runtime), Some(Menu::Access));
    let effort = |runtime: &Runtime<App>| {
        let options = model(runtime).options;
        options
            .iter()
            .find(|option| option.id == "effort")
            .map(|option| option.value.clone())
    };
    let step = |runtime: &mut Runtime<App>, key: char, code| {
        let mut event = KeyEvent {
            key: Key::Command(key),
            mods: Mods {
                ctrl: true,
                shift: true,
                ..Mods::default()
            },
        };
        event.mods.cmd = !cfg!(target_os = "macos");
        runtime.key_with(event, code, Some(key));
        settle(runtime);
    };
    step(&mut runtime, '.', PhysicalKeyCode::Period);
    assert_eq!(effort(&runtime), Some(json!("high")));
    step(&mut runtime, '.', PhysicalKeyCode::Period);
    assert_eq!(effort(&runtime), Some(json!("low")));
    step(&mut runtime, ',', PhysicalKeyCode::Comma);
    assert_eq!(effort(&runtime), Some(json!("high")));
}

#[test]
fn the_reference_of_the_thread_is_copied() {
    let mut runtime = scene("tools");
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        "http://box".clone_into(&mut main.origin);
    });
    settle(&mut runtime);
    let thread = open(&runtime);
    press(&mut runtime, shift(letter('c')));
    let link = board.text().expect("copied");
    assert!(link.starts_with("http://box/"), "{}", &*link);
    assert!(link.ends_with(&thread), "{}", &*link);
}

#[test]
fn a_new_thread_is_started_in_the_background() {
    let mut runtime = scene("new-thread");
    let draft = open(&runtime);
    runtime.click("message");
    write(&mut runtime, "Count the gulls.");
    settle(&mut runtime);
    press(&mut runtime, command(Key::Enter));
    // Before a new worktree is made, the project's commands are read: it has none here.
    if !calls(&runtime, READ_COMMANDS).is_empty() {
        answer(&mut runtime, READ_COMMANDS, Ok(json!({"commands": []})));
    }
    assert_ne!(open(&runtime), draft, "the next one is being written");
    assert!(main_of(&runtime).new_draft().is_some());
    assert!(main_of(&runtime).draft.text.is_empty());
}

#[test]
fn the_usage_page_and_the_card_answer_their_keys() {
    let mut runtime = scene("tools");
    press(&mut runtime, shift(letter('b')));
    assert!(main_of(&runtime).details_hidden());
    press(&mut runtime, letter('u'));
    let typed = |runtime: &mut Runtime<App>, letter: &str| {
        press(runtime, KeyEvent::from(Key::Text(letter.to_owned())));
    };
    typed(&mut runtime, "c");
    assert_eq!(main_of(&runtime).usage.metric, Metric::Cost);
    typed(&mut runtime, "t");
    assert_eq!(main_of(&runtime).usage.metric, Metric::Tokens);
    press(&mut runtime, shift(letter('2')));
    assert_eq!(main_of(&runtime).usage.days(), 7);
}

/// The calls of a method: their numbers and what they carry.
fn calls(runtime: &Runtime<App>, method: &str) -> Vec<(u64, Value)> {
    let Server::Scripted(actions) = &main_of(runtime).server else {
        panic!("a scripted server");
    };
    actions
        .iter()
        .filter_map(|action| match action {
            Action::Call { number, call } if call.method == method => {
                Some((*number, call.payload.clone()))
            }
            _ => None,
        })
        .collect()
}

fn answer(runtime: &mut Runtime<App>, method: &str, answer: Result<Value, Refusal>) {
    let (number, _) = calls(runtime, method).pop().expect(method);
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered { number, answer });
    settle(runtime);
}

fn says(runtime: &Runtime<App>, words: &str) -> bool {
    let elements = runtime.elements().into_iter();
    let mut texts = elements.filter_map(|one| one.text);
    texts.any(|text| text.contains(words))
}

fn click(runtime: &mut Runtime<App>, key: &str) {
    runtime.click(key);
    settle(runtime);
}

/// The line of a command on the Keybindings page.
fn line(runtime: &Runtime<App>, command: &str) -> String {
    let rows = main_of(runtime).binding_rows();
    let row = rows.iter().find(|row| row.command == command);
    row.expect("a line").id()
}

const UPSERT: &str = "server.upsertKeybinding";
const REMOVE: &str = "server.removeKeybinding";

#[test]
fn the_keybindings_are_listed_and_searched() {
    let mut runtime = scene("keybindings");
    assert!(says(&runtime, "Run Script: Build"));
    assert!(says(&runtime, "No keyboard shortcut assigned."));
    for part in ["Navigation", "Composer", "Project scripts", "Other"] {
        assert!(
            runtime.find(&format!("keybinding-part-{part}")).is_some(),
            "{part}"
        );
    }
    assert!(says(&runtime, "Composer: Effort"));
    click(&mut runtime, "keybinding-search");
    write(&mut runtime, "sidebar: toggle");
    settle(&mut runtime);
    assert!(says(&runtime, "Sidebar: Toggle"));
    assert!(!says(&runtime, "Run Script: Build"));
    // A part without a line is not there.
    assert!(runtime.find("keybinding-part-Navigation").is_some());
    assert!(runtime.find("keybinding-part-Composer").is_none());
    write(&mut runtime, " zzz");
    settle(&mut runtime);
    assert!(says(&runtime, "No keybindings match your search."));
    // Escape empties the field, and the settings stay.
    press(&mut runtime, KeyEvent::from(Key::Escape));
    assert!(main_of(&runtime).binding_search().text.is_empty());
    assert!(main_of(&runtime).settings_page() == Some(Page::Keybindings));
}

/// The entry of an open list, by its words.
fn choose(runtime: &mut Runtime<App>, words: &str) {
    let found = runtime.elements().into_iter().find(|element| {
        element.role.starts_with("menuitem") && element.accessible_name.as_deref() == Some(words)
    });
    let path = found.expect("an entry").path;
    runtime.click(&path);
    settle(runtime);
}

fn when(runtime: &Runtime<App>) -> String {
    let edit = main_of(runtime).binding_edit().expect("the line");
    edit.when.text.to_string()
}

#[test]
fn the_menus_change_the_when_condition_and_typed_words_stay() {
    let mut runtime = scene("keybindings-when");
    let typed = |runtime: &mut Runtime<App>, text: &'static str| {
        runtime.update(move |app, _| {
            let main = app.main_mut().expect("the main screen");
            let edit = main.binding_edit_mut().expect("the line");
            edit.when.replace_text(text);
        });
        settle(runtime);
    };
    // Showing the menus writes nothing: what was typed by hand stays as it was.
    typed(&mut runtime, "(!terminalFocus)&&lamp");
    runtime.update(|_, tx| tx.scroll_into_view("when-menus"));
    settle(&mut runtime);
    assert!(says(&runtime, "lamp"));
    assert_eq!(when(&runtime), "(!terminalFocus)&&lamp");
    click(&mut runtime, "when-node-1/when-not");
    assert_eq!(when(&runtime), "!terminalFocus && !lamp");
    click(&mut runtime, "when-name-1-trigger/when-name");
    choose(&mut runtime, "composerEmpty");
    assert_eq!(when(&runtime), "!terminalFocus && !composerEmpty");
    click(&mut runtime, "when-join-top-trigger/when-join");
    choose(&mut runtime, "or");
    assert_eq!(when(&runtime), "!terminalFocus || !composerEmpty");
    click(&mut runtime, "when-node-0/when-remove");
    assert_eq!(when(&runtime), "!composerEmpty");
    click(&mut runtime, "when-add-group");
    assert_eq!(
        when(&runtime),
        "!composerEmpty && (terminalFocus || !terminalFocus)"
    );
    // What cannot be read has no menus, and is left alone.
    typed(&mut runtime, "lamp &&");
    assert!(says(&runtime, "Fix the expression above"));
    assert!(runtime.find("when-add-condition").is_none());
    assert_eq!(when(&runtime), "lamp &&");
}

/// Puts `text` in the condition's field, as typing it does.
fn typed(runtime: &mut Runtime<App>, text: String) {
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        let edit = main.binding_edit_mut().expect("the line");
        edit.when.replace_text(text);
    });
    runtime.update(|_, tx| tx.scroll_into_view("when-menus"));
    settle(runtime);
}

#[test]
fn a_menu_press_that_could_not_be_read_back_writes_nothing() {
    let mut runtime = scene("keybindings-when");
    let press = |runtime: &mut Runtime<App>, path: &[usize]| {
        let main = runtime.state.main_mut().expect("the main screen");
        main.change_condition(|node| node.and_then(|node| changed(node, path, &Change::Negate)));
        settle(runtime);
    };
    // 256 characters, as many as a condition can have: "Not" is one more.
    let flat = vec!["a"; 86].join("&&");
    typed(&mut runtime, flat.clone());
    press(&mut runtime, &[0]);
    assert_eq!(when(&runtime), flat);
    assert!(says(&runtime, "That would be longer than 256 characters."));
    // With spaces and brackets this one would be too long. Without them it is not.
    typed(&mut runtime, vec!["a"; 67].join("&&"));
    assert!(!says(&runtime, "That would be longer than 256 characters."));
    press(&mut runtime, &[0]);
    assert_eq!(when(&runtime), format!("!{}", ["a"; 67].join("&&")));
    // As deep as it can be.
    let deep = format!("{}lamp", "!".repeat(64));
    typed(&mut runtime, deep.clone());
    let main = runtime.state.main_mut().expect("the main screen");
    main.change_condition(|node| node.map(|node| When::Not(Box::new(node))));
    settle(&mut runtime);
    assert_eq!(when(&runtime), deep);
    assert!(says(
        &runtime,
        "Too many levels inside each other for the menus."
    ));
}

/// Its words, with spaces and brackets, are longer than a server takes.
#[test]
fn a_long_condition_that_was_saved_is_changed_and_removed() {
    let typed = vec!["a"; 67].join("&&");
    let name = || json!({"type": "identifier", "name": "a"});
    let held = (1..67).fold(
        name(),
        |left, _| json!({"type": "and", "left": left, "right": name()}),
    );
    let mut long = rule("sidebar.toggle", "k", true);
    long["whenAst"] = held;
    let mut runtime = scene("keybindings");
    bound(&mut runtime, json!([long, rule("diff.toggle", "j", true)]));
    let id = line(&runtime, "sidebar.toggle");
    line(&runtime, "diff.toggle");
    let on = |runtime: &mut Runtime<App>, act: fn(&mut Main, &str)| {
        let id = id.clone();
        runtime.update(move |app, _| act(app.main_mut().expect("the main screen"), &id));
        settle(runtime);
    };
    on(&mut runtime, |main, id| main.change_binding(id, true));
    assert_eq!(when(&runtime), typed);
    assert!(!main_of(&runtime).binding_changed());
    on(&mut runtime, |main, _| {
        main.binding_edit_mut().expect("the line").key = "mod+u".into();
        main.save_binding();
    });
    let sent = calls(&runtime, UPSERT).pop().expect("the change").1;
    assert_eq!(sent["key"], "mod+u");
    assert_eq!(sent["when"], json!(typed));
    assert_eq!(sent["replace"]["when"], json!(typed));

    let refused = Refusal {
        tag: String::new(),
        text: "The file is not writable.".into(),
    };
    answer(&mut runtime, UPSERT, Err(refused));
    on(&mut runtime, Main::remove_binding);
    let sent = calls(&runtime, REMOVE).pop().expect("the removal").1;
    assert_eq!(sent["when"], json!(typed));
}

#[test]
fn a_menu_press_is_undone_in_the_field() {
    let mut runtime = scene("keybindings-when");
    typed(&mut runtime, "(lamp)&&terminalFocus".into());
    click(&mut runtime, "when-node-1/when-not");
    assert_eq!(when(&runtime), "lamp && !terminalFocus");
    click(&mut runtime, "keybinding-when");
    press(&mut runtime, letter('z'));
    assert_eq!(when(&runtime), "(lamp)&&terminalFocus");
}

#[test]
fn the_chosen_entry_of_a_list_writes_nothing() {
    let mut runtime = scene("keybindings-when");
    let text = "lamp&&(composerEmpty&&terminalFocus)";
    typed(&mut runtime, text.into());
    click(&mut runtime, "when-join-top-trigger/when-join");
    choose(&mut runtime, "and");
    assert_eq!(when(&runtime), text);
    click(&mut runtime, "when-name-0-trigger/when-name");
    choose(&mut runtime, "lamp");
    assert_eq!(when(&runtime), text);
}

#[test]
fn a_recorded_key_does_nothing_else_and_is_saved_through_the_server() {
    let mut runtime = scene("keybindings");
    let id = line(&runtime, "sidebar.toggle");
    let hidden = main_of(&runtime).sidebar_hidden;
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.clear_binding_search();
    });
    click(&mut runtime, "keybinding-search");
    write(&mut runtime, "sidebar: toggle");
    settle(&mut runtime);
    click(&mut runtime, "keys");
    assert!(
        main_of(&runtime)
            .binding_edit()
            .is_some_and(|e| e.recording)
    );
    // ⌘K is the palette's: while it is recorded it is only the new keys.
    press(&mut runtime, letter('k'));
    let edit = main_of(&runtime).binding_edit().expect("the line");
    assert_eq!(edit.key, "mod+k");
    assert!(!edit.recording);
    assert!(main_of(&runtime).palette().is_none());
    assert_eq!(main_of(&runtime).sidebar_hidden, hidden);
    assert!(says(&runtime, "mod+k"));
    click(&mut runtime, "keybinding-save");
    let sent = calls(&runtime, UPSERT).pop().expect("the change").1;
    assert_eq!(sent["command"], "sidebar.toggle");
    assert_eq!(sent["key"], "mod+k");
    assert_eq!(sent["when"], "!terminalFocus");
    assert_eq!(sent["replace"]["key"], "mod+shift+e");
    assert_eq!(main_of(&runtime).saving_binding(), Some("sidebar.toggle"));
    let rules = json!([rule("sidebar.toggle", "k", true)]);
    answer(
        &mut runtime,
        UPSERT,
        Ok(json!({ "keybindings": rules, "issues": [] })),
    );
    assert!(main_of(&runtime).binding_edit().is_none());
    assert_ne!(line(&runtime, "sidebar.toggle"), id);
}

#[test]
fn escape_leaves_the_recording_and_a_refused_change_is_said() {
    let mut runtime = scene("keybindings-recording");
    // The scene has no keyboard in the box yet, and its line is far down.
    runtime.update(|_, tx| tx.scroll_into_view("keybinding-capture"));
    settle(&mut runtime);
    click(&mut runtime, "keybinding-capture");
    press(&mut runtime, KeyEvent::from(Key::Escape));
    assert!(main_of(&runtime).binding_edit().is_none());
    assert!(main_of(&runtime).settings_page() == Some(Page::Keybindings));

    let id = line(&runtime, "sidebar.toggle");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.reset_binding(&id);
    });
    settle(&mut runtime);
    let sent = calls(&runtime, UPSERT).pop().expect("the reset").1;
    assert_eq!(sent["key"], "mod+b");
    assert_eq!(sent["replace"]["key"], "mod+shift+e");
    let refused = Refusal {
        tag: String::new(),
        text: "The file is not writable.".into(),
    };
    answer(&mut runtime, UPSERT, Err(refused));
    assert!(says(&runtime, "Unable to save keybinding"));
    assert!(says(&runtime, "The file is not writable."));

    let script = line(&runtime, "script.build.run");
    let default = line(&runtime, "commandPalette.toggle");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.remove_binding(&script);
    });
    settle(&mut runtime);
    let sent = calls(&runtime, REMOVE).pop().expect("the removal").1;
    assert_eq!(sent["command"], "script.build.run");
    answer(
        &mut runtime,
        REMOVE,
        Ok(json!({"keybindings": [], "issues": []})),
    );
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.unassign_binding(&default);
    });
    settle(&mut runtime);
    let sent = calls(&runtime, UPSERT).pop().expect("the unassigning").1;
    assert_eq!(sent["when"], "false");
}

#[test]
fn a_binding_is_changed_on_the_real_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (mut runtime, server, _) = on_a_real_server(&tokio, &home);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_settings(Page::Keybindings);
        main.clear_binding_search();
    });
    // Before it the page lists the keys every server begins with.
    until(&mut runtime, "the server's configuration", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.server_config().loaded())
    });
    let id = line(&runtime, "sidebar.toggle");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.change_binding(&id, false);
        if let Some(edit) = main.binding_edit_mut() {
            "mod+shift+u".clone_into(&mut edit.key);
            edit.recording = false;
        }
        main.save_binding();
    });
    let file = home.path().join("base/userdata/keybindings.json");
    until(&mut runtime, "the change is answered", |runtime| {
        runtime
            .state
            .main()
            .is_some_and(|main| main.saving_binding().is_none() && main.binding_edit().is_none())
    });
    let written = std::fs::read_to_string(&file).expect("the file");
    assert!(written.contains("mod+shift+u"), "{written}");
    let id = line(&runtime, "sidebar.toggle");
    assert!(id.contains("mod+shift+u"), "{id}");
    drop(runtime);
    tokio.block_on(async { drop(server) });
}

/// Ctrl and Tab, as the user binds them to the recent threads.
fn ctrl_tab(back: bool) -> KeyEvent {
    KeyEvent {
        key: Key::Tab,
        mods: Mods {
            // Off macOS Rune reports Control as `cmd` too.
            cmd: !cfg!(target_os = "macos"),
            ctrl: true,
            shift: back,
            ..Mods::default()
        },
    }
}

/// A scene whose server binds Ctrl with Tab to the recent threads.
fn switching() -> Runtime<App> {
    let mut runtime = scene("tools");
    let key = |command: &str, back: bool| {
        json!({"command": command, "shortcut": {"key": "tab", "metaKey": false, "ctrlKey": true,
            "shiftKey": back, "altKey": false, "modKey": false}})
    };
    bound(
        &mut runtime,
        json!([
            key("thread.recent.next", false),
            key("thread.recent.previous", true)
        ]),
    );
    seen(&mut runtime);
    runtime
}

/// The window notes which thread is on screen.
fn seen(runtime: &mut Runtime<App>) {
    runtime.update(|app, tx| {
        talia_native::app::poll(app, 0.0, tx);
    });
    settle(runtime);
}

/// Ctrl is let go, which a window hears only of a key it heard go down.
fn let_go(runtime: &mut Runtime<App>) {
    for mods in [ctrl_tab(false).mods, Mods::default()] {
        let held = PhysicalInput::Modifiers(mods);
        runtime.physical_key_input_with_modifier(held, None, None, None);
    }
    settle(runtime);
}

/// How many rows of a list are on screen.
fn rows(runtime: &mut Runtime<App>) -> usize {
    let elements = runtime.elements().into_iter();
    elements.filter(|one| one.role == "option").count()
}

#[test]
fn ctrl_and_tab_let_go_at_once_is_the_thread_before() {
    let mut runtime = switching();
    let first = open(&runtime);
    press(&mut runtime, command(Key::Command('2')));
    seen(&mut runtime);
    let second = open(&runtime);
    press(&mut runtime, ctrl_tab(false));
    assert_eq!(
        open(&runtime),
        second,
        "nothing is opened while Ctrl is held"
    );
    let_go(&mut runtime);
    assert_eq!(open(&runtime), first);
    press(&mut runtime, ctrl_tab(false));
    let_go(&mut runtime);
    assert_eq!(open(&runtime), second, "and back again");
}

#[test]
fn more_presses_go_down_the_recent_threads_and_escape_leaves_them() {
    let mut runtime = switching();
    press(&mut runtime, command(Key::Command('2')));
    seen(&mut runtime);
    let second = open(&runtime);
    press(&mut runtime, ctrl_tab(false));
    press(&mut runtime, ctrl_tab(false));
    let listed = rows(&mut runtime);
    assert!(listed >= 3, "the second press shows the list: {listed}");
    press(&mut runtime, ctrl_tab(true));
    press(&mut runtime, ctrl_tab(false));
    press(
        &mut runtime,
        KeyEvent {
            key: Key::Escape,
            ..ctrl_tab(false)
        },
    );
    assert_eq!(rows(&mut runtime), 0);
    let_go(&mut runtime);
    assert_eq!(open(&runtime), second, "nothing was chosen");

    press(&mut runtime, ctrl_tab(false));
    press(&mut runtime, ctrl_tab(false));
    let_go(&mut runtime);
    let further = open(&runtime);
    assert_ne!(further, second);

    // A press beside the list leaves it, and one on a row opens its thread.
    press(&mut runtime, ctrl_tab(false));
    press(&mut runtime, ctrl_tab(false));
    runtime.pointer_down(4.0, 4.0);
    runtime.pointer_up(4.0, 4.0);
    settle(&mut runtime);
    assert_eq!(rows(&mut runtime), 0);
    assert_eq!(open(&runtime), further);

    press(&mut runtime, ctrl_tab(false));
    press(&mut runtime, ctrl_tab(false));
    let rows = runtime
        .elements()
        .into_iter()
        .filter(|one| one.role == "option");
    let chosen = rows.map(|one| one.path).nth(2).expect("a third row");
    runtime.click(&chosen);
    settle(&mut runtime);
    assert_ne!(open(&runtime), further, "the row that was pressed");
}

#[test]
fn a_key_without_ctrl_switches_to_the_recent_thread_at_once() {
    let mut runtime = scene("tools");
    bound(
        &mut runtime,
        json!([rule("thread.recent.next", "f7", false)]),
    );
    seen(&mut runtime);
    let first = open(&runtime);
    press(&mut runtime, command(Key::Command('2')));
    seen(&mut runtime);
    let second = open(&runtime);
    press(&mut runtime, KeyEvent::from(Key::Function(7)));
    assert_eq!(open(&runtime), first);
    press(&mut runtime, KeyEvent::from(Key::Function(7)));
    assert_eq!(open(&runtime), second);
}

#[test]
fn a_panel_tab_is_closed_and_a_title_asked_for_by_key() {
    let mut runtime = scene("tools");
    bound(
        &mut runtime,
        json!([
            rule("thread.regenerateTitle", "f7", false),
            rule("diff.toggle", "f8", false),
            rule("rightPanel.close", "f9", false)
        ]),
    );
    press(&mut runtime, KeyEvent::from(Key::Function(8)));
    assert_eq!(main_of(&runtime).surface(), Some(&Surface::Diff));
    press(&mut runtime, KeyEvent::from(Key::Function(9)));
    assert_eq!(main_of(&runtime).surface(), None);
    press(&mut runtime, KeyEvent::from(Key::Function(7)));
    let asked = sent(&runtime).last().cloned();
    assert_eq!(asked.as_deref(), Some("thread.metadata.update"));
}

#[test]
fn a_thread_is_marked_unread_and_read_again_by_key() {
    let mut runtime = scene("tools");
    bound(
        &mut runtime,
        json!([rule("thread.toggleRead", "f6", false)]),
    );
    let seen_at = |runtime: &mut Runtime<App>, visited: &str| {
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            for row in &mut Arc::make_mut(&mut main.view.shell).threads {
                let row = Arc::make_mut(row);
                (row.can_mark_unread, row.can_archive) = (true, true);
                row.marks.completed = Some("2026-01-02T00:00:00.000Z".into());
                row.marks.visited = Some(visited.into());
            }
        });
    };
    let visits = |runtime: &Runtime<App>| {
        let Server::Scripted(actions) = &main_of(runtime).server else {
            panic!("a scripted server");
        };
        let kinds = actions.iter().filter_map(|action| match action {
            Action::Call { call, .. } => call.payload["type"].as_str(),
            _ => None,
        });
        kinds.map(str::to_owned).collect::<Vec<_>>()
    };
    seen_at(&mut runtime, "2026-01-03T00:00:00.000Z");
    press(&mut runtime, KeyEvent::from(Key::Function(6)));
    let last = visits(&runtime).pop();
    assert_eq!(last.as_deref(), Some("thread.mark-unread"), "it was read");
    seen_at(&mut runtime, "2026-01-01T00:00:00.000Z");
    press(&mut runtime, KeyEvent::from(Key::Function(6)));
    let last = visits(&runtime).pop();
    assert_eq!(last.as_deref(), Some("thread.visit"), "it was unread");
}

#[test]
fn f6_stops_at_a_message_and_goes_on_from_it() {
    let mut runtime = scene("tools");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.notify(Notice::success("Kept"));
    });
    settle(&mut runtime);
    let message_left = |runtime: &Runtime<App>| main_of(runtime).notices_said().len();
    let f6 = |runtime: &mut Runtime<App>| press(runtime, KeyEvent::from(Key::Function(6)));
    // The list, the conversation, the message: Escape closes the one the keyboard is on.
    for _ in 0..3 {
        if message_left(&runtime) == 0 {
            break;
        }
        f6(&mut runtime);
        press(&mut runtime, KeyEvent::from(Key::Escape));
    }
    assert_eq!(message_left(&runtime), 0, "F6 never came to the message");
}

#[test]
fn what_stands_beside_fills_the_window_by_key_and_goes_back_as_it_was() {
    let mut runtime = scene("tools");
    bound(
        &mut runtime,
        json!([
            rule("rightPanel.toggleMaximized", "f8", false),
            rule("diff.toggle", "f9", false)
        ]),
    );
    let f = |runtime: &mut Runtime<App>, key| press(runtime, KeyEvent::from(Key::Function(key)));
    let columns = |runtime: &Runtime<App>| main_of(runtime).pane_columns().len();
    let filled = |runtime: &Runtime<App>| main_of(runtime).is_filled();
    assert_eq!(columns(&runtime), 1);
    // Nothing stands beside: it is opened and fills, and goes away with the next press.
    f(&mut runtime, 8);
    assert!(filled(&runtime));
    assert!(runtime.find("open:t").is_some(), "it offers what to open");
    f(&mut runtime, 8);
    assert!(!filled(&runtime));
    assert!(runtime.find("open:t").is_none());
    assert_eq!(columns(&runtime), 1);
    assert_eq!(main_of(&runtime).surface(), None);
    // What the user had open stays open, and the keyboard is where it was.
    f(&mut runtime, 9);
    f(&mut runtime, 8);
    assert!(filled(&runtime));
    f(&mut runtime, 8);
    assert!(!filled(&runtime));
    assert_eq!(columns(&runtime), 2);
}

#[test]
fn the_keys_of_a_projects_action_run_it() {
    let mut runtime = scene("actions");
    let actions = main_of(&runtime).project_actions();
    let action = &actions[1];
    let command_of = format!("script.{}.run", action.id());
    let typed = action.command.clone();
    bound(&mut runtime, json!([rule(&command_of, "f8", false)]));
    press(&mut runtime, KeyEvent::from(Key::Function(8)));
    let Server::Scripted(sent) = &main_of(&runtime).server else {
        panic!("a scripted server");
    };
    let ran: Vec<&str> = { sent.iter() }
        .filter_map(|action| match action {
            Action::Run(script) => Some(script.command.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(ran, [typed.as_str()]);
}

#[test]
fn the_providers_of_the_model_list_are_gone_through_by_key() {
    let mut runtime = scene("tools");
    let tab = |runtime: &Runtime<App>| main_of(runtime).model_tab().map(str::to_owned);
    press(&mut runtime, shift(letter('m')));
    let first = tab(&runtime);
    press(&mut runtime, shift(command(Key::Down)));
    let next = tab(&runtime);
    assert_ne!(next, first);
    press(&mut runtime, shift(command(Key::Up)));
    assert_eq!(tab(&runtime), first);
}

#[test]
fn every_shortcut_is_shown_on_a_sheet_that_nothing_else_answers_behind() {
    let mut runtime = scene("tools");
    let shown = |runtime: &Runtime<App>| main_of(runtime).shows_shortcut_sheet();
    let hidden = |runtime: &Runtime<App>| main_of(runtime).sidebar_hidden;
    press(&mut runtime, command(Key::Command('/')));
    assert!(shown(&runtime) && runtime.find("shortcut-sheet").is_some());
    press(&mut runtime, command(Key::Command('b')));
    assert!(!hidden(&runtime), "no other command runs behind the sheet");
    press(&mut runtime, command(Key::Command('/')));
    assert!(!shown(&runtime));
    press(&mut runtime, command(Key::Command('/')));
    press(&mut runtime, KeyEvent::from(Key::Escape));
    assert!(!shown(&runtime));
}

#[test]
fn no_command_without_a_function_stands_on_the_keybindings_page() {
    let runtime = scene("keybindings");
    let rows = main_of(&runtime).binding_rows();
    let waiting = talia_native::app::shortcuts::WAITING;
    let listed: Vec<&str> = { rows.iter() }
        .map(|row| row.command.as_str())
        .filter(|command| waiting.contains(command))
        .collect();
    // The themes' keys come with the themes.
    assert!(
        listed.iter().all(|command| command.starts_with("theme")),
        "{listed:?}"
    );
}
