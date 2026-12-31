//! One message to several models at once: one launch for each, never sent again by itself, and
//! what comes back of those that did not start.

use std::sync::Arc;

use rune::{Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::{App, Main};
use talia_native_client::send::Picture;
use talia_native_client::{Action, Call, Event, NOT_REACHED, Refusal, Store};

use crate::window::{actions, main_of, toast, toasted};
use crate::{scene, settle};

const LAUNCH: &str = "orchestration.launchThread";
const PERSIST: &str = "assets.persistChatAttachments";
const READ_COMMANDS: &str = "workspace.layoutCommands";

fn main_mut(runtime: &mut Runtime<App>) -> &mut Main {
    runtime.state.main_mut().expect("the main screen")
}

fn config() -> Value {
    let model = |slug: &str, name: &str| json!({"slug": slug, "name": name});
    json!({
        "environment": {"capabilities": {"requiredWorktreeBootstrap": true}},
        "providers": [
            {"instanceId": "claudeAgent", "driver": "claudeAgent", "enabled": true,
             "status": "ready", "models": [model("claude-opus-5-5", "Claude Opus 5.5")]},
            {"instanceId": "codex", "driver": "codex", "enabled": true, "status": "ready",
             "models": [model("gpt-6", "GPT-6")]},
        ],
        "settings": {},
    })
}

/// Opens a new thread of a project that is a repository, with two models chosen.
fn choose_two(runtime: &mut Runtime<App>) {
    choose_two_in(runtime, &json!([{"name": "main", "current": true}]));
}

fn choose_two_in(runtime: &mut Runtime<App>, refs: &Value) {
    let main = main_mut(runtime);
    main.set_config(&config());
    let mut shell = (*main.view.shell).clone();
    let project = Arc::make_mut(&mut shell.projects[0]);
    project.workspace_root = "/home/keeper/code/lamp".into();
    let project = project.id.clone();
    main.view.shell = Arc::new(shell);
    main.new_thread_in(&project);
    let (number, _) = calls(runtime, "vcs.listRefs").pop().expect("a look");
    let refs = json!({"isRepo": true, "refs": refs});
    answer(runtime, number, Ok(refs));
    let main = main_mut(runtime);
    main.choose_model("claudeAgent", "claude-opus-5-5");
    main.toggle_model("codex", "gpt-6");
    settle(runtime);
}

pub(crate) fn writing() -> Runtime<App> {
    let mut runtime = scene("tools");
    choose_two(&mut runtime);
    runtime
}

/// The same where the repository has these branches.
pub(crate) fn writing_in(refs: &Value) -> Runtime<App> {
    let mut runtime = scene("tools");
    choose_two_in(&mut runtime, refs);
    runtime
}

fn type_in(runtime: &mut Runtime<App>, text: &str) {
    runtime.click("message");
    for letter in text.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

pub(crate) fn press(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    runtime.click(key);
    settle(runtime);
    if key == "send" {
        no_commands(runtime);
    }
}

/// A send into new worktrees first reads the project's commands: it has none here.
fn no_commands(runtime: &mut Runtime<App>) {
    if let Some((number, _)) = calls(runtime, READ_COMMANDS).pop() {
        answer(runtime, number, Ok(json!({"commands": []})));
    }
}

/// The button of this name in the message with this title.
fn press_in_notice(runtime: &mut Runtime<App>, title: &str, button: &str) {
    let titled = |one: &rune::ElementInfo| one.label.as_deref() == Some(title);
    let found = { runtime.elements().into_iter() }
        .filter(|one| one.path.contains("notices/"))
        .find(titled);
    let card = found.unwrap_or_else(|| panic!("no message {title}"));
    let path = format!("{}/content/words/actions/action:{button}", card.path);
    press(runtime, &path);
}

pub(crate) fn calls(runtime: &Runtime<App>, method: &str) -> Vec<(u64, Call)> {
    let of = |action: &Action| match action {
        Action::Call { number, call } if call.method == method => Some((*number, call.clone())),
        _ => None,
    };
    actions(runtime).iter().filter_map(of).collect()
}

pub(crate) fn answer(runtime: &mut Runtime<App>, number: u64, answer: Result<Value, Refusal>) {
    main_mut(runtime).heard(Event::Answered { number, answer });
    settle(runtime);
}

fn refused(why: &str) -> Result<Value, Refusal> {
    Err(Refusal {
        tag: "OrchestrationV2ThreadLaunchError".to_owned(),
        text: why.to_owned(),
    })
}

fn models(runtime: &Runtime<App>) -> Vec<String> {
    let several = main_of(runtime).several_models().unwrap_or_default();
    several.iter().map(|one| one.model.clone()).collect()
}

fn titles(runtime: &Runtime<App>) -> Vec<String> {
    let said = main_of(runtime).notices_said().into_iter();
    said.map(|(_, title, _)| title).collect()
}

#[test]
fn one_press_sends_the_same_message_once_to_each_model() {
    let mut runtime = writing();
    assert_eq!(models(&runtime), ["claude-opus-5-5", "gpt-6"]);
    type_in(&mut runtime, "Trim the wick");
    press(&mut runtime, "send");

    let launches = calls(&runtime, LAUNCH);
    assert_eq!(launches.len(), 2);
    for (_, call) in &launches {
        assert!(!call.asks_again());
        let payload = &call.payload;
        assert_eq!(payload["initialMessage"]["text"], "Trim the wick");
        assert_eq!(payload["workspaceStrategy"]["type"], "worktree");
    }
    let of = |at: usize, key: &str| launches[at].1.payload[key].clone();
    assert_eq!(of(0, "modelSelection")["model"], "claude-opus-5-5");
    assert_eq!(of(1, "modelSelection")["model"], "gpt-6");
    for key in ["threadId", "commandId"] {
        assert_ne!(of(0, key), of(1, key));
    }
    // The field is empty at once, so a second press has nothing to send.
    assert_eq!(main_of(&runtime).draft.text, "");
    press(&mut runtime, "send");
    assert_eq!(calls(&runtime, LAUNCH).len(), 2);

    for (number, _) in &launches {
        answer(&mut runtime, *number, Ok(json!({})));
    }
    let said = toasted(&runtime);
    assert_eq!(said, toast("Started 2 threads in background", ""));
    assert_eq!(calls(&runtime, LAUNCH).len(), 2);
}

#[test]
fn several_models_wait_for_the_project_s_commands_too() {
    let mut runtime = writing();
    type_in(&mut runtime, "Trim the wick");
    runtime.click("send");
    settle(&mut runtime);
    let (number, _) = calls(&runtime, READ_COMMANDS).pop().expect("a read");
    let command = json!({"kind": "create", "command": "make trees", "approved": false});
    answer(&mut runtime, number, Ok(json!({"commands": [command]})));
    crate::starts::session(&mut runtime, "terminal:operate");
    assert!(calls(&runtime, LAUNCH).is_empty());
    assert_eq!(main_of(&runtime).draft.text, "Trim the wick");

    crate::threads::wait_out_a_double_click(&mut runtime);
    press(&mut runtime, "layout-approve:1");
    let (number, _) = calls(&runtime, "workspace.approveLayoutCommands")
        .pop()
        .expect("the yes");
    answer(&mut runtime, number, Ok(json!({})));
    assert_eq!(calls(&runtime, LAUNCH).len(), 2);
}

#[test]
fn files_and_pictures_go_to_every_model() {
    let mut runtime = writing();
    let main = main_mut(&mut runtime);
    let png = Picture::new("lamp.png", b"\x89PNG\r\n\x1a\n".to_vec()).expect("a picture");
    main.attach(png);
    main_mut(&mut runtime).attach_file("log.txt", b"two readings".to_vec());
    // Pressed before the server has the file: it waits, then goes to both.
    press(&mut runtime, "send");
    assert!(calls(&runtime, PERSIST).is_empty());
    let (number, _) = calls(&runtime, "attachments.createUploadUrl")
        .pop()
        .expect("an address is asked for");
    let uploaded =
        json!({"attachmentId": "upload-1", "relativeUrl": "/api/attachments/upload/t.s"});
    answer(&mut runtime, number, Ok(uploaded));
    let number = { actions(&runtime).iter().rev() }
        .find_map(|action| match action {
            Action::Upload { number, .. } => Some(*number),
            _ => None,
        })
        .expect("the bytes go");
    answer(&mut runtime, number, Ok(Value::Null));
    no_commands(&mut runtime);

    let persists = calls(&runtime, PERSIST);
    assert_eq!(persists.len(), 2);
    assert!(calls(&runtime, LAUNCH).is_empty());
    for (at, (number, call)) in persists.iter().enumerate() {
        assert!(!call.asks_again());
        let kept = json!({"type": "image", "id": format!("kept-{at}"), "name": "lamp.png",
            "mimeType": "image/png", "sizeBytes": 8});
        answer(&mut runtime, *number, Ok(json!({"attachments": [kept]})));
    }
    let launches = calls(&runtime, LAUNCH);
    assert_eq!(launches.len(), 2);
    for (at, (_, call)) in launches.iter().enumerate() {
        let attached = &call.payload["initialMessage"]["attachments"];
        assert_eq!(attached[0]["id"], format!("kept-{at}"), "{attached}");
        assert_eq!(attached[1]["id"], "upload-1", "{attached}");
    }
}

#[test]
fn a_model_that_fails_is_named_and_gets_the_words_back() {
    let mut runtime = writing();
    type_in(&mut runtime, "Trim the wick");
    press(&mut runtime, "send");
    let launches = calls(&runtime, LAUNCH);
    answer(&mut runtime, launches[0].0, Ok(json!({})));
    answer(&mut runtime, launches[1].0, refused("No room."));

    let said = titles(&runtime);
    assert!(said.contains(&"Started 1 thread in background".to_owned()));
    assert!(said.contains(&"Could not start gpt-6".to_owned()));
    assert_eq!(main_of(&runtime).draft.text, "Trim the wick");
    assert_eq!(models(&runtime), ["gpt-6"]);
    assert_eq!(calls(&runtime, LAUNCH).len(), 2);

    // The server may have the thread: the same words do not go to that model without a word.
    // Not as the second press of a double one.
    runtime.frame(1.0);
    press(&mut runtime, "send");
    assert_eq!(calls(&runtime, LAUNCH).len(), 2);
    let newest = toasted(&runtime).expect("a message");
    assert_eq!(newest.0, "Could not start gpt-6");
    assert!(
        newest
            .1
            .starts_with("The previous request may have started.")
    );
    assert_eq!(main_of(&runtime).draft.text, "Trim the wick");

    press_in_notice(&mut runtime, "Could not start gpt-6", "Allow retry");
    assert!(runtime.find("retry-question").is_some());
    // Not by the double click that could have opened it.
    runtime.frame(1.0);
    press(&mut runtime, "retry-confirm");
    assert!(runtime.find("retry-question").is_none());
    assert_eq!(calls(&runtime, LAUNCH).len(), 2);
    press(&mut runtime, "send");
    let launches = calls(&runtime, LAUNCH);
    assert_eq!(launches.len(), 3);
    assert_eq!(launches[2].1.payload["modelSelection"]["model"], "gpt-6");
}

/// The pictures of what failed show it.
#[test]
fn the_scenes_of_models_that_failed_show_what_they_are_named_for() {
    // One after the other, each a window of its own.
    let scene = |name| {
        crate::still::forget();
        scene(name)
    };
    let failed = scene("many-failed");
    let mut said = titles(&failed);
    said.retain(|one| one.starts_with("Could not start"));
    assert_eq!(said.len(), 2, "{:?}", titles(&failed));
    assert!(failed.find("retry-question").is_none());
    // The server's words.
    let words = main_of(&failed).notices_said().into_iter();
    let words = words.filter(|(_, title, _)| title.starts_with("Could not start"));
    for (_, _, why) in words {
        assert!(
            format!("{why:?}").contains("the branch is locked"),
            "{why:?}"
        );
    }
    let held = titles(&scene("many-held"));
    assert!(held.iter().any(|one| one.contains("prompt")), "{held:?}");
    assert!(scene("many-retry").find("retry-question").is_some());
    assert!(scene("many-retry-dark").find("retry-question").is_some());
}

/// Its question is drawn for the server on the window: the press goes there.
#[test]
fn allow_retry_on_a_server_out_of_sight_brings_its_question_up() {
    let mut runtime = writing();
    type_in(&mut runtime, "Trim the wick");
    press(&mut runtime, "send");
    let launches = calls(&runtime, LAUNCH);
    answer(&mut runtime, launches[0].0, Ok(json!({})));
    answer(&mut runtime, launches[1].0, refused("No room."));
    runtime.frame(1.0);
    press(&mut runtime, "send");
    runtime.update(|app, _| {
        app.put_aside_scripted("env-left");
        let (_, fill) = (talia_native::scenes::ALL.iter())
            .find(|(scene, _)| *scene == "tools")
            .expect("the scene");
        fill(app);
        app.name_scripted("env");
        app.scripted_aside("env-left").expect("left").environment = "Left".into();
    });
    settle(&mut runtime);
    runtime.click("action:Allow retry");
    for _ in 0..2 {
        runtime.update(|app, tx| {
            talia_native::app::poll(app, 0.0, tx);
        });
        settle(&mut runtime);
    }
    assert_eq!(main_of(&runtime).environment, "Left");
    assert!(runtime.find("retry-question").is_some());
}

#[test]
fn a_newer_message_stays_and_the_failed_one_is_restored_when_the_field_is_empty() {
    let mut runtime = writing();
    type_in(&mut runtime, "Trim the wick");
    press(&mut runtime, "send");
    type_in(&mut runtime, "Next");
    let lost = Err(Refusal {
        tag: NOT_REACHED.to_owned(),
        text: "The connection broke.".to_owned(),
    });
    for (number, _) in calls(&runtime, LAUNCH) {
        answer(&mut runtime, number, lost.clone());
    }
    let said = titles(&runtime);
    assert!(said.contains(&"Could not start claude-opus-5-5".to_owned()));
    assert!(said.contains(&"Could not start gpt-6".to_owned()));
    assert_eq!(main_of(&runtime).draft.text, "Next");
    assert_eq!(calls(&runtime, LAUNCH).len(), 2);

    let held = "A background prompt could not be sent";
    press_in_notice(&mut runtime, held, "Restore prompt");
    assert_eq!(main_of(&runtime).draft.text, "Next");
    main_mut(&mut runtime).draft.replace_text("");
    settle(&mut runtime);
    press_in_notice(&mut runtime, held, "Restore prompt");
    assert_eq!(main_of(&runtime).draft.text, "Trim the wick");
    assert_eq!(models(&runtime), ["claude-opus-5-5", "gpt-6"]);
    assert!(!titles(&runtime).contains(&held.to_owned()));
}

/// Until then nobody has said the access, and what the field says may be more than is allowed.
#[test]
fn nothing_goes_to_several_models_before_the_server_has_told_its_settings() {
    let mut runtime = writing();
    let mut without = config();
    without["settings"] = Value::Null;
    main_mut(&mut runtime).set_config(&without);
    type_in(&mut runtime, "Trim the wick");
    runtime.click("send");
    settle(&mut runtime);
    assert!(calls(&runtime, LAUNCH).is_empty());
    assert_eq!(main_of(&runtime).draft_words(), "Trim the wick");
    let why = main_of(&runtime).notice.clone().expect("a sentence");
    assert!(why.contains("has not told its settings"), "{why}");
    // They are here: the sentence goes, and so does the message.
    main_mut(&mut runtime).set_config(&config());
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).notice, None);
    press(&mut runtime, "send");
    assert_eq!(calls(&runtime, LAUNCH).len(), 2);
}

