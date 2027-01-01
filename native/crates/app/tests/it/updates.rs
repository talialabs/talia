//! Updating a server and the agents' programs, against a made-up server: nothing here runs an
//! installer. The one test with a real server only asks what it refuses.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use rune::{Env, Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use talia_native::app::settings::Page;
use talia_native::app::{App, poll};
use talia_native::updates_scenes::{config, installation};
use talia_native::usage_scenes::sessions_asked;
use talia_native::{SIZE, host_with, scenes};
use talia_native_client::attached::{File, Source};
use talia_native_client::connection::{State, WayOut};
use talia_native_client::updates::install;
use talia_native_client::updates::{
    UPDATE_PROVIDER, UPDATE_SERVER, UPDATE_SERVER_PROGRESS, may_maintain, provider_payload,
    server_payload, words,
};
use talia_native_client::usage::SESSION;
use talia_native_client::{Action, Call, Event, Follow, News, Refusal, Store};
use talia_native_testing::{Home, Server};

use crate::server::until;
use crate::window::{actions, main_of, toast, toasted};
use crate::{FRAME, enter, scene, scene_timed, settle};

pub(crate) fn label(runtime: &Runtime<App>, key: &str) -> Option<String> {
    let elements = runtime.elements();
    let element = elements
        .iter()
        .find(|one| one.key.as_deref() == Some(key))?;
    element.label.clone()
}

pub(crate) fn says(runtime: &Runtime<App>, words: &str) -> bool {
    let elements = runtime.elements();
    elements.iter().any(|one| {
        one.label
            .as_deref()
            .is_some_and(|label| label.contains(words))
    })
}

pub(crate) fn press(runtime: &mut Runtime<App>, key: &str) {
    runtime.click(key);
    settle(runtime);
}

/// The press on the server's page.
fn update_server(runtime: &mut Runtime<App>) {
    runtime.update(|app, _| app.main_mut().expect("main").update_server());
    settle(runtime);
}

pub(crate) fn hear(runtime: &mut Runtime<App>, event: Event) {
    runtime.update(|app, _| app.main_mut().expect("main").heard(event));
    settle(runtime);
}

/// The number of the last stream of `method` that was asked for.
pub(crate) fn followed(runtime: &Runtime<App>, method: &str) -> Option<(u64, Follow)> {
    actions(runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Follow { number, follow } if follow.method == method => {
                Some((*number, follow.clone()))
            }
            _ => None,
        })
}

/// Every call of `method`, with its number.
pub(crate) fn called(runtime: &Runtime<App>, method: &str) -> Vec<(u64, Call)> {
    actions(runtime)
        .iter()
        .filter_map(|action| match action {
            Action::Call { number, call } if call.method == method => Some((*number, call.clone())),
            _ => None,
        })
        .collect()
}

pub(crate) fn says_to(runtime: &mut Runtime<App>, method: &str, value: Value) {
    let (number, _) = followed(runtime, method).expect("a stream");
    let news = News::Values(vec![value]);
    hear(runtime, Event::Streamed { number, news });
}

pub(crate) fn ready(version: &str, at: &str) -> Value {
    json!({"type": "ready", "payload": {"at": at, "environment": {"serverVersion": version}}})
}

/// Nothing has asked the server to change anything.
pub(crate) fn nothing_was_started(runtime: &Runtime<App>) -> bool {
    called(runtime, UPDATE_PROVIDER).is_empty()
        && called(runtime, "server.updateServer").is_empty()
        && followed(runtime, UPDATE_SERVER_PROGRESS).is_none()
}

#[test]
fn an_old_server_is_said_and_nothing_starts_by_itself() {
    let runtime = scene("update-server");
    // The sidebar has the arrow alone.
    assert_eq!(
        label(&runtime, "release").as_deref(),
        Some("Update 1 machine")
    );
    assert!(!says(&runtime, "Server update available"));
    assert!(!says(&runtime, "Agent update available"));
    assert!(nothing_was_started(&runtime));
}

#[test]
fn an_update_is_followed_until_the_new_version_is_ready() {
    let mut runtime = scene("update-server");
    update_server(&mut runtime);
    let (_, progress) = followed(&runtime, UPDATE_SERVER_PROGRESS).expect("the update");
    assert_eq!(progress.payload, json!({"targetVersion": "0.1.17"}));
    let (lifecycle, _) = followed(&runtime, "subscribeServerLifecycle").expect("the way back");
    assert_eq!(
        label(&runtime, "update-stage").as_deref(),
        Some("Downloading…")
    );
    // The old process says that it is ready, as it does to whoever starts to listen.
    says_to(
        &mut runtime,
        "subscribeServerLifecycle",
        ready("0.1.16", "a"),
    );
    let complete = json!({"type": "complete",
        "result": {"targetVersion": "0.1.17", "method": "respawn"}});
    says_to(&mut runtime, UPDATE_SERVER_PROGRESS, complete);
    assert_eq!(
        label(&runtime, "update-stage").as_deref(),
        Some("Restarting…")
    );
    // Still the old one.
    says_to(
        &mut runtime,
        "subscribeServerLifecycle",
        ready("0.1.16", "a"),
    );
    assert!(main_of(&runtime).updates.run().is_some());
    says_to(
        &mut runtime,
        "subscribeServerLifecycle",
        ready("0.1.17", "b"),
    );
    assert!(main_of(&runtime).updates.run().is_none());
    assert_eq!(
        toasted(&runtime),
        toast("This machine server updated", "Reconnected on t3@0.1.17.")
    );
    assert!(
        actions(&runtime)
            .iter()
            .any(|one| matches!(one, Action::Unfollow { number } if *number == lifecycle))
    );
}

