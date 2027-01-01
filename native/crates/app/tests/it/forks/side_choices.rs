//! What stands under a side chat's field: what its next message goes with, and its pictures.

use rune::{Key, KeyEvent, Mods, PhysicalKeyCode, Runtime};
use serde_json::json;
use talia_native::app::App;
use talia_native::field::Menu;
use talia_native_client::send::Picture;
use talia_native_client::{Action, Event, News};

use super::side_command::{list, offered};
use super::side_faults::{ASIDE, hear, item, side_scene};
use super::{answered, asked};
use crate::starts::{ALL_RIGHTS, permits};
use crate::window::{actions, main_of};
use crate::{enter, settle};

/// A thread with one side chat open beside it, and the chat's id.
fn beside() -> (rune::Runtime<App>, String) {
    let mut runtime = offered();
    runtime.click("message");
    enter(&mut runtime, "/side one");
    settle(&mut runtime);
    let (number, payload) = asked(&runtime);
    answered(&mut runtime, number, Ok(json!({"sequence": 1})));
    let chat = payload["targetThreadId"].as_str().expect("an id");
    let chat = chat.to_owned();
    list(&mut runtime, &chat);
    (runtime, chat)
}

#[test]
fn the_branch_under_a_side_field_switches_for_that_chat() {
    let (mut runtime, chat) = beside();
    runtime.click("side-branch");
    settle(&mut runtime);
    assert!(matches!(
        actions(&runtime).last(),
        Some(Action::Branches { .. })
    ));
    permits(&mut runtime, &ALL_RIGHTS);
    runtime.click("branch:main");
    settle(&mut runtime);
    let (number, payload) = asked(&runtime);
    assert_eq!(payload["refName"], "main");
    answered(&mut runtime, number, Ok(json!({"refName": "main"})));
    let (_, recorded) = asked(&runtime);
    assert_eq!(recorded["type"], "thread.metadata.update");
    assert_eq!(recorded["threadId"], chat.as_str());
    assert_eq!(recorded["branch"], "main");
}

#[test]
fn what_is_chosen_under_a_side_field_is_that_chats_alone() {
    let (mut runtime, chat) = beside();
    let before = main_of(&runtime).access();
    runtime.click("side-access");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).menu_of(), Some(chat.as_str()));
    runtime.click("access:approval-required");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).menu(), None);
    assert_eq!(main_of(&runtime).access(), before);

    // Its list of models closes with Escape, and the thread's opens as its own.
    runtime.click("side-model");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).menu_of(), Some(chat.as_str()));
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).menu(), None);
    runtime.click("access");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).menu_of(), None);
    runtime.click("access");
    settle(&mut runtime);

    runtime.click(&format!("side-field-{chat}"));
    enter(&mut runtime, "careful now");
    settle(&mut runtime);
    let sent = actions(&runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Send { thread, message } if *thread == chat => {
                Some((message.text.clone(), message.access))
            }
            _ => None,
        });
    assert_eq!(
        sent,
        Some(("careful now".to_owned(), Some("approval-required")))
    );
}

/// The numbers on the rows of its list of models choose for the side chat, as a press does.
#[test]
fn a_numbered_model_of_a_side_chat_s_list_is_that_chats_alone() {
    let (mut runtime, chat) = beside();
    let model = |runtime: &rune::Runtime<App>| {
        let chosen = main_of(runtime).selection().expect("a model");
        chosen.model.clone()
    };
    let before = model(&runtime);
    runtime.click("side-model");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).side_has_keyboard(), Some(chat.as_str()));
    assert!(runtime.find("model-jump:claude-sonnet-5-5").is_some());
    let mac = cfg!(target_os = "macos");
    runtime.key(KeyEvent {
        key: Key::Command('2'),
        mods: Mods {
            cmd: true,
            ctrl: !mac,
            logo: mac,
            ..Mods::default()
        },
    });
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).menu(), None);
    assert_ne!(before, "claude-sonnet-5-5");
    assert_eq!(model(&runtime), before, "the thread's own");

    runtime.click(&format!("side-field-{chat}"));
    enter(&mut runtime, "careful now");
    settle(&mut runtime);
    let mut sent = actions(&runtime).iter().rev();
    let sent = sent.find_map(|action| match action {
        Action::Send { thread, message } if *thread == chat => message.model.clone(),
        _ => None,
    });
    assert_eq!(sent.expect("a model")["model"], "claude-sonnet-5-5");
}

/// ⌘ on a Mac and Ctrl elsewhere, with Shift and a letter.
fn shifted(runtime: &mut Runtime<App>, letter: char) {
    let mac = cfg!(target_os = "macos");
    runtime.key(KeyEvent {
        key: Key::Command(letter),
        mods: Mods {
            cmd: true,
            ctrl: !mac,
            logo: mac,
            shift: true,
            ..Mods::default()
        },
    });
    settle(runtime);
}

