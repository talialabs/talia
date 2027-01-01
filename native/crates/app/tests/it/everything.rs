//! The arrow at the foot of the sidebar, its window, and what stands in its place while the
//! update goes on, against a made-up server.

use std::cell::Cell;

use rune::{Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::everything::{Own, Part, Sign, What};
use talia_native::app::updater::Installed;
use talia_native::app::{App, Server};
use talia_native::updates_scenes::{NEW, OLD, config, session, talia, updates_to_newest};
use talia_native::{SIZE, scenes};
use talia_native_client::connection::State;
use talia_native_client::releases::Newer;
use talia_native_client::updater::LINUX;
use talia_native_client::updater::states::Update;
use talia_native_client::updates::kept;
use talia_native_client::updates::{LIFECYCLE, UPDATE_PROVIDER, UPDATE_SERVER_PROGRESS};
use talia_native_client::{Action, Event, News, Refusal, Store};

use crate::updater_folder::set_to_work;
use crate::updates::{
    called, followed, hear, label, nothing_was_started, press, ready, says, says_to,
};
use crate::window::main_of;
use crate::{scene, scene_timed, scene_with, settle};

fn has(runtime: &Runtime<App>, key: &str) -> bool {
    runtime.find(key).is_some()
}

/// The program's installer ends, and the server says so with its next configuration.
pub(crate) fn program_ends(runtime: &mut Runtime<App>, state: &Value) {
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
    // The window has done its part, and the foot of the sidebar opens a list of what goes on.
    assert!(!has(&runtime, "updates-card") && !has(&runtime, "updates-go"));
    press(&mut runtime, "release");
    assert!(has(&runtime, "updates-list") && !has(&runtime, "updates-card"));
    assert!(says(&runtime, "updating providers <1m"));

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
        Some("1 of 1 updated")
    );
    // Once it was seen, nothing of it is left. This made-up server goes on saying that it is old, so
    // the arrow is back.
    press(&mut runtime, "release");
    assert!(runtime.state.everything.run().is_none());
    assert!(!has(&runtime, "updates-list") && !has(&runtime, "update-capsule"));
}

#[test]
fn a_run_goes_on_while_a_server_is_added() {
    let mut runtime = scene("update-server");
    runtime.update(|app, _| app.name_scripted("env-desk"));
    settle(&mut runtime);
    press(&mut runtime, "release");
    press(&mut runtime, "updates-go");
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
    assert!(says(&runtime, "Waits for its agents"));
    // Its time is that of its own update, and not of what it waited for.
    PASSED.set(3_600_000);
    runtime.update(|app, _| set_to_work(app, false));
    settle(&mut runtime);
    assert!(followed(&runtime, UPDATE_SERVER_PROGRESS).is_some());
    assert!(says(&runtime, "downloading <1m"));
}

#[test]
fn no_server_restarts_under_an_agent_that_the_window_did_not_show() {
    begun_while_quiet("updates-when-done");
    begun_while_quiet("updates-go");
}