#[test]
fn a_connection_lost_while_the_server_restarts_is_not_a_failure() {
    let mut runtime = scene("update-running");
    let (number, _) = followed(&runtime, UPDATE_SERVER_PROGRESS).expect("the update");
    let broke = Refusal {
        tag: talia_native_client::NOT_REACHED.to_owned(),
        text: "The connection broke before the server answered.".to_owned(),
    };
    let news = News::Ended(Some(broke));
    hear(&mut runtime, Event::Streamed { number, news });
    assert_eq!(
        label(&runtime, "update-stage").as_deref(),
        Some("Restarting…")
    );
    says_to(
        &mut runtime,
        "subscribeServerLifecycle",
        ready("0.1.17", "b"),
    );
    assert!(main_of(&runtime).updates.run().is_none());
}

/// talia says another version than its own, which the app asked for, and which of its updates it
/// is before the answer that is lost here.
#[test]
fn an_update_of_talia_whose_answer_was_lost_ends_with_the_word_on_that_update() {
    let lifecycle = "subscribeServerLifecycle";
    let told = |at: &str, id: &str, status: &str| {
        let mut ready = ready("0.1.17", at);
        ready["payload"]["updateOutcome"] = json!({"id": id, "fromVersion": "0.1.17",
            "targetVersion": "0.1.17", "status": status, "reason": "It did not start."});
        ready
    };
    for status in ["committed", "rolled-back"] {
        let mut runtime = scene("update-server");
        runtime.update(|app, _| {
            let mut config = config("boot-service");
            config["environment"]["serverVersion"] = json!("talia 0.4.0 (0.5.0 is ready)");
            app.main_mut().expect("main").set_config(&config);
        });
        settle(&mut runtime);
        update_server(&mut runtime);
        // With the end of an update from before.
        says_to(&mut runtime, lifecycle, told("a", "older", "committed"));
        for stage in ["downloading", "installing"] {
            let progress = json!({"type": "progress", "stage": stage,
                "updateId": "this", "targetVersion": "0.1.17"});
            says_to(&mut runtime, UPDATE_SERVER_PROGRESS, progress);
        }
        let (number, _) = followed(&runtime, UPDATE_SERVER_PROGRESS).expect("the update");
        let broke = Refusal {
            tag: talia_native_client::NOT_REACHED.to_owned(),
            text: "The connection broke before the server answered.".to_owned(),
        };
        let news = News::Ended(Some(broke));
        hear(&mut runtime, Event::Streamed { number, news });
        // Neither that nor another process ends the wait.
        for at in ["a", "b"] {
            says_to(&mut runtime, lifecycle, told(at, "older", "committed"));
            says_to(&mut runtime, lifecycle, ready("0.1.17", at));
            assert_eq!(
                label(&runtime, "update-stage").as_deref(),
                Some("Restarting…")
            );
        }
        says_to(&mut runtime, lifecycle, told("c", "this", status));
        if status == "committed" {
            assert!(main_of(&runtime).updates.run().is_none());
            let title = toasted(&runtime).map(|(title, _)| title);
            assert_eq!(title.as_deref(), Some("This machine server updated"));
        } else {
            assert!(says(&runtime, "It did not start."));
        }
    }
}

thread_local! {
    static PASSED: Cell<i64> = const { Cell::new(0) };
}

fn pass(runtime: &mut Runtime<App>, wait: i64) {
    PASSED.set(PASSED.get() + wait);
    runtime.update(|app, tx| {
        poll(app, 0.0, tx);
    });
    settle(runtime);
}

#[test]
fn a_server_that_does_not_come_back_is_said_after_half_an_hour() {
    let mut runtime = scene_timed("update-running", || scenes::NOW + PASSED.get());
    let complete = json!({"type": "complete",
        "result": {"targetVersion": "0.1.17", "method": "respawn"}});
    says_to(&mut runtime, UPDATE_SERVER_PROGRESS, complete);
    pass(&mut runtime, 0);
    pass(&mut runtime, 31 * 60 * 1000);
    assert!(
        main_of(&runtime)
            .updates
            .run()
            .is_some_and(|run| run.failed.is_none())
    );
    pass(&mut runtime, 2 * 60 * 1000);
    let why = "Could not confirm that the server resumed on t3@0.1.17. Reconnect to check the \
               update outcome.";
    assert_eq!(
        toasted(&runtime),
        toast("This machine server update failed", why)
    );
}