/// The keys of the lists under a message field open those of the side chat that has the keyboard,
/// as its buttons do, and close them again.
#[test]
fn the_keys_of_the_lists_open_those_of_the_side_chat() {
    let (mut runtime, chat) = beside();
    runtime.click(&format!("side-field-{chat}"));
    settle(&mut runtime);
    let lists = [
        ('m', Menu::Model),
        ('e', Menu::Options),
        ('a', Menu::Access),
        ('g', Menu::Branch),
    ];
    for (key, menu) in lists {
        shifted(&mut runtime, key);
        assert_eq!(main_of(&runtime).menu(), Some(menu));
        assert_eq!(main_of(&runtime).menu_of(), Some(&*chat), "{menu:?}");
        shifted(&mut runtime, key);
        assert_eq!(main_of(&runtime).menu(), None, "{menu:?}");
        assert_eq!(main_of(&runtime).side_has_keyboard(), Some(&*chat));
    }
    // The thread's own are still its keys' with the keyboard in its field.
    runtime.click("message");
    settle(&mut runtime);
    shifted(&mut runtime, 'm');
    assert_eq!(main_of(&runtime).menu(), Some(Menu::Model));
    assert_eq!(main_of(&runtime).menu_of(), None);
}

#[test]
fn the_keys_of_the_effort_step_that_of_the_side_chat() {
    let (mut runtime, chat) = beside();
    let before = main_of(&runtime).selection().expect("a model").into_owned();
    runtime.click(&format!("side-field-{chat}"));
    settle(&mut runtime);
    let event = KeyEvent {
        key: Key::Command('.'),
        mods: Mods {
            cmd: !cfg!(target_os = "macos"),
            ctrl: true,
            shift: true,
            ..Mods::default()
        },
    };
    runtime.key_with(event, PhysicalKeyCode::Period, Some('.'));
    settle(&mut runtime);
    let after = main_of(&runtime).selection().expect("a model").into_owned();
    assert_eq!(after, before, "the thread's own");
    let changed = actions(&runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Call { call, .. } if call.payload["threadId"] == chat.as_str() => {
                Some(call.payload["modelSelection"].clone())
            }
            _ => None,
        });
    let options = &changed.expect("it is told to the server")["options"];
    assert_eq!(*options, json!([{"id": "effort", "value": "high"}]));
}

#[test]
fn a_picture_of_a_side_draft_is_previewed() {
    let (mut runtime, chat) = beside();
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let picture = Picture::new("side.png", b"\x89PNG\r\n\x1a\n".to_vec());
        main.attach_to(&chat, picture.expect("a picture"));
    });
    settle(&mut runtime);
    runtime.click("open-picture");
    settle(&mut runtime);
    assert!(main_of(&runtime).viewer().is_some());
}

#[test]
fn a_running_commands_output_grows_in_the_side_pane() {
    let mut runtime = side_scene("tools");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut config = main.server_config().value().clone();
        config["environment"]["capabilities"]["commandOutputStreaming"] = json!(true);
        main.set_config(&config);
    });
    hear(
        &mut runtime,
        &[item("run-it", "command_execution", json!({"input": "ls"}))],
        &json!([]),
    );
    let followed = |runtime: &rune::Runtime<App>| {
        actions(runtime)
            .iter()
            .rev()
            .find_map(|action| match action {
                Action::Follow { number, follow }
                    if follow.method == "orchestration.subscribeCommandOutput" =>
                {
                    Some(*number)
                }
                _ => None,
            })
    };
    assert_eq!(followed(&runtime), None);
    let toggle = |runtime: &mut rune::Runtime<App>, key: &str| {
        runtime.update(|app, _| app.main_mut().expect("the main screen").toggle(key));
        settle(runtime);
    };
    // The line of what it does right now, and the command in it.
    toggle(&mut runtime, "group:run-it");
    toggle(&mut runtime, "run-it");
    let number = followed(&runtime).expect("the output is followed");

    let says = |runtime: &mut rune::Runtime<App>, kind: &str, text: &str| {
        let frame = json!({"kind": kind, "text": text, "truncated": false, "running": true});
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            main.heard(Event::Streamed {
                number,
                news: News::Values(vec![frame]),
            });
        });
        settle(runtime);
    };
    let printed = |runtime: &rune::Runtime<App>| {
        let main = main_of(runtime);
        let chat = main.side_chat(ASIDE).expect("the chat");
        let shown = chat.rows.iter().find(|row| row.key() == "run-it");
        let aside = main.side_aside(ASIDE, shown.expect("its row"));
        let detail = aside
            .details
            .into_iter()
            .flatten()
            .next()
            .expect("a detail");
        detail.output.text.clone()
    };
    says(&mut runtime, "replace", "one\n");
    assert_eq!(printed(&runtime).trim_end(), "one");
    says(&mut runtime, "append", "two\n");
    assert_eq!(printed(&runtime).trim_end(), "one\ntwo");

    // Closed, it is let go.
    toggle(&mut runtime, "run-it");
    let ended = actions(&runtime)
        .iter()
        .any(|action| matches!(action, Action::Unfollow { number: one } if *one == number));
    assert!(ended);
}

#[test]
fn a_picture_sent_in_a_side_chat_is_got() {
    let mut runtime = side_scene("tools");
    let picture = json!({"type": "image", "id": "aside-chart", "name": "chart.png",
        "mimeType": "image/png", "sizeBytes": 3});
    let sent = item(
        "said",
        "user_message",
        json!({"text": "Like this one.", "attachments": [picture], "status": "completed"}),
    );
    hear(&mut runtime, &[sent], &json!([]));
    assert!(
        actions(&runtime)
            .iter()
            .any(|action| matches!(action, Action::Call { call, .. }
        if call.method == "assets.createUrl"
            && call.payload["resource"]["attachmentId"] == "aside-chart"))
    );
}