/// The connection to a machine whose agents are waited for is gone, `back` says for how long.
fn away_while_its_agents_work(back: Option<i64>, installs: bool) -> Runtime<App> {
    thread_local!(static PASSED: Cell<i64> = const { Cell::new(0) });
    PASSED.set(0);
    let mut runtime = scene_timed("update-server", || scenes::NOW + PASSED.get());
    runtime.update(|app, _| set_to_work(app, false));
    press(&mut runtime, "release");
    press(&mut runtime, "updates-go");
    press(&mut runtime, "release");
    runtime.update(|app, _| set_to_work(app, true));
    let done = json!({"status": "succeeded", "message": null});
    program_ends(&mut runtime, &done);
    assert!(says(&runtime, "Waits for its agents"));

    let connected = main_of(&runtime).view.connection.clone();
    if installs {
        let mut busy = config("respawn");
        busy["providers"][0]["updateState"] = json!({"status": "running",
            "startedAt": "2026-12-21T12:00:00.000Z", "finishedAt": null, "message": null,
            "output": null});
        runtime.update(|app, _| app.main_mut().expect("main").set_config(&busy));
    }
    runtime.update(|app, _| {
        app.main_mut().expect("main").view.connection = State::Waiting {
            failures: 1,
            reason: "gone".into(),
        };
    });
    settle(&mut runtime);
    assert!(says(&runtime, "Waits for its connection"));
    // The window wakes by itself then, and not once more for a machine that is through.
    let mut run = runtime.state.everything.run().expect("a run").clone();
    assert_eq!(run.waits_until(), Some(scenes::NOW + 60_000));
    run.steps[0].itself = Part::Failed("The machine was removed.".to_owned());
    assert_eq!(run.waits_until(), None);
    PASSED.set(back.unwrap_or(61_000));
    if back.is_some() {
        runtime.update(|app, _| app.main_mut().expect("main").view.connection = connected);
    }
    settle(&mut runtime);
    assert!(followed(&runtime, UPDATE_SERVER_PROGRESS).is_none());
    runtime
}

#[test]
fn a_connection_that_is_gone_for_a_moment_ends_no_wait_for_agents() {
    let mut runtime = away_while_its_agents_work(Some(50_000), false);
    assert!(says(&runtime, "Waits for its agents"));
    runtime.update(|app, _| set_to_work(app, false));
    settle(&mut runtime);
    assert!(followed(&runtime, UPDATE_SERVER_PROGRESS).is_some());
}

#[test]
fn a_machine_that_does_not_come_back_is_not_waited_for_without_end() {
    // Also where the last that was heard of it is that a program is being installed there.
    for installs in [false, true] {
        let runtime = away_while_its_agents_work(None, installs);
        let run = runtime.state.everything.run().expect("a run");
        assert!(!run.is_open() && run.waits_until().is_none(), "{run:?}");
        assert!(says(&runtime, "Not connected to the server."));
    }
}

#[test]
fn the_foot_of_a_run_says_what_it_does() {
    let runtime = scene("updates-window-running");
    assert_eq!(
        label(&runtime, "release").as_deref(),
        Some("0 of 1 updated")
    );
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
    let foot = label(&runtime, "release").expect("the foot");
    assert!(foot.ends_with(" failed"), "{foot}");
    assert_eq!(
        label(&runtime, "update-capsule:Retry").as_deref(),
        Some("Retry")
    );
    press(&mut runtime, "release");
    assert!(says(&runtime, "The download did not finish."));
    press(&mut runtime, "updates-go");
    let run = runtime.state.everything.run().expect("again");
    assert!(run.is_open());
    // The window did not say whom that interrupts.
    assert!(runtime.state.main().expect("main").running_threads() > 0);
    assert!(run.steps.iter().all(|step| !step.interrupts) && run.interrupts.is_empty());

    let mut runtime = scene("updates-window-failed");
    press(&mut runtime, "updates-dismiss");
    assert!(!has(&runtime, "updates-list"));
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
    // The person has to do it, so nothing hides it.
    assert!(says(&runtime, "needs a manual update"));
    press(&mut runtime, "updates-skipped");
    assert!(!says(&runtime, "needs a manual update"));
    press(&mut runtime, "updates-close");
    press(&mut runtime, "release");
    assert!(says(&runtime, "needs a manual update"));
}

/// What `server` was asked to update itself to.
fn asked_of(runtime: &mut Runtime<App>, server: &str) -> Option<Value> {
    let main = match server {
        "lighthouse" => runtime.state.main_mut(),
        server => runtime.state.scripted_aside(server),
    };
    let Server::Scripted(actions) = &main.expect("a screen").server else {
        return None;
    };
    actions.iter().find_map(|action| match action {
        Action::Follow { follow, .. } if follow.method == UPDATE_SERVER_PROGRESS => {
            Some(follow.payload["targetVersion"].clone())
        }
        _ => None,
    })
}

