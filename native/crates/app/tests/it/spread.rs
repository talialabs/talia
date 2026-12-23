//! New threads spread by load: two made-up machines with the same projects.

use rune::{Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use talia_native::app::{App, Server};
use talia_native_client::Action;
use talia_native_client::client::Event;
use talia_native_client::send::Picture;

use crate::{scene, settle};

const RESOURCES: &str = "server.getHostResources";

fn main_of<'a>(app: &'a mut App, machine: &str) -> &'a mut talia_native::app::Main {
    app.screen_of_mut(machine).expect("the machine")
}

/// Which machine is on the screen.
fn shown(runtime: &Runtime<App>) -> &str {
    let main = runtime.state.main().expect("the main screen");
    &main.environment
}

fn poll(runtime: &mut Runtime<App>) {
    runtime.update(|app, tx| {
        talia_native::app::poll(app, 0.0, tx);
    });
    settle(runtime);
}

/// How many questions of this kind the machine's screen has sent.
fn asked(runtime: &mut Runtime<App>, machine: &str, method: &str) -> Vec<(u64, Value)> {
    let main = main_of(&mut runtime.state, machine);
    let Server::Scripted(actions) = &main.server else {
        panic!("a scene has no server");
    };
    let sent = actions.iter().filter_map(|action| match action {
        Action::Call { number, call } if call.method == method => {
            Some((*number, call.payload.clone()))
        }
        _ => None,
    });
    sent.collect()
}

fn answer(runtime: &mut Runtime<App>, machine: &str, method: &str, value: Value) {
    let (number, _) = asked(runtime, machine, method).pop().expect(method);
    let machine = machine.to_owned();
    runtime.update(move |app, _| {
        main_of(app, &machine).heard(Event::Answered {
            number,
            answer: Ok(value),
        });
    });
}

/// A machine of eight cores with this share of them busy.
fn load(busy: f64) -> Value {
    json!({"sampledAt": 1, "cpuUtilization": busy, "cpuCount": 8,
        "availableMemoryBytes": 600, "totalMemoryBytes": 1000})
}

fn loads(runtime: &mut Runtime<App>, desk: f64, tower: f64) {
    answer(runtime, "env-desk", RESOURCES, load(desk));
    answer(runtime, "env-tower", RESOURCES, load(tower));
    poll(runtime);
}

fn refs(runtime: &mut Runtime<App>, machine: &str) {
    let refs = json!({"isRepo": true, "refs": [{"name": "main", "isDefault": true,
        "current": true}]});
    answer(runtime, machine, "vcs.listRefs", refs);
    poll(runtime);
}

/// The project's own worktree commands are read before a start; it has none.
fn no_commands(runtime: &mut Runtime<App>, machine: &str) {
    let none = json!({"commands": []});
    answer(runtime, machine, "workspace.layoutCommands", none);
    poll(runtime);
}

fn type_words(runtime: &mut Runtime<App>, words: &str) {
    let words = words.to_owned();
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        main.draft.replace_text(&words);
    });
}

fn words(runtime: &Runtime<App>) -> String {
    runtime.state.main().expect("main").draft.text.clone()
}

fn said(runtime: &Runtime<App>) -> Vec<String> {
    let main = runtime.state.main().expect("the main screen");
    let said = main.notices_said().into_iter();
    said.map(|(_, title, text)| format!("{title}: {}", text.unwrap_or_default()))
        .collect()
}

fn send(runtime: &mut Runtime<App>) {
    runtime.update(|app, tx| app.main_mut().expect("main").send(tx));
    settle(runtime);
    poll(runtime);
}

fn label(runtime: &Runtime<App>) -> String {
    let facts = runtime.state.spread_facts().expect("a new thread");
    facts.label()
}

#[test]
fn a_new_thread_goes_to_the_machine_with_more_to_spare_with_what_was_written() {
    let mut runtime = scene("spread");
    type_words(&mut runtime, "sound the horn");
    poll(&mut runtime);
    assert_eq!(label(&runtime), "Checking machines…");
    loads(&mut runtime, 0.9, 0.1);
    assert_eq!(shown(&runtime), "Tower");
    assert_eq!(words(&runtime), "sound the horn");
    assert_eq!(label(&runtime), "Auto balance");
    // It stays there, and no load is asked again for it.
    let count = asked(&mut runtime, "env-tower", RESOURCES).len();
    poll(&mut runtime);
    assert_eq!(shown(&runtime), "Tower");
    assert_eq!(asked(&mut runtime, "env-tower", RESOURCES).len(), count);
}

