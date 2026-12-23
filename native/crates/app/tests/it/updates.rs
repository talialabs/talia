//! Updating a server and the agents' programs, against a made-up server: nothing here runs an
//! installer. The one test with a real server only asks what it refuses.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use rune::{Env, Runtime};
use serde_json::{Value, json};
use talia_native::app::settings::Page;
use talia_native::app::{App, poll};
use talia_native::updates_scenes::config;
use talia_native::{SIZE, host_with, scenes};
use talia_native_client::attached::{File, Source};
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

fn label(runtime: &Runtime<App>, key: &str) -> Option<String> {
    let elements = runtime.elements();
    let element = elements
        .iter()
        .find(|one| one.key.as_deref() == Some(key))?;
    element.label.clone()
}

fn says(runtime: &Runtime<App>, words: &str) -> bool {
    let elements = runtime.elements();
    elements.iter().any(|one| {
        one.label
            .as_deref()
            .is_some_and(|label| label.contains(words))
    })
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    runtime.click(key);
    settle(runtime);
}

fn hear(runtime: &mut Runtime<App>, event: Event) {
    runtime.update(|app, _| app.main_mut().expect("main").heard(event));
    settle(runtime);
}

/// The number of the last stream of `method` that was asked for.
fn followed(runtime: &Runtime<App>, method: &str) -> Option<(u64, Follow)> {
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
fn called(runtime: &Runtime<App>, method: &str) -> Vec<(u64, Call)> {
    actions(runtime)
        .iter()
        .filter_map(|action| match action {
            Action::Call { number, call } if call.method == method => Some((*number, call.clone())),
            _ => None,
        })
        .collect()
}

fn says_to(runtime: &mut Runtime<App>, method: &str, value: Value) {
    let (number, _) = followed(runtime, method).expect("a stream");
    let news = News::Values(vec![value]);
    hear(runtime, Event::Streamed { number, news });
}

fn ready(version: &str, at: &str) -> Value {
    json!({"type": "ready", "payload": {"at": at, "environment": {"serverVersion": version}}})
}

/// Nothing has asked the server to change anything.
fn nothing_was_started(runtime: &Runtime<App>) -> bool {
    called(runtime, UPDATE_PROVIDER).is_empty()
        && called(runtime, "server.updateServer").is_empty()
        && followed(runtime, UPDATE_SERVER_PROGRESS).is_none()
}

#[test]
fn an_old_server_is_said_and_nothing_starts_by_itself() {
    let runtime = scene("update-server");
    assert_eq!(
        label(&runtime, "update-server").as_deref(),
        Some("Update to 0.1.17")
    );
    assert!(says(&runtime, "Server update available"));
    assert!(says(&runtime, "Agent update available: Claude"));
    assert!(nothing_was_started(&runtime));
}

#[test]
fn an_update_is_followed_until_the_new_version_is_ready() {
    let mut runtime = scene("update-server");
    press(&mut runtime, "update-server");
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
        label(&runtime, "update-server").as_deref(),
        Some("Update to 0.1.17")
    );
}

#[test]
fn a_server_that_cannot_update_itself_gives_the_command() {
    let mut runtime = scene("update-copy");
    assert!(runtime.find("update-server").is_none());
    assert_eq!(
        label(&runtime, "copy-update").as_deref(),
        Some("Copy relaunch command")
    );
    press(&mut runtime, "copy-update");
    assert_eq!(
        toasted(&runtime).map(|(title, _)| title).as_deref(),
        Some("Relaunch command copied")
    );
    assert!(nothing_was_started(&runtime));
}

#[test]
fn a_desktop_app_is_asked_about_first() {
    let mut runtime = scene("update-desktop");
    assert!(runtime.find("update-question").is_some());
    assert!(nothing_was_started(&runtime));
    press(&mut runtime, "update-question-cancel");
    assert!(nothing_was_started(&runtime));
    press(&mut runtime, "update-server");
    press(&mut runtime, "update-question-confirm");
    assert!(followed(&runtime, UPDATE_SERVER_PROGRESS).is_some());
}

#[test]
fn a_desktop_app_is_told_to_install_and_told_again_if_it_comes_back_old() {
    let mut runtime = scene("update-desktop");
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
    let asked = actions(&runtime).iter().rev().find_map(|one| match one {
        Action::Fetch {
            number,
            source: Source::Own(_),
            ..
        } => Some(*number),
        _ => None,
    });
    let session = json!({"authenticated": true, "permissions": []});
    let file = Ok(File {
        bytes: session.to_string().into_bytes().into(),
        decoded: None,
    });
    let number = asked.expect("the session is asked about");
    hear(&mut runtime, Event::Fetched { number, file });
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
        asked.borrow().is_some() && heard.borrow().len() == 2
    });
    assert_eq!(*may.borrow(), Some(true));
    let mut said = refused.borrow().clone();
    said.sort();
    assert_eq!(
        said,
        [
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
