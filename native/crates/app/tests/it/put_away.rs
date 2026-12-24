//! The line under the last message of a thread that is put away.

use std::sync::Arc;

use rune::{Env, Runtime};
use talia_native::app::App;
use talia_native::{SIZE, host_with, scenes};
use talia_native_client::Store;
use talia_native_client::shell::{ThreadRow, ThreadState};
use talia_native_client::time::Millis;
use talia_native_client::turns::banners::{Limited, Recovery};
use talia_native_client::usage::iso;

use crate::window::actions;
use crate::{FRAME, settle};

const MINUTE: Millis = 60_000;

fn clock() -> Millis {
    scenes::NOW
}

/// Changes the row of the open thread.
fn put(runtime: &mut Runtime<App>, change: impl Fn(ThreadRow) -> ThreadRow + 'static) {
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("a window");
        let open = main.thread_id().expect("an open thread").to_owned();
        let mut shell = (*main.view.shell).clone();
        let rows = shell.threads.iter_mut();
        for row in rows.filter(|row| row.id == open) {
            *row = Arc::new(change((**row).clone()));
        }
        main.view.shell = Arc::new(shell);
    });
    runtime.frame(FRAME);
    settle(runtime);
}

fn says(runtime: &Runtime<App>) -> Option<String> {
    { runtime.elements().into_iter() }
        .find(|element| element.key.as_deref() == Some("put-away"))
        .and_then(|element| element.label)
}

/// The words of the line's button.
fn offers(runtime: &Runtime<App>) -> Option<String> {
    { runtime.elements().into_iter() }
        .find(|element| element.key.as_deref() == Some("put-away-back"))
        .and_then(|element| element.label)
}

fn visits(runtime: &Runtime<App>) -> usize {
    { actions(runtime).iter() }
        .filter(|action| match action {
            talia_native_client::Action::Call { call, .. } => {
                call.payload["type"] == "thread.visit"
            }
            _ => false,
        })
        .count()
}

fn sent(runtime: &Runtime<App>) -> Vec<String> {
    { actions(runtime).iter() }
        .filter_map(|action| match action {
            talia_native_client::Action::Call { call, .. } => call.payload["type"].as_str(),
            _ => None,
        })
        .filter(|kind| *kind != "thread.visit")
        .map(str::to_owned)
        .collect()
}

fn opened() -> Runtime<App> {
    let folder = crate::scene_folder();
    let host = host_with(Store::new(folder), clock);
    let mut runtime = host.headless_runtime(SIZE, Env::new(false, 1.0));
    let (_, fill) = { scenes::ALL.iter() }
        .find(|(scene, _)| *scene == "tools")
        .expect("a scene");
    fill(&mut runtime.state);
    settle(&mut runtime);
    runtime
}

#[test]
fn a_thread_that_is_put_away_says_so_under_its_last_message_and_offers_the_way_back() {
    let mut runtime = opened();
    assert_eq!(says(&runtime), None);

    put(&mut runtime, |row| {
        let mut row = row.settled();
        row.settled_at = Some(iso(scenes::NOW - 5 * MINUTE));
        row
    });
    assert_eq!(says(&runtime).as_deref(), Some("Settled 5m ago"));
    runtime.click("put-away-back");
    settle(&mut runtime);
    assert_eq!(sent(&runtime), ["thread.unsettle"]);

    put(&mut runtime, |mut row| {
        row.settled = false;
        row.snoozed(scenes::NOW + 3 * 60 * MINUTE)
    });
    assert_eq!(says(&runtime).as_deref(), Some("Snoozed, 3h left"));
    runtime.click("put-away-back");
    settle(&mut runtime);
    assert_eq!(sent(&runtime), ["thread.unsettle", "thread.unsnooze"]);
}

#[test]
fn the_button_of_the_line_takes_no_second_press_while_the_first_is_under_way() {
    let mut runtime = opened();
    put(&mut runtime, |row| row.settled());
    assert_eq!(offers(&runtime).as_deref(), Some("Un-settle"));
    runtime.click("put-away-back");
    settle(&mut runtime);
    assert_eq!(offers(&runtime).as_deref(), Some("Un-settling..."));
    runtime.click("put-away-back");
    settle(&mut runtime);
    assert_eq!(sent(&runtime), ["thread.unsettle"]);

    put(&mut runtime, |mut row| {
        row.settled = false;
        row.snoozed(scenes::NOW + 3 * 60 * MINUTE)
    });
    assert_eq!(offers(&runtime).as_deref(), Some("Wake now"));
    runtime.click("put-away-back");
    settle(&mut runtime);
    assert_eq!(offers(&runtime).as_deref(), Some("Waking..."));
    runtime.click("put-away-back");
    settle(&mut runtime);
    assert_eq!(sent(&runtime), ["thread.unsettle", "thread.unsnooze"]);
}

#[test]
fn a_thread_whose_snooze_is_over_says_that_it_woke_until_that_is_dismissed() {
    let mut runtime = opened();
    put(&mut runtime, |mut row| {
        row.state = ThreadState::Woke;
        row
    });
    assert_eq!(says(&runtime).as_deref(), Some("Woke from snooze"));
    assert_eq!(offers(&runtime).as_deref(), Some("Dismiss"));
    let before = visits(&runtime);
    runtime.click("put-away-back");
    settle(&mut runtime);
    assert_eq!(visits(&runtime), before + 1);
    assert_eq!(says(&runtime), None);
}

#[test]
fn where_a_usage_limit_holds_the_snooze_its_notice_says_so_and_not_the_line() {
    let mut runtime = opened();
    put(&mut runtime, |row| {
        let until = scenes::NOW + 3 * 60 * MINUTE;
        let mut row = row.snoozed(until);
        row.limited = Some(Arc::new(Limited {
            run: "r1".into(),
            reset_at: Some(iso(until)),
            stopped: scenes::NOW - MINUTE,
            recovery: Some(Recovery {
                run_id: "r1".into(),
                reset_at: iso(until),
                auto_resume: false,
                snooze: Some(true),
            }),
            snoozed_until: Some(until),
            code: None,
            settled: false,
        }));
        row
    });
    assert_eq!(says(&runtime), None);
}