/// The server would start the one and refuse the other.
#[test]
fn none_is_sent_while_the_project_has_one_of_the_accounts_off() {
    let mut runtime = writing();
    let project = main_of(&runtime).thread_row().expect("a thread");
    let project = project.project_id.clone();
    let mut config = config();
    config["settings"]["projectSettingsOverrides"][project]["providerInstances"]["codex"] =
        json!({"enabled": false});
    main_mut(&mut runtime).set_config(&config);
    settle(&mut runtime);
    type_in(&mut runtime, "Trim the wick");
    press(&mut runtime, "send");
    assert!(calls(&runtime, LAUNCH).is_empty());
    let why = main_of(&runtime).notice.clone().expect("a sentence");
    assert_eq!(why, "Provider for gpt-6 is unavailable.");
}

/// The words of the field after a prompt was held, `meanwhile` happened, the app quit and it
/// was started again.
fn words_after_a_quit_with_a_held_prompt(meanwhile: fn(&mut Runtime<App>)) -> String {
    let home = tempfile::tempdir().expect("a folder");
    let store = Store::new(home.path().join("app"));
    let kept_in = |runtime: &mut Runtime<App>| {
        main_mut(runtime).keep_unsent_of(&store, "server", true);
        settle(runtime);
    };
    let mut runtime = writing();
    let thread = main_of(&runtime).thread_id().expect("a new thread");
    let thread = thread.to_owned();
    kept_in(&mut runtime);
    type_in(&mut runtime, "Trim the wick");
    press(&mut runtime, "send");
    type_in(&mut runtime, "Next");
    let lost = Err(Refusal {
        tag: NOT_REACHED.to_owned(),
        text: "The connection broke.".to_owned(),
    });
    for (number, _) in calls(&runtime, LAUNCH) {
        answer(&mut runtime, number, lost.clone());
    }
    meanwhile(&mut runtime);
    // What a quit does.
    main_mut(&mut runtime).flush_unsent();
    drop(runtime);

    let mut runtime = scene("tools");
    kept_in(&mut runtime);
    // The new thread comes back once the list of the server has its project.
    let main = main_mut(&mut runtime);
    main.show_at_once(main.view.clone());
    main.open_thread(&thread);
    settle(&mut runtime);
    main_of(&runtime).draft_words()
}