#[test]
fn a_failed_update_says_why_and_can_be_tried_again_or_put_away() {
    let mut runtime = scene("update-failed");
    let why = "Server update failed: The download did not finish.";
    assert_eq!(
        toasted(&runtime),
        toast("This machine server update failed", why)
    );
    assert!(says(&runtime, why));
    let before = followed(&runtime, UPDATE_SERVER_PROGRESS)
        .expect("the first")
        .0;
    press(&mut runtime, "retry-update");
    let after = followed(&runtime, UPDATE_SERVER_PROGRESS).expect("again").0;
    assert_ne!(before, after);
    assert_eq!(
        label(&runtime, "update-stage").as_deref(),
        Some("Downloading…")
    );

    let mut runtime = scene("update-failed");
    press(&mut runtime, "dismiss-update");
    assert!(main_of(&runtime).updates.run().is_none());
    assert_eq!(
        label(&runtime, "release").as_deref(),
        Some("Update 1 machine")
    );
}

#[test]
fn a_server_that_cannot_update_itself_gives_the_command() {
    let mut runtime = scene("update-copy");
    runtime.update(|app, _| app.main_mut().expect("main").open_settings(Page::About));
    settle(&mut runtime);
    assert!(runtime.find("about-update-server").is_none());
    assert_eq!(
        label(&runtime, "about-copy-update").as_deref(),
        Some("Copy relaunch command")
    );
    press(&mut runtime, "about-copy-update");
    assert_eq!(
        toasted(&runtime).map(|(title, _)| title).as_deref(),
        Some("Relaunch command copied")
    );
    assert!(nothing_was_started(&runtime));
}

#[test]
fn a_desktop_app_is_asked_about_first() {
    let mut runtime = scene_timed("update-desktop", || scenes::NOW + PASSED.get());
    assert!(runtime.find("update-question").is_some());
    assert!(nothing_was_started(&runtime));
    press(&mut runtime, "update-question-cancel");
    assert!(nothing_was_started(&runtime));
    update_server(&mut runtime);
    // Time to read it.
    PASSED.set(PASSED.get() + 600);
    crate::threads::wait_out_a_double_click(&mut runtime);
    press(&mut runtime, "update-question-confirm");
    assert!(followed(&runtime, UPDATE_SERVER_PROGRESS).is_some());
}

#[test]
fn a_desktop_app_is_told_to_install_and_told_again_if_it_comes_back_old() {
    let mut runtime = scene("update-desktop");
    crate::threads::wait_out_a_double_click(&mut runtime);
    press(&mut runtime, "update-question-confirm");
    says_to(
        &mut runtime,
        "subscribeServerLifecycle",
        ready("0.1.16", "a"),
    );
    let complete = json!({"type": "complete", "result": {"targetVersion": "0.1.17",
        "method": "desktop-app", "desktopUpdateToken": "prepared"}});
    says_to(&mut runtime, UPDATE_SERVER_PROGRESS, complete);
    let commits = called(&runtime, "server.commitDesktopUpdate");
    assert_eq!(commits.len(), 1);
    assert_eq!(commits[0].1.payload, json!({"requestId": "prepared"}));
    says_to(
        &mut runtime,
        "subscribeServerLifecycle",
        ready("0.1.16", "b"),
    );
    assert_eq!(called(&runtime, "server.commitDesktopUpdate").len(), 2);
    says_to(
        &mut runtime,
        "subscribeServerLifecycle",
        ready("0.1.17", "c"),
    );
    assert_eq!(
        toasted(&runtime),
        toast(
            "This machine server updated",
            "Desktop app relaunched on 0.1.17."
        )
    );
}

#[test]
fn a_session_without_the_right_cannot_press() {
    let mut runtime = scene("tools");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.set_config(&config("respawn"));
    });
    let session = json!({"authenticated": true, "permissions": []});
    for number in sessions_asked(main_of(&runtime)) {
        let file = Ok(File {
            bytes: session.to_string().into_bytes().into(),
            decoded: None,
        });
        hear(&mut runtime, Event::Fetched { number, file });
    }
    runtime.update(|app, _| app.main_mut().expect("main").update_server());
    assert!(nothing_was_started(&runtime));
    assert!(main_of(&runtime).updates.run().is_none());
}

#[test]
fn the_about_page_names_both_versions_and_updates_the_server() {
    let mut runtime = scene("update-about");
    assert_eq!(main_of(&runtime).settings_page(), Some(Page::About));
    press(&mut runtime, "about-update-server");
    assert!(followed(&runtime, UPDATE_SERVER_PROGRESS).is_some());
}