/// Every step of the run, as its machine and how that stands.
fn steps(runtime: &Runtime<App>) -> Vec<(String, Part)> {
    let run = runtime.state.everything.run().expect("a run");
    let steps = run.steps.iter();
    steps
        .map(|step| (step.label.clone(), step.itself.clone()))
        .collect()
}

#[test]
fn one_press_brings_this_app_and_every_server_to_the_same_release() {
    let mut runtime = scene("updates-machines");
    assert_eq!(
        label(&runtime, "updates-card").as_deref(),
        Some("Update 4 machines?")
    );
    let plan = runtime.state.everything();
    let to = |row: &talia_native::app::everything::Row| row.to.clone();
    assert!(plan.updating().all(|row| to(row).as_deref() == Some(NEW)));
    assert_eq!(plan.app(), Some(NEW));
    // Each that stays says why: one cannot, and one is not there.
    let skipped: Vec<String> = { plan.skipped() }
        .map(|(row, why)| format!("{}: {why}", row.label))
        .collect();
    assert_eq!(skipped.len(), 2, "{skipped:?}");
    assert!(skipped[0].starts_with("Workshop: talia was started by hand"));
    assert_eq!(
        skipped[1],
        "Cellar: Not connected. It is offered when it is back."
    );
    press(&mut runtime, "updates-go");
    for server in ["lighthouse", "harbour", "attic"] {
        assert_eq!(asked_of(&mut runtime, server), Some(json!(NEW)), "{server}");
    }
    assert_eq!(asked_of(&mut runtime, "workshop"), None);
}

#[test]
fn this_app_waits_until_every_server_has_its_update_and_not_for_its_end() {
    let runtime = scene("updates-machines-running");
    assert!(says(&runtime, "restarts after the servers"));
    assert!(says(&runtime, "downloading <1m"));
    assert!(says(&runtime, "restarting <1m"));
    let run = runtime.state.everything.run().expect("a run");
    let app = run.app.as_ref().expect("this app");
    assert_eq!((app.to.as_str(), &app.stands), (NEW, &Own::Waits));
    assert!(!runtime.state.updater.versions.waits());

    // One failed, and one still restarts: neither keeps this app from its version, but after a
    // failure the person says when.
    let mut runtime = scene("updates-machines-failed");
    let stand = steps(&runtime);
    assert_eq!(stand[0], ("Lighthouse".to_owned(), Part::Done));
    assert!(matches!(&stand[1], (_, Part::Failed(why)) if why.contains("212 MB free")));
    assert_eq!(stand[2], ("Attic".to_owned(), Part::Runs));
    assert!(!runtime.state.updater.versions.waits());
    assert_eq!(own(&runtime), Some(Own::Asks));
    assert_eq!(
        label(&runtime, "updates-restart").as_deref(),
        Some("Restart to update")
    );
    // "Later" puts off this app and nothing else.
    runtime.update(|app, _| app.restart_later());
    settle(&mut runtime);
    assert!(!runtime.state.updater.versions.waits());
    assert_eq!(own(&runtime), None);
    assert_eq!(steps(&runtime)[2], ("Attic".to_owned(), Part::Runs));
    // The list goes on offering it, while the arrow is not there.
    press(&mut runtime, "release");
    assert_eq!(
        label(&runtime, "updates-restart").as_deref(),
        Some("Restart to update")
    );
    press(&mut runtime, "release");
    // One message says at the end how all of it went, and no machine has one of its own.
    assert!(main_of(&runtime).notices_said().is_empty());
    aside_is_back(&mut runtime, "attic");
    let said = main_of(&runtime).notices_said();
    let titles: Vec<&str> = said.iter().map(|(_, title, _)| title.as_str()).collect();
    assert_eq!(titles, ["Not everything was updated"]);
}