#[test]
fn what_only_this_machine_has_keeps_the_thread_here() {
    let mut runtime = scene("spread");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        let png = vec![0x89, b'P', b'N', b'G', 13, 10, 26, 10];
        main.attach(Picture::new("buoy.png", png).expect("a picture"));
    });
    // The loads were asked before there was a picture. Their answers move nothing now.
    loads(&mut runtime, 0.9, 0.1);
    assert_eq!(shown(&runtime), "Desk");
    assert_eq!(label(&runtime), "Desk");
    let count = asked(&mut runtime, "env-desk", RESOURCES).len();
    poll(&mut runtime);
    assert_eq!(asked(&mut runtime, "env-desk", RESOURCES).len(), count);
    runtime.update(|app, tx| app.choose_auto_machine(tx));
    assert!(
        said(&runtime)
            .iter()
            .any(|one| one.starts_with("Keep attachments on this machine")),
        "{:?}",
        said(&runtime)
    );
}

#[test]
fn a_machine_chosen_by_hand_keeps_the_thread_and_takes_its_attachments() {
    let mut runtime = scene("spread-menu");
    type_words(&mut runtime, "paint the rail");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        let png = vec![0x89, b'P', b'N', b'G', 13, 10, 26, 10];
        main.attach(Picture::new("rail.png", png).expect("a picture"));
    });
    settle(&mut runtime);
    runtime.click("run-on:env-tower");
    settle(&mut runtime);
    assert_eq!(shown(&runtime), "Tower");
    assert_eq!(words(&runtime), "paint the rail");
    assert_eq!(runtime.state.main().expect("main").pictures().len(), 1);
    assert_eq!(label(&runtime), "Tower");
    // Nothing moves it again, and its send does not wait.
    refs(&mut runtime, "env-tower");
    send(&mut runtime);
    no_commands(&mut runtime, "env-tower");
    assert_eq!(shown(&runtime), "Tower");
    assert_eq!(
        asked(&mut runtime, "env-tower", "orchestration.launchThread").len()
            + asked(&mut runtime, "env-tower", "assets.persistChatAttachments").len(),
        1
    );
}

#[test]
fn a_send_asks_the_loads_again_and_starts_where_there_is_room() {
    let mut runtime = scene("spread");
    poll(&mut runtime);
    loads(&mut runtime, 0.1, 0.9);
    assert_eq!(shown(&runtime), "Desk");
    type_words(&mut runtime, "light the lamp");
    let before = asked(&mut runtime, "env-tower", RESOURCES).len();
    send(&mut runtime);
    assert_eq!(
        asked(&mut runtime, "env-tower", RESOURCES).len(),
        before + 1
    );
    assert!(asked(&mut runtime, "env-desk", "orchestration.launchThread").is_empty());
    // By now Desk is the busy one.
    loads(&mut runtime, 0.9, 0.1);
    assert_eq!(shown(&runtime), "Tower");
    assert_eq!(words(&runtime), "light the lamp");
    refs(&mut runtime, "env-tower");
    no_commands(&mut runtime, "env-tower");
    let started = asked(&mut runtime, "env-tower", "orchestration.launchThread");
    assert_eq!(started.len(), 1, "{:?}", said(&runtime));
    assert!(
        started[0].1["projectId"]
            .as_str()
            .expect("a project")
            .starts_with("tower-")
    );
    assert!(asked(&mut runtime, "env-desk", "orchestration.launchThread").is_empty());
}

#[test]
fn a_send_with_no_room_anywhere_says_so_and_keeps_the_words() {
    let mut runtime = scene("spread");
    poll(&mut runtime);
    loads(&mut runtime, 0.1, 0.9);
    type_words(&mut runtime, "ring the bell");
    send(&mut runtime);
    loads(&mut runtime, 0.99, 0.99);
    assert!(
        said(&runtime)
            .iter()
            .any(|one| one.starts_with("Choose a machine to continue")),
        "{:?}",
        said(&runtime)
    );
    assert_eq!(words(&runtime), "ring the bell");
    assert!(asked(&mut runtime, "env-desk", "orchestration.launchThread").is_empty());
}

#[test]
fn words_changed_while_a_send_waits_are_not_sent() {
    let mut runtime = scene("spread");
    poll(&mut runtime);
    loads(&mut runtime, 0.1, 0.9);
    refs(&mut runtime, "env-desk");
    type_words(&mut runtime, "one");
    send(&mut runtime);
    type_words(&mut runtime, "one and two");
    loads(&mut runtime, 0.1, 0.9);
    assert!(
        said(&runtime)
            .iter()
            .any(|one| one.starts_with("Your message changed")),
        "{:?}",
        said(&runtime)
    );
    assert!(asked(&mut runtime, "env-desk", "orchestration.launchThread").is_empty());
}

#[test]
fn the_settings_keep_what_each_machine_is_preferred_by() {
    let mut runtime = scene("spread-settings");
    assert!(runtime.find("balancing-preference:env-tower").is_some());
    runtime.update(|app, _| app.set_load_preference("env-tower", 0));
    settle(&mut runtime);
    assert_eq!(runtime.state.balancing().preference("env-tower"), 0);
}