#[test]
fn a_program_is_updated_by_a_press_and_its_end_is_said() {
    let mut runtime = scene("update-providers");
    assert!(nothing_was_started(&runtime));
    press(&mut runtime, "provider-update-run");
    let calls = called(&runtime, UPDATE_PROVIDER);
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].1.payload,
        json!({"provider": "claudeAgent", "instanceId": "claudeAgent"})
    );
    // A second press while it runs asks nothing.
    press(&mut runtime, "provider-update-run");
    assert_eq!(called(&runtime, UPDATE_PROVIDER).len(), 1);
    let providers = |state: Value| {
        let mut config = config("respawn");
        config["providers"][0]["updateState"] = state;
        json!({"type": "providerStatuses", "payload": {"providers": config["providers"]}})
    };
    let at = "2026-12-21T12:01:00.000Z";
    let running = providers(
        json!({"status": "running", "startedAt": at, "finishedAt": null,
        "message": "Downloading 2.2.0", "output": null}),
    );
    runtime.update(|app, _| app.main_mut().expect("main").configured(&running));
    settle(&mut runtime);
    assert!(says(&runtime, "Downloading 2.2.0"));
    assert!(says(&runtime, "Updating Claude"));
    let done = providers(
        json!({"status": "succeeded", "startedAt": at, "finishedAt": at,
        "message": null, "output": null}),
    );
    runtime.update(|app, _| app.main_mut().expect("main").configured(&done));
    let number = calls[0].0;
    hear(
        &mut runtime,
        Event::Answered {
            number,
            answer: Ok(json!({"providers": []})),
        },
    );
    assert!(says(&runtime, "Claude updated: v2.1.0"));
}

#[test]
fn a_refused_program_update_is_said() {
    let mut runtime = scene("update-providers");
    press(&mut runtime, "provider-update-run");
    let number = called(&runtime, UPDATE_PROVIDER)[0].0;
    let refusal = Refusal {
        tag: "ServerProviderUpdateError".to_owned(),
        text: json!({"provider": "claudeAgent", "reason": "Threads are at work."}).to_string(),
    };
    hear(
        &mut runtime,
        Event::Answered {
            number,
            answer: Err(refusal),
        },
    );
    assert_eq!(
        toasted(&runtime),
        toast(
            "Could not update Claude",
            "Provider update failed for claudeAgent: Threads are at work."
        )
    );
}

#[test]
fn a_failed_installer_shows_what_it_printed() {
    let mut runtime = scene("update-provider-failed");
    assert!(says(&runtime, "The update command exited with code 1."));
    assert!(says(&runtime, "npm error permission denied"));
    // The pill of the sidebar, which the settings page covers, put away, stays away.
    runtime.update(|app, _| app.main_mut().expect("main").close_settings());
    settle(&mut runtime);
    press(&mut runtime, "dismiss-update-pill");
    assert!(runtime.find("update-pill").is_none());
}

#[test]
fn update_all_asks_for_each_and_says_how_it_went() {
    let mut runtime = scene("update-providers");
    press(&mut runtime, "settings-back");
    press(&mut runtime, "update-all");
    let calls = called(&runtime, UPDATE_PROVIDER);
    assert_eq!(calls.len(), 1);
    let number = calls[0].0;
    let answer = json!({"providers": [{"instanceId": "claudeAgent", "driver": "claudeAgent",
        "updateState": {"status": "succeeded", "message": null}}]});
    hear(
        &mut runtime,
        Event::Answered {
            number,
            answer: Ok(answer),
        },
    );
    assert_eq!(
        toasted(&runtime),
        toast(
            "Provider updated",
            "New sessions will use the updated provider."
        )
    );
}

#[test]
fn a_server_of_another_protocol_ends_the_wait_at_once() {
    let mut runtime = scene("update-running");
    let complete = json!({"type": "complete",
        "result": {"targetVersion": "0.1.17", "method": "respawn"}});
    says_to(&mut runtime, UPDATE_SERVER_PROGRESS, complete);
    let why = "The server speaks another version of the protocol.";
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.view.connection = State::Blocked {
            reason: why.into(),
            way_out: WayOut::None,
        };
    });
    pass(&mut runtime, 0);
    let run = main_of(&runtime).updates.run().expect("the update");
    assert_eq!(run.failed.as_deref(), Some(why));
}

#[test]
fn a_session_that_could_not_be_read_is_read_again() {
    let mut runtime = scene_timed("tools", || scenes::NOW + PASSED.get());
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.set_config(&config("respawn"));
    });
    let asked = |runtime: &Runtime<App>| sessions_asked(main_of(runtime));
    let before = asked(&runtime);
    assert!(!before.is_empty(), "the session is asked about");
    for &number in &before {
        let file = Err(Refusal {
            tag: talia_native_client::NOT_REACHED.to_owned(),
            text: "Not connected.".to_owned(),
        });
        hear(&mut runtime, Event::Fetched { number, file });
    }
    runtime.update(|app, _| app.open_updates());
    settle(&mut runtime);
    press(&mut runtime, "updates-skipped");
    assert!(says(&runtime, "Could not read what this session may do."));
    pass(&mut runtime, 0);
    pass(&mut runtime, 11_000);
    assert_eq!(asked(&runtime).len(), before.len() + 1);
}

