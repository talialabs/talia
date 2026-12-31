//! What the server saved is shown first, marked as older, until what it reads now is there.

use rune::Runtime;
use serde_json::{Value, json};
use talia_native::app::usage_many::Totals;
use talia_native::app::{App, Main, Server};
use talia_native::scenes::NOW;
use talia_native::usage_many_scenes::tower_summary;
use talia_native::usage_scenes::{answer, refuse, saved_summary, summary};
use talia_native_client::connection::State as Connection;
use talia_native_client::usage::{RATES, SUMMARY};
use talia_native_client::{Action, Event, NOT_REACHED};

use crate::window::main_of;
use crate::{scene, settle};

/// What each read asked for beside the period: "saved", "now" or "settle".
fn steps(main: &Main) -> Vec<&'static str> {
    let Server::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    actions
        .iter()
        .filter_map(|action| match action {
            Action::Call { call, .. } if call.method == SUMMARY => Some(
                match (&call.payload["provisional"], &call.payload["awaitRefresh"]) {
                    (Value::Bool(true), Value::Null) => "saved",
                    (Value::Null, Value::Bool(true)) => "settle",
                    (Value::Null, Value::Null) => "now",
                    other => panic!("{other:?}"),
                },
            ),
            _ => None,
        })
        .collect()
}

fn here(runtime: &mut Runtime<App>, what: impl FnOnce(&mut Main)) {
    what(runtime.state.main_mut().expect("the main screen"));
    settle(runtime);
}

fn totals(runtime: &Runtime<App>) -> Totals {
    runtime.state.usage_together().totals.expect("sums")
}

fn cost(summary: &Value) -> f64 {
    let buckets = summary["buckets"].as_array().into_iter().flatten();
    buckets
        .filter_map(|bucket| bucket["costUsd"].as_f64())
        .sum()
}

fn shows(runtime: &Runtime<App>, of: &Value) -> bool {
    (totals(runtime).usage.cost - cost(of)).abs() < 0.001
}

fn opened() -> Runtime<App> {
    let mut runtime = scene("tools");
    here(&mut runtime, |main| {
        main.view.connection = Connection::Connected { failures: 0 };
    });
    runtime.click("open-usage");
    settle(&mut runtime);
    runtime
}

#[test]
fn what_was_saved_stands_marked_until_the_new_figures_come() {
    let mut runtime = opened();
    assert_eq!(steps(main_of(&runtime)), ["saved"]);
    assert!(runtime.find("usage-loading").is_some());
    here(&mut runtime, |main| answer(main, saved_summary()));
    assert_eq!(steps(main_of(&runtime)), ["saved", "now"]);
    assert!(shows(&runtime, &saved_summary()));
    let shown = totals(&runtime);
    assert!(shown.stale && shown.reading);
    let place = |runtime: &Runtime<App>| runtime.find("usage-figure").expect("the figure").1;
    let (before, word) = (place(&runtime), runtime.find("usage-refreshing"));
    assert!(word.is_some());

    here(&mut runtime, |main| answer(main, summary()));
    assert_eq!(steps(main_of(&runtime)), ["saved", "now"]);
    assert!(shows(&runtime, &summary()));
    let shown = totals(&runtime);
    assert!(!shown.stale && !shown.reading);
    assert!(runtime.find("usage-refreshing").is_none());
    // What said it was older took no room.
    assert!((place(&runtime) - before).abs() < 0.5);
}

#[test]
fn nothing_saved_and_an_older_server_are_asked_once() {
    let mut runtime = opened();
    here(&mut runtime, |main| answer(main, summary()));
    assert_eq!(steps(main_of(&runtime)), ["saved"]);
    assert!(!totals(&runtime).stale);
}

#[test]
fn a_server_that_knows_nothing_yet_is_not_said_to_have_no_usage() {
    let mut runtime = opened();
    let mut empty = saved_summary();
    empty["buckets"] = json!([]);
    for source in empty["sources"].as_array_mut().into_iter().flatten() {
        source["distinctSessions"] = json!(0);
    }
    here(&mut runtime, |main| answer(main, empty));
    assert_eq!(steps(main_of(&runtime)), ["saved", "now"]);
    assert!(runtime.find("usage-loading").is_some());
    assert!(runtime.find("usage-notice").is_none());
}

#[test]
fn a_refused_first_question_is_no_failure() {
    let mut runtime = opened();
    here(&mut runtime, |main| {
        refuse(main, "UsageReadError", "The saved answer cannot be read.")
    });
    assert_eq!(steps(main_of(&runtime)), ["saved", "now"]);
    assert!(main_of(&runtime).usage.problem().is_none());
    here(&mut runtime, |main| answer(main, summary()));
    assert!(shows(&runtime, &summary()));
}

#[test]
fn sources_that_take_longer_are_waited_for() {
    let mut runtime = opened();
    here(&mut runtime, |main| answer(main, saved_summary()));
    let mut partly = summary();
    partly["sources"][1]["refreshing"] = json!(true);
    here(&mut runtime, |main| answer(main, partly));
    assert_eq!(steps(main_of(&runtime)), ["saved", "now", "settle"]);
    assert!(totals(&runtime).stale);
    here(&mut runtime, |main| answer(main, summary()));
    assert_eq!(steps(main_of(&runtime)).len(), 3);
    assert!(!totals(&runtime).stale);
}