#[test]
fn a_held_prompt_s_words_are_there_again_after_a_quit() {
    let words = words_after_a_quit_with_a_held_prompt(|_| {});
    assert_eq!(words, "Trim the wick\n\nNext");
}

#[test]
fn a_held_prompt_whose_message_was_closed_stays_gone_after_a_quit() {
    let words = words_after_a_quit_with_a_held_prompt(|runtime| {
        let elements = runtime.elements();
        let mut paths = elements.iter().map(|one| one.path.as_str());
        let button = paths.find(|path| path.ends_with("action:Restore prompt"));
        let message = button.and_then(|path| {
            let mut parts = path.split('/');
            parts.find(|part| part.starts_with("notice-"))
        });
        let close = format!("{}/close", message.expect("the message"));
        press(runtime, &close);
    });
    assert_eq!(words, "Next");
}

#[test]
fn a_held_prompt_keeps_its_button_when_the_server_is_paired_again() {
    let mut runtime = writing();
    type_in(&mut runtime, "Trim the wick");
    press(&mut runtime, "send");
    type_in(&mut runtime, "Next");
    let lost = Err(Refusal {
        tag: NOT_REACHED.to_owned(),
        text: "The connection broke.".to_owned(),
    });
    for (number, _) in calls(&runtime, LAUNCH) {
        answer(&mut runtime, number, lost.clone());
    }
    runtime.update(|app, _| app.replace_scripted());
    settle(&mut runtime);

    let held = "A background prompt could not be sent";
    let said = titles(&runtime);
    assert_eq!(
        said.iter().filter(|one| *one == held).count(),
        1,
        "{said:?}"
    );
    main_mut(&mut runtime).draft.replace_text("");
    settle(&mut runtime);
    press_in_notice(&mut runtime, held, "Restore prompt");
    assert_eq!(main_of(&runtime).draft.text, "Trim the wick");
}

