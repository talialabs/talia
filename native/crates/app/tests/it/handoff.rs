//! "Continue on another machine": the question, the move and its notice, the linked machines,
//! and a move between two real servers.

use std::process::Command;

use rune::{Env, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::{SIZE, host_with};
use talia_native_client::client::Event;
use talia_native_client::handoff::Handoff;
use talia_native_client::thread::Kind;
use talia_native_client::{Action, Refusal, Store};
use talia_native_testing::{Home, Server, call};

use crate::server::{has_answer, now, until};
use crate::window::actions;
use crate::{FRAME, enter, scene, settle};

fn calls(runtime: &Runtime<App>, method: &str) -> Vec<(u64, Value, bool)> {
    let sent = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { number, call } if call.method == method => {
            Some((*number, call.payload.clone(), call.asks_again()))
        }
        _ => None,
    });
    sent.collect()
}

fn says(runtime: &Runtime<App>, words: &str) -> bool {
    let mut elements = runtime.elements().into_iter();
    elements.any(|one| {
        one.accessible_name
            .is_some_and(|name| name.contains(words))
    })
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    runtime.click(key);
    settle(runtime);
}

fn answer(runtime: &mut Runtime<App>, number: u64, answer: Result<Value, Refusal>) {
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Answered { number, answer });
    });
    settle(runtime);
}

#[test]
fn a_move_names_what_was_asked_and_goes_out_once() {
    let mut runtime = scene("handoff");
    assert!(says(&runtime, "Branch horn/clock · 2 files with uncommitted changes"));
    assert!(says(&runtime, "Buoy. Not answering right now."));
    let thread = runtime.state.main().and_then(|main| main.thread_id());
    let thread = thread.expect("an open thread").to_owned();
    let key = format!("handoff-move:{thread}:env-tower:");
    press(&mut runtime, &key);
    assert!(runtime.find("handoff-dialog").is_none());
    let sent = calls(&runtime, "threadHandoff.start");
    let [(number, payload, again)] = sent.as_slice() else {
        panic!("{sent:?}");
    };
    assert_eq!(*payload, json!({"threadId": thread, "environmentId": "env-tower"}));
    assert!(!again, "a move must not be sent again by itself");
    let refusal = Refusal {
        tag: String::new(),
        text: "Tower has no room.".into(),
    };
    answer(&mut runtime, *number, Err(refusal));
    let notice = runtime.state.main().and_then(|main| main.notice.clone());
    let notice = notice.expect("why it failed");
    assert!(notice.contains("to Tower: Tower has no room."), "{notice}");
}

#[test]
fn the_menu_of_a_row_opens_the_question() {
    let mut runtime = scene("handoff");
    press(&mut runtime, "handoff-cancel");
    let thread = runtime.state.main().and_then(|main| main.thread_id());
    let thread = thread.expect("an open thread").to_owned();
    let (x, y, w, h) = runtime.find(&format!("thread:{thread}")).expect("its row").rect;
    runtime.secondary_down(x + w / 2.0, y + h / 2.0);
    runtime.secondary_up(x + w / 2.0, y + h / 2.0);
    settle(&mut runtime);
    assert!(says(&runtime, "Continue on another machine…"));
}

#[test]
fn a_thread_that_left_takes_no_message() {
    let mut runtime = scene("handoff-moved");
    assert!(says(&runtime, "This thread continues on Tower"));
    // The app is not paired with that machine, so there is nothing to open.
    assert!(runtime.find("handoff-open:h1").is_none());
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        assert!(main.handoff_closes_composer());
    });
}

#[test]
fn a_failed_move_is_said_and_dismissed() {
    let mut runtime = scene("handoff-failed");
    assert!(says(&runtime, "Could not move to Tower"));
    press(&mut runtime, "handoff-dismiss:h1");
    assert!(runtime.find("handoff-banner").is_none());
    let sent = calls(&runtime, "threadHandoff.cancel");
    assert_eq!(sent.len(), 1);
}

#[test]
fn the_linked_machines_are_listed_with_their_state() {
    let runtime = scene("linked-machines");
    assert!(says(&runtime, "Tower (Full access): Reachable"));
    assert!(says(&runtime, "Buoy (Read only): Not answering right now."));
}

/// A repository with one commit whose `origin` names the same project on both machines.
fn repository(home: &Home) {
    let folder = home.path().join("project");
    let git = |arguments: &[&str]| {
        let done = Command::new("git")
            .args(["-c", "user.name=Keeper", "-c", "user.email=keeper@example.test"])
            .args(arguments)
            .current_dir(&folder)
            .env("HOME", home.path().join("home"))
            .output()
            .expect("git runs");
        assert!(done.status.success(), "{arguments:?}: {done:?}");
    };
    std::fs::write(folder.join("lamp.txt"), "off\n").expect("a file");
    git(&["init", "--quiet", "--initial-branch=main"]);
    git(&["add", "."]);
    git(&["commit", "--quiet", "--message=Start"]);
    git(&[
        "remote",
        "add",
        "origin",
        "https://example.invalid/harbour/lighthouse.git",
    ]);
}