/// The server has restarted into its update.
fn aside_is_back(runtime: &mut Runtime<App>, server: &str) {
    let ready = json!({"type": "ready", "payload": {"at": "new",
        "environment": {"serverVersion": "0.1.17"}, "updateOutcome": {"id": server,
        "status": "committed", "fromVersion": "0.1.17", "targetVersion": "0.1.17"}}});
    aside_says(runtime, server, LIFECYCLE, News::Values(vec![ready]));
}

fn own(runtime: &Runtime<App>) -> Option<Own> {
    let run = runtime.state.everything.run().expect("a run");
    run.own().cloned()
}

/// `server` says this on the last stream of `method`.
fn aside_says(runtime: &mut Runtime<App>, server: &str, method: &str, news: News) {
    runtime.update(|app, _| {
        let main = app.scripted_aside(server).expect("a screen");
        let Server::Scripted(actions) = &main.server else {
            panic!("a made-up server");
        };
        let number = actions.iter().rev().find_map(|action| match action {
            Action::Follow { number, follow } if follow.method == method => Some(*number),
            _ => None,
        });
        let number = number.expect("followed");
        main.heard(Event::Streamed { number, news });
    });
    settle(runtime);
}

/// `server` is of this release now.
fn aside_is(runtime: &mut Runtime<App>, server: &str, label: &str, release: &str) {
    runtime.update(|app, _| {
        let main = app.scripted_aside(server).expect("a screen");
        main.set_config(&talia(label, &updates_to_newest(release)));
    });
    settle(runtime);
}

#[test]
fn a_machine_that_failed_is_done_once_it_is_up_to_date() {
    let mut runtime = scene("updates-machines-failed");
    assert!(matches!(steps(&runtime)[1].1, Part::Failed(_)));
    // Another window, or `talia update` on that machine.
    aside_is(&mut runtime, "harbour", "Harbour", NEW);
    assert_eq!(steps(&runtime)[1].1, Part::Done);
    let run = runtime.state.everything.run().expect("a run");
    assert!(!run.has_failed());
    // What the person was to say is still theirs to say.
    assert!(!runtime.state.updater.versions.waits());
}

#[test]
fn an_update_that_a_server_is_at_already_is_followed() {
    let mut runtime = scene("updates-machines");
    press(&mut runtime, "updates-go");
    let refusal = Refusal {
        tag: "ServerSelfUpdateError".to_owned(),
        text: json!({"reason": "A server update is already in progress."}).to_string(),
    };
    let news = News::Ended(Some(refusal));
    aside_says(&mut runtime, "attic", UPDATE_SERVER_PROGRESS, news);
    press(&mut runtime, "release");
    assert_eq!(steps(&runtime)[2], ("Attic".to_owned(), Part::Runs));
    assert!(says(&runtime, "It is updating already…"));
    aside_is(&mut runtime, "attic", "Attic", NEW);
    assert_eq!(steps(&runtime)[2].1, Part::Done);
}

#[test]
fn a_server_that_waits_for_the_files_of_a_release_says_so() {
    let mut runtime = scene("updates-machines-running");
    let stage = json!({"type": "progress", "stage": "downloading", "updateId": "harbour",
        "note": "Its files are being published…"});
    let news = News::Values(vec![stage]);
    aside_says(&mut runtime, "harbour", UPDATE_SERVER_PROGRESS, news);
    assert!(says(&runtime, "Its files are being published…"));
    let stage = json!({"type": "progress", "stage": "installing", "updateId": "harbour"});
    let news = News::Values(vec![stage]);
    aside_says(&mut runtime, "harbour", UPDATE_SERVER_PROGRESS, news);
    assert!(!says(&runtime, "Its files are being published…"));
}

#[test]
fn a_run_in_which_this_app_failed_says_so() {
    let runtime = scene("updates-machines-app-failed");
    let all = steps(&runtime);
    assert!(all.iter().all(|(_, part)| *part == Part::Done), "{all:?}");
    assert_eq!(
        label(&runtime, "release").as_deref(),
        Some("This app failed")
    );
    assert!(says(&runtime, "The connection to GitHub was lost."));
    assert!(has(&runtime, "updates-go"));
}