#[test]
fn older_figures_stay_with_the_reason_when_the_read_fails() {
    let mut runtime = opened();
    here(&mut runtime, |main| answer(main, saved_summary()));
    here(&mut runtime, |main| {
        refuse(main, NOT_REACHED, "The connection was lost.");
    });
    assert!(shows(&runtime, &saved_summary()));
    let shown = totals(&runtime);
    assert!(shown.stale && !shown.reading);
    assert!(runtime.find("usage-refreshing").is_none());
    let said = runtime.state.usage_together().missing;
    assert_eq!(said.len(), 1);
    assert!(
        said[0]
            .ends_with(": These figures are older, the last read failed. The connection was lost."),
        "{said:?}"
    );
    assert!(runtime.find("usage-left-out-0").is_some());

    // "Refresh" asks for prices, and then not for what was saved.
    here(&mut runtime, |main| main.refresh_usage(NOW));
    here(&mut runtime, |main| {
        let Server::Scripted(actions) = &main.server else {
            panic!("a scripted server");
        };
        let rates = actions.iter().find_map(|action| match action {
            Action::Call { number, call } if call.method == RATES => Some(*number),
            _ => None,
        });
        let number = rates.expect("the prices");
        main.heard(Event::Answered {
            number,
            answer: Ok(json!({})),
        });
    });
    assert_eq!(steps(main_of(&runtime)), ["saved", "now", "now"]);
    here(&mut runtime, |main| answer(main, summary()));
    assert!(shows(&runtime, &summary()) && !totals(&runtime).stale);
}

#[test]
fn a_machine_that_goes_offline_meanwhile_keeps_its_older_figures() {
    let mut runtime = opened();
    here(&mut runtime, |main| answer(main, saved_summary()));
    // The read is asked again once the machine is back, so it is still under way.
    here(&mut runtime, |main| {
        main.view.connection = Connection::Connecting { failures: 1 };
    });
    assert!(shows(&runtime, &saved_summary()) && totals(&runtime).stale);
    let said = runtime.state.usage_together().missing;
    assert!(
        said.len() == 1 && said[0].ends_with(": Not connected; these figures are older."),
        "{said:?}"
    );
    here(&mut runtime, |main| {
        main.view.connection = Connection::Connected { failures: 0 };
    });
    here(&mut runtime, |main| answer(main, summary()));
    assert!(shows(&runtime, &summary()) && !totals(&runtime).stale);
    assert!(runtime.state.usage_together().missing.is_empty());
}

#[test]
fn a_session_that_may_not_read_them_keeps_none() {
    let mut runtime = opened();
    here(&mut runtime, |main| answer(main, saved_summary()));
    here(&mut runtime, |main| {
        refuse(main, "EnvironmentAuthorizationError", "Not allowed.");
    });
    assert!(runtime.state.usage_together().totals.is_none());
    assert!(runtime.find("usage-notice").is_some());
}

#[test]
fn an_answer_for_the_period_before_is_dropped() {
    let mut runtime = opened();
    here(&mut runtime, |main| answer(main, saved_summary()));
    let late = {
        let Server::Scripted(actions) = &main_of(&runtime).server else {
            panic!("a scripted server");
        };
        actions.iter().rev().find_map(|action| match action {
            Action::Call { number, call } if call.method == SUMMARY => Some(*number),
            _ => None,
        })
    };
    runtime.click("usage-days-7");
    settle(&mut runtime);
    assert_eq!(steps(main_of(&runtime)), ["saved", "now", "saved"]);
    here(&mut runtime, |main| {
        main.heard(Event::Answered {
            number: late.expect("a read"),
            answer: Ok(summary()),
        });
    });
    // The figures of the period before stay, marked, and no further step follows from it.
    assert!(shows(&runtime, &saved_summary()) && totals(&runtime).stale);
    assert_eq!(steps(main_of(&runtime)).len(), 3);
    // A new period that cannot be read has no figures: those shown were of another.
    for _ in 0..2 {
        here(&mut runtime, |main| refuse(main, "UsageReadError", "No."));
    }
    assert!(runtime.state.usage_together().totals.is_none());
}

#[test]
fn each_machine_goes_its_own_steps() {
    let mut runtime = scene("usage-many-scanning");
    let tower = |runtime: &mut Runtime<App>, said: Value| {
        answer(
            runtime.state.scripted_aside("env-tower").expect("Tower"),
            said,
        );
        settle(runtime);
    };
    let mut saved = tower_summary();
    for source in saved["sources"].as_array_mut().into_iter().flatten() {
        source["refreshing"] = json!(true);
    }
    tower(&mut runtime, saved);
    let both = totals(&runtime);
    assert!((both.usage.sessions - 110.0).abs() < 0.5);
    assert!(both.stale && both.reading);
    let asked = |runtime: &mut Runtime<App>| {
        steps(runtime.state.scripted_aside("env-tower").expect("Tower"))
    };
    assert_eq!(asked(&mut runtime), ["saved", "now"]);
    tower(&mut runtime, tower_summary());
    assert!(!totals(&runtime).stale);
    // "Desk" answered like an older server and is not asked again.
    assert_eq!(steps(main_of(&runtime)), ["saved"]);
    assert_eq!(asked(&mut runtime), ["saved", "now"]);
}