/// Nothing has asked for a program to be installed or removed.
fn nothing_was_installed(runtime: &Runtime<App>) -> bool {
    [install::START, install::CANCEL, install::REMOVE]
        .iter()
        .all(|method| called(runtime, method).is_empty())
}

#[test]
fn a_program_is_installed_by_a_press_followed_and_cancelled() {
    let mut runtime = scene("update-install");
    assert!(says(&runtime, "Not installed (47 MB download)."));
    assert!(nothing_was_installed(&runtime));
    assert!(runtime.find("install-remove").is_none());
    press(&mut runtime, "install-start");
    press(&mut runtime, "install-start");
    let calls = called(&runtime, install::START);
    assert_eq!(calls.len(), 1, "one while it is under way");
    assert_eq!(calls[0].1.payload, json!({"instanceId": "antigravity"}));
    let (number, _) = calls[0].clone();
    let answer = Ok(installation("downloading"));
    hear(&mut runtime, Event::Answered { number, answer });
    says_to(
        &mut runtime,
        install::SUBSCRIBE,
        installation("downloading"),
    );
    assert!(says(
        &runtime,
        "Downloading Antigravity. 18.4 / 46.1 MB  40%"
    ));
    assert!(runtime.find("install-start").is_none());
    press(&mut runtime, "install-cancel");
    let cancelled = called(&runtime, install::CANCEL);
    assert_eq!(cancelled.len(), 1);
    assert_eq!(
        cancelled[0].1.payload,
        json!({"instanceId": "antigravity", "operationId": "install-1"})
    );
    let (number, _) = cancelled[0].clone();
    let answer = Ok(installation("cancelled"));
    hear(&mut runtime, Event::Answered { number, answer });
    says_to(&mut runtime, install::SUBSCRIBE, installation("failed"));
    assert!(says(&runtime, "There is not enough space on the disk."));
    assert_eq!(
        label(&runtime, "install-start").as_deref(),
        Some("Retry installation")
    );
}

#[test]
fn a_refused_installation_says_why() {
    let mut runtime = scene("update-install");
    press(&mut runtime, "install-start");
    let (number, _) = called(&runtime, install::START)[0].clone();
    let refusal = Refusal {
        tag: "ProviderSetupError".to_owned(),
        text: json!({"instanceId": "antigravity", "operation": "install",
            "detail": "Another installation is running."})
        .to_string(),
    };
    let answer = Err(refusal);
    hear(&mut runtime, Event::Answered { number, answer });
    assert_eq!(
        label(&runtime, "install-problem").as_deref(),
        Some("Another installation is running.")
    );
}

#[test]
fn a_runtime_is_removed_only_after_the_question() {
    let mut runtime = scene_timed("update-remove-runtime", || scenes::NOW + PASSED.get());
    assert!(runtime.find("remove-question").is_some());
    press(&mut runtime, "remove-question-cancel");
    assert!(runtime.find("remove-question").is_none());
    press(&mut runtime, "install-remove");
    let words = { runtime.elements().into_iter() }
        .find(|one| one.key.as_deref() == Some("remove-question-words"))
        .and_then(|one| one.accessible_name)
        .expect("its words");
    let kept = "Google sign-in and thread history are kept.";
    assert!(words.contains(kept), "{words}");
    // The second press of a double press has not read it.
    press(&mut runtime, "remove-question-confirm");
    crate::starts::press_beside(&mut runtime);
    assert!(runtime.find("remove-question").is_some());
    assert!(nothing_was_installed(&runtime));
    PASSED.set(PASSED.get() + 600);
    crate::threads::wait_out_a_double_click(&mut runtime);
    press(&mut runtime, "remove-question-confirm");
    let calls = called(&runtime, install::REMOVE);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].1.payload, json!({"instanceId": "antigravity"}));
}

/// The shortcuts of the app are heard above a modal question, so the app itself holds them back.
#[test]
fn no_key_reaches_the_page_beneath_the_removal_question() {
    let mut runtime = scene("update-remove-runtime");
    let rule = |command: &str, key: &str| {
        json!({"command": command, "shortcut": {"key": key, "metaKey": false, "ctrlKey": false,
            "shiftKey": false, "altKey": false, "modKey": true}})
    };
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        let mut config = main.server_config().value().clone();
        config["keybindings"] = json!([
            rule("sidebar.toggle", "b"),
            rule("commandPalette.toggle", "k"),
            rule("chat.new", "n"),
        ]);
        main.set_config(&config);
    });
    settle(&mut runtime);
    let before = actions(&runtime).len();
    let hidden = main_of(&runtime).sidebar_hidden;
    let mac = cfg!(target_os = "macos");
    let mods = Mods {
        cmd: true,
        ctrl: !mac,
        logo: mac,
        ..Mods::default()
    };
    for letter in ['b', 'k', 'n'] {
        let key = Key::Command(letter);
        runtime.key(KeyEvent { key, mods });
        settle(&mut runtime);
    }
    for _ in 0..3 {
        runtime.key(KeyEvent::from(Key::Tab));
        settle(&mut runtime);
        let focused = { runtime.elements().into_iter() }
            .find(|element| element.focused)
            .and_then(|element| element.key);
        assert!(
            focused
                .as_deref()
                .is_some_and(|key| key.contains("remove-question")),
            "{focused:?}"
        );
    }
    assert_eq!(main_of(&runtime).sidebar_hidden, hidden);
    assert!(main_of(&runtime).palette().is_none());
    assert_eq!(main_of(&runtime).settings_page(), Some(Page::Providers));
    assert_eq!(actions(&runtime).len(), before);
    assert!(runtime.find("remove-question").is_some());
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(runtime.find("remove-question").is_none());
    assert_eq!(main_of(&runtime).settings_page(), Some(Page::Providers));
    assert!(nothing_was_installed(&runtime));
}