/// The app that runs alone, whose files are in `folder`.
fn is_ours(runtime: &mut Runtime<App>, home: &std::path::Path) {
    let app = home.join(LINUX.app);
    std::fs::write(&app, "an app").expect("a file");
    let installed = Installed {
        package: LINUX,
        app,
        this: "0.1.0-rehearsal.34".to_owned(),
    };
    runtime.update(|app, _| app.is_installed(installed, false));
    settle(runtime);
}

#[test]
fn a_run_outlives_a_crash_and_a_quit() {
    let home = tempfile::tempdir().expect("a folder");
    let own = home.path().join("own");
    let store = Store::new(own.clone());
    let clock = || scenes::NOW;
    let mut runtime = scene_with(own.clone(), "updates-machines-running", SIZE, clock);
    is_ours(&mut runtime, home.path());
    // Nothing was ended in order: it is there already.
    let kept = kept::take(&store).expect("a run");
    assert_eq!(kept.goal.as_deref(), Some(NEW));
    assert!(kept.app.as_ref().is_some_and(|app| !app.replaced));
    // Each server said that it is at it, and goes on without this app.
    assert_eq!(kept.steps.len(), 3);
    for step in &kept.steps {
        let handed = step.handed.as_ref().expect("followed");
        assert_eq!(handed.update_id.as_deref(), Some(step.server.as_str()));
        assert_eq!(step.failed, None);
    }
    let news = News::Ended(Some(Refusal {
        tag: "ServerSelfUpdateError".to_owned(),
        text: json!({"reason": "There is no room."}).to_string(),
    }));
    aside_says(&mut runtime, "harbour", UPDATE_SERVER_PROGRESS, news);
    runtime.update(talia_native::app::quit);
    let kept = kept::take(&store).expect("a run");
    let why = kept.steps[1].failed.as_deref();
    assert!(why.is_some_and(|why| why.contains("There is no room.")));
}

/// It was closed before it was replaced, while it waited or was about to restart. The start after it
/// has not heard of the newer version yet.
#[test]
fn the_app_that_was_closed_too_early_does_not_say_that_everything_is_updated() {
    for (name, stands) in [
        ("updates-machines-running", Own::Waits),
        ("updates-machines-later", Own::Restarts),
    ] {
        let before = scene(name);
        assert_eq!(own(&before), Some(stands), "{name}");
        let kept = before.state.kept_run().expect("a run");
        let mut runtime = scene("updates-machines");
        runtime.update(|app, _| {
            app.close_updates();
            app.updater.show(Update::new(OLD, true, true), None);
            app.go_on_with_run(kept);
        });
        settle(&mut runtime);
        if name == "updates-machines-running" {
            // Its servers go on, and a second quit forgets nothing.
            assert!(main_of(&runtime).notices_said().is_empty());
            let again = runtime.state.kept_run().and_then(|run| run.app);
            assert_eq!(
                again.map(|app| (app.to, app.replaced)),
                Some((NEW.to_owned(), false))
            );
            aside_is(&mut runtime, "harbour", "Harbour", NEW);
            aside_is(&mut runtime, "attic", "Attic", NEW);
            runtime.update(|app, _| {
                let main = app.main_mut().expect("main");
                main.set_config(&talia("Lighthouse", &updates_to_newest(NEW)));
            });
            settle(&mut runtime);
        }
        let said = main_of(&runtime).notices_said();
        let said: Vec<_> = { said.iter() }
            .map(|(_, title, text)| (title.as_str(), text.as_deref().unwrap_or_default()))
            .collect();
        let words = "This app is not updated yet: see the foot of the sidebar.";
        assert_eq!(said, [("Everything else is updated", words)], "{name}");
    }
}