#[test]
fn the_machine_of_a_new_thread_is_chosen_and_stepped_through_by_key() {
    let mut runtime = scene("spread");
    poll(&mut runtime);
    loads(&mut runtime, 0.9, 0.1);
    let rule = |command: &str, key: &str| {
        json!({"command": command, "shortcut": {"key": key, "metaKey": false, "ctrlKey": false,
            "shiftKey": false, "altKey": false, "modKey": false}})
    };
    let rules = json!([
        rule("composer.host", "f7"),
        rule("composer.cycleHost", "f8")
    ]);
    runtime.update(|app, _| {
        for machine in ["env-desk", "env-tower"] {
            main_of(app, machine).set_config(&json!({ "keybindings": rules.clone() }));
        }
    });
    settle(&mut runtime);
    let key = |runtime: &mut Runtime<App>, number| {
        runtime.key(KeyEvent::from(Key::Function(number)));
        settle(runtime);
        poll(runtime);
    };
    let before = shown(&runtime).to_owned();
    let open = |runtime: &Runtime<App>| runtime.find("run-on-head").is_some();
    key(&mut runtime, 7);
    assert!(open(&runtime));
    key(&mut runtime, 7);
    assert!(!open(&runtime));
    key(&mut runtime, 8);
    let next = shown(&runtime).to_owned();
    assert_ne!(next, before);
    key(&mut runtime, 8);
    assert_eq!(shown(&runtime), before);
}

/// The web app's `thread.pin`, on whatever has the keyboard.
fn pin_keys(runtime: &mut Runtime<App>) {
    let mut keys = KeyEvent::from(Key::Text("p".into()));
    keys.mods = Mods {
        ctrl: true,
        shift: true,
        ..Mods::default()
    };
    runtime.key(keys);
    settle(runtime);
}

#[test]
fn a_machine_is_pinned_from_run_on_by_its_pin_and_by_the_keys_of_the_row() {
    let mut runtime = scene("spread");
    poll(&mut runtime);
    loads(&mut runtime, 0.9, 0.1);
    let top = |runtime: &Runtime<App>, key: &str| runtime.find(key).expect("the row").1;
    let pinned = |runtime: &Runtime<App>, id: &str| {
        let main = runtime.state.main().expect("the main screen");
        main.machine_pinned(id)
    };
    runtime.click("run-on");
    settle(&mut runtime);
    assert!(top(&runtime, "run-on:env-desk") < top(&runtime, "run-on:env-tower"));
    let before = shown(&runtime).to_owned();
    runtime.click("run-on-pin:env-tower");
    settle(&mut runtime);
    // Pinned, not chosen, and where it was while the list is open.
    assert!(pinned(&runtime, "env-tower"));
    assert_eq!(shown(&runtime), before);
    assert!(top(&runtime, "run-on:env-desk") < top(&runtime, "run-on:env-tower"));
    assert!(runtime.find("run-on-pinned").is_none());
    runtime.click("run-on");
    runtime.click("run-on");
    settle(&mut runtime);
    assert!(top(&runtime, "run-on:env-tower") < top(&runtime, "run-on:env-desk"));
    assert!(runtime.find("run-on-pinned").is_some());

    runtime.update(|_, tx| tx.focus("run-on:env-tower".to_owned(), true));
    settle(&mut runtime);
    pin_keys(&mut runtime);
    assert!(!pinned(&runtime, "env-tower"));
}

/// The field's two ways of sending, as a person presses them.
fn press_to_send(runtime: &mut Runtime<App>, by_return: bool) {
    runtime.click("message");
    settle(runtime);
    if by_return {
        runtime.key(KeyEvent::from(Key::Enter));
    } else {
        runtime.click("send");
    }
    settle(runtime);
}

#[test]
fn return_and_the_button_say_at_once_that_no_machine_has_room() {
    for by_return in [true, false] {
        let mut runtime = scene("spread");
        poll(&mut runtime);
        loads(&mut runtime, 0.99, 0.99);
        type_words(&mut runtime, "ring the bell");
        press_to_send(&mut runtime, by_return);
        assert!(
            said(&runtime)
                .iter()
                .any(|one| one.starts_with("Choose a machine to continue")),
            "by Return {by_return}: {:?}",
            said(&runtime)
        );
        assert_eq!(words(&runtime), "ring the bell");
    }
}

#[test]
fn return_and_the_button_send_a_new_thread_alike() {
    for by_return in [true, false] {
        let mut runtime = scene("spread");
        poll(&mut runtime);
        loads(&mut runtime, 0.1, 0.9);
        refs(&mut runtime, "env-desk");
        type_words(&mut runtime, "light the lamp");
        let before = asked(&mut runtime, "env-tower", RESOURCES).len();
        press_to_send(&mut runtime, by_return);
        let after = asked(&mut runtime, "env-tower", RESOURCES).len();
        assert_eq!(after, before + 1, "by Return {by_return}");
        loads(&mut runtime, 0.1, 0.9);
        no_commands(&mut runtime, "env-desk");
        let started = asked(&mut runtime, "env-desk", "orchestration.launchThread");
        assert_eq!(
            started.len(),
            1,
            "by Return {by_return}: {:?}",
            said(&runtime)
        );
    }
}