#[test]
fn an_installation_is_followed_after_the_page_and_holds_the_restart() {
    let mut runtime = scene("update-installing");
    runtime.update(|app, _| app.main_mut().expect("main").close_settings());
    settle(&mut runtime);
    let (number, _) = followed(&runtime, install::SUBSCRIBE).expect("followed");
    let dropped = |runtime: &Runtime<App>| {
        { actions(runtime).iter() }
            .any(|one| matches!(one, Action::Unfollow { number: n } if *n == number))
    };
    assert!(!dropped(&runtime), "it runs");
    press(&mut runtime, "release");
    assert!(says(&runtime, "Waits for the installation of Antigravity"));
    press(&mut runtime, "updates-close");
    update_server(&mut runtime);
    assert!(nothing_was_started(&runtime), "the restart kills it");
    // Once it has ended and nobody looks at it, it is left alone.
    says_to(&mut runtime, install::SUBSCRIBE, installation("succeeded"));
    assert!(dropped(&runtime));
    update_server(&mut runtime);
    assert!(followed(&runtime, UPDATE_SERVER_PROGRESS).is_some());
}

#[test]
fn an_installation_nobody_looks_at_outlives_a_lost_connection() {
    let mut runtime = scene("update-installing");
    runtime.update(|app, _| app.main_mut().expect("main").close_settings());
    settle(&mut runtime);
    let (number, _) = followed(&runtime, install::SUBSCRIBE).expect("followed");
    let news = News::Again;
    hear(&mut runtime, Event::Streamed { number, news });
    assert!(
        !actions(&runtime)
            .iter()
            .any(|one| matches!(one, Action::Unfollow { number: n } if *n == number))
    );
    runtime.update(|app, _| app.open_updates());
    settle(&mut runtime);
    assert!(says(&runtime, "Waits for the installation of Antigravity"));
}

#[test]
fn the_answer_to_a_start_holds_until_the_stream_tells() {
    let mut runtime = scene("update-install");
    press(&mut runtime, "install-start");
    let (number, _) = called(&runtime, install::START)[0].clone();
    let answer = Ok(installation("downloading"));
    hear(&mut runtime, Event::Answered { number, answer });
    assert!(runtime.find("install-start").is_none(), "it runs");
    assert!(runtime.find("install-cancel").is_some());
}

#[test]
fn nothing_is_installed_while_the_server_is_updated() {
    let mut runtime = scene("update-install");
    runtime.update(|app, _| app.main_mut().expect("main").update_server());
    settle(&mut runtime);
    press(&mut runtime, "install-start");
    assert!(nothing_was_installed(&runtime));
    runtime.update(|app, _| app.main_mut().expect("main").update_provider("claudeAgent"));
    assert!(called(&runtime, UPDATE_PROVIDER).is_empty());
}

#[test]
fn a_grey_install_button_says_why() {
    let mut runtime = scene("update-install");
    runtime.update(|app, _| {
        app.main_mut().expect("main").view.connection = State::Waiting {
            failures: 3,
            reason: "gone".into(),
        };
    });
    settle(&mut runtime);
    assert_eq!(
        label(&runtime, "install-why").as_deref(),
        Some("Not connected to the server.")
    );
}

#[test]
fn a_removal_that_cannot_be_asked_for_says_so() {
    let mut runtime = scene("update-remove-runtime");
    runtime.update(|app, _| {
        app.main_mut().expect("main").view.connection = State::Waiting {
            failures: 3,
            reason: "gone".into(),
        };
    });
    settle(&mut runtime);
    crate::threads::wait_out_a_double_click(&mut runtime);
    press(&mut runtime, "remove-question-confirm");
    assert!(nothing_was_installed(&runtime));
    assert_eq!(
        label(&runtime, "install-problem").as_deref(),
        Some("Not connected to the server. Nothing was removed.")
    );
}

#[test]
fn a_slow_answer_is_not_called_a_lost_connection() {
    let mut runtime = scene("update-install");
    press(&mut runtime, "install-start");
    let (number, _) = called(&runtime, install::START)[0].clone();
    let slow = Refusal {
        tag: talia_native_client::NOT_REACHED.to_owned(),
        text: "The server did not confirm it in time.".to_owned(),
    };
    let answer = Err(slow);
    hear(&mut runtime, Event::Answered { number, answer });
    assert_eq!(
        label(&runtime, "install-problem").as_deref(),
        Some("The server did not answer. The installation may still be running.")
    );
}