fn named(home: &Home, name: &str) {
    let path = home.path().join("base/userdata/settings.json");
    let kept = std::fs::read_to_string(&path).expect("the settings");
    let mut settings: Value = serde_json::from_str(&kept).expect("JSON");
    settings["environmentName"] = name.into();
    std::fs::write(path, settings.to_string()).expect("the settings");
}

fn paired(runtime: &mut Runtime<App>, link: &str) {
    runtime.click("link");
    enter(runtime, link);
    until(runtime, "pairing", |runtime| {
        runtime.state.main().is_some()
    });
}

fn on_the_open_thread(runtime: &Runtime<App>) -> Option<&Handoff> {
    runtime.state.main()?.open_handoff()
}

#[test]
fn a_thread_moves_to_a_linked_server_and_goes_on_there_with_its_changes() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (here, there) = (Home::new(), Home::new());
    for (home, name) in [(&here, "Desk"), (&there, "Tower")] {
        named(home, name);
        repository(home);
    }
    let (from, to, links) = tokio.block_on(async {
        let from = Server::start(&here, 0).await;
        let to = Server::start(&there, 0).await;
        let mine = from.pair().await;
        let theirs = to.pair().await;
        from.create_project(&here, &mine).await;
        to.create_project(&there, &theirs).await;
        from.create_thread(&mine, "one", "The lamp").await;
        let code = to.new_pairing_url(&theirs).await;
        let (_, code) = code.split_once("#token=").expect("a code");
        let link = json!({"url": to.origin, "pairingCode": code, "access": "full-access"});
        call(&mine, "peerLinks.link", &link).await;
        let links = [
            to.new_pairing_url(&theirs).await,
            from.new_pairing_url(&mine).await,
        ];
        (from, to, links)
    });
    let store = Store::in_home(&here.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    let [tower, desk] = links;
    paired(&mut runtime, &tower);
    runtime.update(|app, _| app.add_machine());
    settle(&mut runtime);
    paired(&mut runtime, &desk);
    until(&mut runtime, "opening the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some() && main.links_offered())
    });
    runtime.click("message");
    enter(&mut runtime, "Is the lamp on?");
    until(&mut runtime, "an answer", |runtime| {
        has_answer(runtime, "You said: Is the lamp on?")
    });
    until(&mut runtime, "the end of the turn", |runtime| {
        !runtime.state.main().is_some_and(|main| main.is_running())
    });
    std::fs::write(here.path().join("project/lamp.txt"), "lit, not committed\n").expect("a file");

    runtime.update(|app, _| app.main_mut().expect("the screen").ask_move("one"));
    until(&mut runtime, "the other machine's answer", |runtime| {
        let main = runtime.state.main();
        let dialog = main.and_then(|main| main.handoff.dialog.as_ref());
        dialog.is_some_and(|dialog| dialog.ready().is_some() && !dialog.along.is_empty())
    });
    assert!(says(&runtime, "1 file with uncommitted changes"));
    let dialog = runtime.state.main().and_then(|main| main.handoff.dialog.as_ref());
    let machine = dialog.and_then(|dialog| dialog.chosen()).expect("a machine");
    assert_eq!(machine.label, "Tower");
    let key = format!("handoff-move:one:{}:", machine.environment_id);
    press(&mut runtime, &key);
    until(&mut runtime, "the move", |runtime| {
        let notice = runtime.state.main().and_then(|main| main.notice.as_deref());
        assert_eq!(notice, None);
        on_the_open_thread(runtime).is_some_and(|handoff| {
            assert_ne!(handoff.state, "failed", "{:?}", handoff.last_error);
            handoff.state == "departed"
        })
    });
    let handoff = on_the_open_thread(&runtime).expect("the move").clone();
    let moved = handoff.thread_id.clone().expect("its id there");
    press(&mut runtime, &format!("handoff-open:{}", handoff.handoff_id));
    until(&mut runtime, "the thread over there", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread_id() == Some(moved.as_str()))
            && has_answer(runtime, "You said: Is the lamp on?")
    });
    let folder = runtime.state.main().and_then(|main| main.thread_row());
    let folder = std::path::PathBuf::from(&folder.expect("its row").cwd);
    assert!(folder.starts_with(there.path()), "{folder:?}");
    let lamp = std::fs::read_to_string(folder.join("lamp.txt")).expect("the file came along");
    assert_eq!(lamp, "lit, not committed\n");
    runtime.click("message");
    enter(&mut runtime, "And now?");
    until(&mut runtime, "an answer over there", |runtime| {
        let thread = runtime.state.main().and_then(|main| main.thread());
        thread.is_some_and(|thread| {
            thread.items.iter().any(|item| {
                matches!(&item.kind, Kind::Assistant { text, .. } if text.contains("And now?"))
            })
        })
    });
    drop(runtime);
    tokio.block_on(async {
        from.kill().await;
        to.kill().await;
    });
}
