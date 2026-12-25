//! The arrow at the foot of the sidebar and its window, against a made-up server.

use std::cell::Cell;

use rune::{Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::everything::{Sign, What};
use talia_native::scenes;
use talia_native::updates_scenes::config;
use talia_native_client::releases::Newer;
use talia_native_client::updates::{UPDATE_PROVIDER, UPDATE_SERVER_PROGRESS};
use talia_native_client::{Event, News, Refusal};

use crate::updater_folder::set_to_work;
use crate::updates::{
    called, followed, hear, label, nothing_was_started, press, ready, says, says_to,
};
use crate::window::main_of;
use crate::{scene, scene_timed, settle};

fn has(runtime: &Runtime<App>, key: &str) -> bool {
    runtime.find(key).is_some()
}

/// The program's installer ends, and the server says so with its next configuration.
fn program_ends(runtime: &mut Runtime<App>, state: &Value) {
    let (number, _) = *called(runtime, UPDATE_PROVIDER).last().expect("asked for");
    let answer = json!({"providers": [{"instanceId": "claudeAgent", "driver": "claudeAgent",
        "updateState": state}]});
    let answer = Ok(answer);
    hear(runtime, Event::Answered { number, answer });
}

#[test]
fn the_arrow_opens_the_window_and_starts_nothing() {
    let mut runtime = scene("update-server");
    assert!(!has(&runtime, "updates-card"));
    press(&mut runtime, "release");
    assert_eq!(
        label(&runtime, "updates-card").as_deref(),
        Some("Update 1 machine?")
    );
    let plan = runtime.state.everything();
    assert_eq!(plan.rows.len(), 1);
    assert_eq!(plan.rows[0].what, Some(What::Server));
    assert_eq!(plan.rows[0].to.as_deref(), Some("0.1.17"));
    assert_eq!(plan.rows[0].programs, ["Claude"]);
    assert!(says(&runtime, "Claude"));
    assert!(nothing_was_started(&runtime));
    // What was heard long ago is asked again.
    assert_eq!(called(&runtime, "server.refreshProviders").len(), 1);
    press(&mut runtime, "updates-close");
    assert!(!has(&runtime, "updates-card"));
    assert!(nothing_was_started(&runtime));
}

#[test]
fn escape_closes_the_window() {
    let mut runtime = scene("update-server");
    press(&mut runtime, "release");
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(!has(&runtime, "updates-card"));
    assert!(nothing_was_started(&runtime));
}

#[test]
fn a_machine_gets_its_programs_first_and_then_its_server() {
    let mut runtime = scene("update-server");
    press(&mut runtime, "release");
    press(&mut runtime, "updates-go");
    assert_eq!(called(&runtime, UPDATE_PROVIDER).len(), 1);
    assert!(followed(&runtime, UPDATE_SERVER_PROGRESS).is_none());
    assert_eq!(
        label(&runtime, "release").as_deref(),
        Some("0 of 1 updated")
    );
    // A second press on "Update" is not a second run: the window has none any more.
    assert!(!has(&runtime, "updates-go"));

    program_ends(
        &mut runtime,
        &json!({"status": "succeeded", "message": null}),
    );
    let (_, progress) = followed(&runtime, UPDATE_SERVER_PROGRESS).expect("the server's");
    assert_eq!(progress.payload, json!({"targetVersion": "0.1.17"}));
    says_to(
        &mut runtime,
        "subscribeServerLifecycle",
        ready("0.1.16", "a"),
    );
    let complete = json!({"type": "complete",
        "result": {"targetVersion": "0.1.17", "method": "respawn"}});
    says_to(&mut runtime, UPDATE_SERVER_PROGRESS, complete);
    says_to(
        &mut runtime,
        "subscribeServerLifecycle",
        ready("0.1.17", "b"),
    );
    assert!(main_of(&runtime).updates.run().is_none());
    assert_eq!(
        label(&runtime, "release").as_deref(),
        Some("Everything is updated")
    );
    assert!(says(&runtime, "1 of 1 updated"));
    press(&mut runtime, "updates-close");
    assert!(runtime.state.everything.run().is_none());
}

#[test]
fn a_run_goes_on_while_a_server_is_added() {
    let mut runtime = scene("update-server");
    runtime.update(|app, _| app.name_scripted("env-desk"));
    settle(&mut runtime);
    press(&mut runtime, "release");
    press(&mut runtime, "updates-go");
    press(&mut runtime, "updates-close");
    runtime.update(|app, _| app.add_machine());
    settle(&mut runtime);
    assert!(runtime.state.main().is_none());
    let run = runtime.state.everything.run().expect("a run");
    assert!(run.is_open() && !run.has_failed(), "{run:?}");
}

/// No agent works when the run begins, by `button`. One that begins while the machine's programs are
/// updated is not interrupted by its server.
fn begun_while_quiet(button: &str) {
    thread_local!(static PASSED: Cell<i64> = const { Cell::new(0) });
    PASSED.set(0);
    let mut runtime = scene_timed("update-server", || scenes::NOW + PASSED.get());
    if button == "updates-go" {
        runtime.update(|app, _| set_to_work(app, false));
    }
    press(&mut runtime, "release");
    press(&mut runtime, button);
    runtime.update(|app, _| set_to_work(app, false));
    settle(&mut runtime);
    PASSED.set(6_000);
    settle(&mut runtime);
    assert_eq!(called(&runtime, UPDATE_PROVIDER).len(), 1);

    runtime.update(|app, _| {
        set_to_work(app, true);
        app.open_updates();
    });
    let done = json!({"status": "succeeded", "message": null});
    program_ends(&mut runtime, &done);
    assert!(followed(&runtime, UPDATE_SERVER_PROGRESS).is_none());
    assert!(says(&runtime, "Waits for its agents…"));
    runtime.update(|app, _| set_to_work(app, false));
    settle(&mut runtime);
    assert!(followed(&runtime, UPDATE_SERVER_PROGRESS).is_some());
}

#[test]
fn no_server_restarts_under_an_agent_that_the_window_did_not_show() {
    begun_while_quiet("updates-when-done");
    begun_while_quiet("updates-go");
}

#[test]
fn the_window_of_a_run_says_what_it_does() {
    let runtime = scene("updates-window-running");
    assert_eq!(
        label(&runtime, "updates-card").as_deref(),
        Some("Updating…")
    );
    assert!(says(&runtime, "0 of 1 updated"));
}

#[test]
fn what_failed_says_why_and_can_be_tried_again_or_put_away() {
    let mut runtime = scene("update-server");
    press(&mut runtime, "release");
    press(&mut runtime, "updates-go");
    program_ends(
        &mut runtime,
        &json!({"status": "succeeded", "message": null}),
    );
    let (number, _) = followed(&runtime, UPDATE_SERVER_PROGRESS).expect("the server's");
    let refusal = Refusal {
        tag: "ServerSelfUpdateError".to_owned(),
        text: json!({"reason": "The download did not finish."}).to_string(),
    };
    let news = News::Ended(Some(refusal));
    hear(&mut runtime, Event::Streamed { number, news });
    assert_eq!(
        label(&runtime, "updates-card").as_deref(),
        Some("Not everything was updated")
    );
    assert!(says(&runtime, "The download did not finish."));
    press(&mut runtime, "updates-go");
    let run = runtime.state.everything.run().expect("again");
    assert!(run.is_open());
    // The window did not say whom that interrupts.
    assert!(runtime.state.main().expect("main").running_threads() > 0);
    assert!(run.steps.iter().all(|step| !step.interrupts) && !run.interrupts);

    let mut runtime = scene("updates-window-failed");
    press(&mut runtime, "updates-dismiss");
    assert!(!has(&runtime, "updates-card"));
    assert_eq!(
        label(&runtime, "release").as_deref(),
        Some("Update 1 machine")
    );
}

#[test]
fn a_server_that_cannot_update_itself_is_skipped_and_says_why() {
    let mut runtime = scene("update-server");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.set_config(&config(""));
    });
    settle(&mut runtime);
    press(&mut runtime, "release");
    let plan = runtime.state.everything();
    assert_eq!(plan.rows[0].what, None);
    assert_eq!(plan.rows[0].skipped, ["needs a manual update"]);
    assert!(!says(&runtime, "needs a manual update"));
    press(&mut runtime, "updates-skipped");
    assert!(says(&runtime, "needs a manual update"));
}