#[test]
fn the_card_says_what_an_installer_runs_and_where_the_program_lies() {
    let mut runtime = scene("update-providers");
    let mut missing = config("respawn");
    missing["providers"][0]["installed"] = json!(false);
    missing["providers"][0]["setup"] = json!({"canAuthenticate": true, "canInstall": true});
    runtime.update(|app, _| app.main_mut().expect("main").set_config(&missing));
    settle(&mut runtime);
    let command = label(&runtime, "install-command").expect("the command");
    assert!(command.ends_with("curl -fsSL https://claude.ai/install.sh | bash"));
    let mut there = installation("succeeded");
    there["executablePath"] = json!("/home/keeper/.local/bin/claude");
    says_to(&mut runtime, install::SUBSCRIBE, there);
    assert_eq!(
        label(&runtime, "install-path").as_deref(),
        Some("/home/keeper/.local/bin/claude")
    );
}

/// What talia's own server says: who may update it, and that it never replaces itself. No
/// program is run: the provider that is asked for does not exist.
#[test]
fn the_real_server_says_who_may_update_and_refuses_what_it_cannot_do() {
    let home = Home::new();
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the configuration", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.server_config().loaded())
    });
    assert_eq!(main_of(&runtime).server_offer(), None, "the same version");

    let may = Rc::new(RefCell::new(None));
    let refused: Rc<RefCell<Vec<String>>> = Rc::default();
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        let sink = Rc::clone(&may);
        main.get_file(
            Source::Own(SESSION.to_owned()),
            |_| None,
            move |_, file| {
                let session = serde_json::from_slice(&file.expect("the session").bytes);
                *sink.borrow_mut() = Some(may_maintain(&session.expect("JSON")));
            },
        );
        for (method, payload) in [
            (UPDATE_SERVER, server_payload("0.1.17")),
            (UPDATE_PROVIDER, provider_payload("codex", "nobody", None)),
            (install::START, install::payload("nobody")),
        ] {
            let sink = Rc::clone(&refused);
            main.call(Call::change(method, payload), move |_, answer| {
                let said = answer.expect_err("talia cannot do it");
                sink.borrow_mut().push(words(&said));
            });
        }
    });
    let (asked, heard) = (Rc::clone(&may), Rc::clone(&refused));
    until(&mut runtime, "the answers", move |_| {
        asked.borrow().is_some() && heard.borrow().len() == 3
    });
    assert_eq!(*may.borrow(), Some(true));
    let mut said = refused.borrow().clone();
    said.sort();
    assert_eq!(
        said,
        [
            "Installation is not available for this provider instance.",
            "Provider update failed for codex: This provider does not support one-click updates.",
            "Server update failed: talia cannot update itself. Update it on the server machine.",
        ]
    );
    drop(runtime);
    tokio.block_on(server.kill());
}

fn now() -> i64 {
    scenes::NOW
}

// Review of 8c6c3a3f8: each asserts what is right, and fails there. The two with `interrupted()`
// are COULD: upstream's server at the pin was seen to close the socket (1001) without an `Exit`.

fn interrupted() -> Refusal {
    // What `rpc.rs` makes of an `Exit` whose cause is only an interrupt.
    Refusal {
        tag: String::new(),
        text: "The server interrupted the request.".to_owned(),
    }
}

#[test]
fn review_a_failure_goes_once_the_server_has_another_version() {
    let mut runtime = scene("update-failed");
    let mut new = config("respawn");
    new["environment"]["serverVersion"] = json!("0.1.17");
    runtime.update(|app, _| app.main_mut().expect("main").set_config(&new));
    settle(&mut runtime);
    assert!(main_of(&runtime).server_offer().is_none());
    assert!(!says(&runtime, "The download did not finish."));
}

#[test]
fn review_a_request_the_stopping_server_interrupts_is_a_restart() {
    let mut runtime = scene("update-running");
    let (number, _) = followed(&runtime, UPDATE_SERVER_PROGRESS).expect("the update");
    let news = News::Ended(Some(interrupted()));
    hear(&mut runtime, Event::Streamed { number, news });
    let stage = label(&runtime, "update-stage");
    assert_eq!(stage.as_deref(), Some("Restarting…"));
}

#[test]
fn review_the_way_back_is_followed_again_when_the_stopping_server_ends_it() {
    let mut runtime = scene("update-running");
    let complete = json!({"type": "complete",
        "result": {"targetVersion": "0.1.17", "method": "respawn"}});
    says_to(&mut runtime, UPDATE_SERVER_PROGRESS, complete);
    let (first, _) = followed(&runtime, "subscribeServerLifecycle").expect("the way back");
    let news = News::Ended(Some(interrupted()));
    hear(
        &mut runtime,
        Event::Streamed {
            number: first,
            news,
        },
    );
    // The new server is there and says so to whoever asks.
    says_to(
        &mut runtime,
        "subscribeServerLifecycle",
        ready("0.1.17", "b"),
    );
    assert!(
        main_of(&runtime).updates.run().is_none(),
        "still restarting"
    );
}