#[test]
fn the_words_come_back_in_the_pane_they_were_sent_from() {
    let mut runtime = scene("beside-streaming");
    let left = main_of(&runtime).pane_of("t1").expect("a pane");
    let right = main_of(&runtime).pane_of("t3").expect("a pane");
    main_mut(&mut runtime).focus_pane(right);
    choose_two(&mut runtime);
    let draft = main_of(&runtime).thread_id().expect("a draft").to_owned();
    assert_eq!(main_of(&runtime).pane_of(&draft), Some(right));
    main_mut(&mut runtime).draft.replace_text("Trim the wick");
    runtime.update(|app, tx| app.main_mut().expect("the main screen").send(tx));
    settle(&mut runtime);
    no_commands(&mut runtime);
    let launches = calls(&runtime, LAUNCH);
    assert_eq!(launches.len(), 2);

    main_mut(&mut runtime).focus_pane(left);
    settle(&mut runtime);
    for (number, _) in &launches {
        answer(&mut runtime, *number, refused("No room."));
    }
    assert_eq!(main_of(&runtime).thread_id(), Some("t1"));
    assert_eq!(main_of(&runtime).draft.text, "");
    let words = main_mut(&mut runtime).in_pane(right, |main| main.draft.text.clone());
    assert_eq!(words.as_deref(), Some("Trim the wick"));
}