fn sign(runtime: &Runtime<App>) -> Option<Sign> {
    runtime.state.update_sign().map(|(sign, _)| sign)
}

/// The sign is quiet while only agents' programs are behind, and not when talia is too.
#[test]
fn the_arrow_tells_an_update_of_talia_from_one_of_the_programs() {
    // The server and Claude.
    let mut runtime = scene("update-server");
    assert_eq!(sign(&runtime), Some(Sign::Everything));

    // Claude alone: nothing of talia can be updated from here.
    runtime.update(|app, _| app.main_mut().expect("main").set_config(&config("")));
    settle(&mut runtime);
    assert_eq!(sign(&runtime), Some(Sign::Programs));
    press(&mut runtime, "release");
    press(&mut runtime, "updates-go");
    program_ends(
        &mut runtime,
        &json!({"status": "succeeded", "message": null}),
    );
    assert_eq!(
        label(&runtime, "release").as_deref(),
        Some("Everything is updated")
    );
    assert_eq!(sign(&runtime), Some(Sign::Programs));
    press(&mut runtime, "updates-close");

    // A newer version of this app that is fetched by hand.
    runtime.update(|app, _| {
        app.releases.found(Newer {
            version: "0.2.0".to_owned(),
            page: String::new(),
            notes: String::new(),
            folder: None,
        });
    });
    settle(&mut runtime);
    assert_eq!(sign(&runtime), Some(Sign::Everything));
}