#[test]
fn review_the_half_hour_counts_from_the_restart_also_while_another_server_is_shown() {
    let mut runtime = scene_timed("update-running", || scenes::NOW + PASSED.get());
    let (number, _) = followed(&runtime, UPDATE_SERVER_PROGRESS).expect("the update");
    let complete = json!({"type": "complete",
        "result": {"targetVersion": "0.1.17", "method": "respawn"}});
    let news = News::Values(vec![complete]);
    // A parked server hears its events and has no tick.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.heard(Event::Streamed { number, news });
    });
    PASSED.set(PASSED.get() + 40 * 60 * 1000);
    pass(&mut runtime, 0);
    let run = main_of(&runtime).updates.run().expect("the update");
    assert!(run.failed.is_some(), "a new half hour begins");
}

#[test]
fn review_a_server_is_not_restarted_under_an_installer() {
    let mut runtime = scene("update-server");
    let mut busy = config("respawn");
    busy["providers"][0]["updateState"] = json!({"status": "running",
        "startedAt": "2026-12-21T12:00:00.000Z", "finishedAt": null,
        "message": "Running npm install", "output": null});
    runtime.update(|app, _| app.main_mut().expect("main").set_config(&busy));
    settle(&mut runtime);
    assert!(says(&runtime, "Updating Claude"));
    update_server(&mut runtime);
    assert!(nothing_was_started(&runtime), "the restart kills it");
}

#[test]
fn review_the_second_press_of_a_double_press_does_not_answer_the_question() {
    let mut runtime = scene("update-desktop");
    press(&mut runtime, "update-question-cancel");
    update_server(&mut runtime);
    assert!(runtime.find("update-question").is_some());
    runtime.key(rune::KeyEvent::from(rune::Key::Enter));
    settle(&mut runtime);
    assert!(nothing_was_started(&runtime), "nobody read the question");
}

#[test]
fn review_what_an_installer_printed_is_plain_short_and_has_its_error() {
    let shown = |output: String| {
        let mut runtime = scene("update-provider-failed");
        let mut failed = config("respawn");
        failed["providers"][0]["updateState"] = json!({"status": "failed",
            "startedAt": "2026-12-21T12:00:00.000Z", "finishedAt": "2026-12-21T12:00:00.000Z",
            "message": "Update command exited with code 1.", "output": output});
        runtime.update(|app, _| app.main_mut().expect("main").set_config(&failed));
        settle(&mut runtime);
        label(&runtime, "provider-update-output").expect("the output")
    };
    let mut wrong = Vec::new();
    if shown("\u{1b}[31mno\u{1b}[0m".to_owned()).contains('\u{1b}') {
        wrong.push("escape sequences");
    }
    // A progress bar has no line ends.
    if shown("50%\r".repeat(2_400)).len() > 4_000 {
        wrong.push("one line of 9600 characters");
    }
    // The server puts what went to stderr first.
    let both = format!(
        "npm error code EACCES\n\n{}",
        "added a package\n".repeat(20)
    );
    if !shown(both).contains("EACCES") {
        wrong.push("the error is cut off");
    }
    assert_eq!(wrong, Vec::<&str>::new());
}

#[test]
fn review_without_a_connection_nothing_can_be_pressed() {
    let mut runtime = scene("update-server");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.view.connection = State::Waiting {
            failures: 3,
            reason: "gone".into(),
        };
    });
    settle(&mut runtime);
    update_server(&mut runtime);
    assert!(nothing_was_started(&runtime));
}

#[test]
fn review_an_installer_that_may_still_run_is_not_said_to_have_failed() {
    let mut runtime = scene("update-providers");
    press(&mut runtime, "provider-update-run");
    let number = called(&runtime, UPDATE_PROVIDER)[0].0;
    let broke = Refusal {
        tag: talia_native_client::NOT_REACHED.to_owned(),
        text: "The connection broke before the server answered.".to_owned(),
    };
    let answer = Err(broke);
    hear(&mut runtime, Event::Answered { number, answer });
    let title = toasted(&runtime).map(|(title, _)| title);
    assert_ne!(title.as_deref(), Some("Could not update Claude"));
}

#[test]
fn review_update_all_leaves_out_a_program_whose_update_was_just_asked_for() {
    let mut runtime = scene("update-providers");
    let mut two = config("respawn");
    let mut work = two["providers"][0].clone();
    work["instanceId"] = json!("claude_work");
    two["providers"].as_array_mut().expect("a list").push(work);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.set_config(&two);
        main.update_provider("claude_work");
        main.update_all_providers();
    });
    assert_eq!(called(&runtime, UPDATE_PROVIDER).len(), 1);
}