#[test]
fn the_app_that_starts_says_what_failed_and_follows_what_goes_on() {
    let mut runtime = scene("updates-machines-restarted");
    let stand = steps(&runtime);
    assert_eq!(stand[0].1, Part::Done);
    assert!(matches!(&stand[1].1, Part::Failed(why) if why.contains("212 MB free")));
    assert_eq!(stand[2].1, Part::Runs);
    assert_eq!(own(&runtime), Some(Own::Done));
    // The person is told, once.
    let told: Vec<_> = { main_of(&runtime).notices_said().into_iter() }
        .filter(|(_, title, _)| title == "Not everything was updated")
        .collect();
    assert_eq!(told.len(), 1, "{told:?}");
    let words = told[0].2.as_deref().expect("why");
    assert!(words.contains("Harbour: ") && words.contains("212 MB free"));
    assert!(words.ends_with("Attic is still being updated."), "{words}");
    // It asks for nothing again, and hears of that very update.
    assert_eq!(asked_of(&mut runtime, "attic"), None);
    aside_is_back(&mut runtime, "attic");
    assert_eq!(steps(&runtime)[2].1, Part::Done);
    assert_eq!(
        label(&runtime, "release").as_deref(),
        Some("Harbour failed")
    );
    assert_eq!(sign(&runtime), Some(Sign::Failed));
}

#[test]
fn everything_is_updated_and_a_machine_that_comes_back_is_offered() {
    let runtime = scene("updates-machines-done");
    let all = steps(&runtime);
    assert!(all.iter().all(|(_, part)| *part == Part::Done), "{all:?}");
    assert!(says(&runtime, "3 of 3 updated"));

    let mut runtime = scene("updates-machines-offline");
    assert_eq!(sign(&runtime), None);
    assert_eq!(
        label(&runtime, "updates-card").as_deref(),
        Some("Nothing to update")
    );
    // The machine on the window has gone back to an older one: the same as one that is back.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.set_config(&talia(
            "Lighthouse",
            &updates_to_newest("0.1.0-rehearsal.9"),
        ));
        session(main);
    });
    settle(&mut runtime);
    assert_eq!(sign(&runtime), Some(Sign::Everything));
}

/// The app's own server is replaced with the app, and goes nowhere by itself.
#[test]
fn the_apps_own_server_is_no_machine_that_is_behind() {
    let mut runtime = scene("updates-machines");
    runtime.update(|app, _| app.show_as_own());
    settle(&mut runtime);
    let plan = runtime.state.everything();
    let own = { plan.rows.iter() }.find(|row| row.label == "Lighthouse");
    assert_eq!(own.expect("a row").what, Some(What::ThisApp));
    assert!(runtime.state.main().expect("main").server_offer().is_none());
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
    // This made-up server goes on saying that Claude is old. The run is over all the same.
    assert!(!has(&runtime, "update-capsule"));
    assert_eq!(sign(&runtime), Some(Sign::Programs));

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

#[test]
fn a_server_that_this_app_started_over_ssh_goes_with_the_others() {
    let mut runtime = scene("updates-ssh");
    let plan = runtime.state.everything();
    let machines: Vec<&str> = plan.updating().map(|row| row.label.as_str()).collect();
    assert_eq!(machines, ["Lighthouse", "Harbour"]);
    let skipped: Vec<&str> = plan.skipped().map(|(row, _)| row.label.as_str()).collect();
    assert_eq!(skipped, ["Workshop", "Cellar"]);
    press(&mut runtime, "updates-go");
    assert!(says(&runtime, "0 of 2 updated"));
    // Nothing is asked of its server, which could only say no.
    assert!(asked_of(&mut runtime, "harbour").is_none());

    let runtime = scene("updates-ssh-failed");
    assert!(says(&runtime, "Harbour failed"));
    assert!(says(&runtime, "The version before runs again."));
    assert!(has(&runtime, "updates-go"));
    let runtime = scene("updates-ssh-done");
    assert!(says(&runtime, "2 of 2 updated"));
}
