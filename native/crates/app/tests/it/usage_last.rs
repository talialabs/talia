//! The usage of several machines side by side.

use rune::{Key, KeyEvent, Mods, Runtime};
use serde_json::Value;
use talia_native::app::App;
use talia_native::usage_many_scenes::tower_summary;
use talia_native::usage_scenes;
use talia_native_client::Action;
use talia_native_client::usage::SUMMARY;

use crate::{scene, settle};

fn asked_tower(runtime: &mut Runtime<App>) -> usize {
    let tower = runtime.state.scripted_aside("env-tower").expect("Tower");
    let talia_native::app::Server::Scripted(actions) = &tower.server else {
        panic!("a scripted server");
    };
    actions
        .iter()
        .filter(|action| matches!(action, Action::Call { call, .. } if call.method == SUMMARY))
        .count()
}

fn answer_tower(runtime: &mut Runtime<App>, summary: Value) {
    let tower = runtime.state.scripted_aside("env-tower").expect("Tower");
    usage_scenes::answer(tower, summary);
    settle(runtime);
}

fn sessions(runtime: &Runtime<App>) -> f64 {
    let together = runtime.state.usage_together();
    together.totals.expect("sums").usage.sessions
}

fn missing(runtime: &Runtime<App>) -> Vec<String> {
    runtime.state.usage_together().missing
}

#[test]
fn a_machine_that_has_not_answered_is_named_and_not_counted_as_zero() {
    let mut runtime = scene("usage-many-scanning");
    // Asked once, also after more frames.
    assert_eq!(asked_tower(&mut runtime), 1);
    assert_eq!(sessions(&runtime), 55.0);
    assert_eq!(
        missing(&runtime),
        [
            "Tower: Still scanning; not counted yet.",
            "Cellar: Not connected; not counted."
        ]
    );
    assert!(runtime.find("usage-left-out-0").is_some());
    answer_tower(&mut runtime, tower_summary());
    assert_eq!(sessions(&runtime), 110.0);
    assert_eq!(missing(&runtime), ["Cellar: Not connected; not counted."]);
    assert_eq!(asked_tower(&mut runtime), 1);
}

#[test]
fn the_header_chooses_which_machines_are_added_up() {
    let mut runtime = scene("usage-many");
    runtime.click("usage-machines-trigger");
    settle(&mut runtime);
    runtime.click("usage-machine-env-tower");
    settle(&mut runtime);
    assert_eq!(sessions(&runtime), 55.0);
    // The list stays open for the next choice.
    runtime.click("usage-machine-env-desk");
    settle(&mut runtime);
    runtime.click("usage-machine-env-cellar");
    settle(&mut runtime);
    assert!(runtime.state.usage_together().totals.is_none());
    assert!(runtime.find("usage-notice").is_some());
    runtime.click("usage-machines-all");
    settle(&mut runtime);
    assert_eq!(sessions(&runtime), 110.0);
}

#[test]
fn a_new_period_is_asked_of_every_machine() {
    let mut runtime = scene("usage-many");
    runtime.click("usage-days-7");
    settle(&mut runtime);
    assert_eq!(asked_tower(&mut runtime), 2);
    // The old sums stay, faded, until one has answered for the new period.
    assert!(
        runtime
            .state
            .usage_together()
            .totals
            .is_some_and(|totals| totals.stale)
    );
    answer_tower(&mut runtime, tower_summary());
    assert_eq!(sessions(&runtime), 55.0);
    assert_eq!(
        missing(&runtime),
        [
            "Desk: Still scanning; not counted yet.",
            "Cellar: Not connected; not counted."
        ]
    );
}

#[test]
fn a_new_price_offers_the_model_names_of_every_machine() {
    let mut runtime = scene("usage-many");
    let names = runtime.state.usage_model_names();
    assert!(names.iter().any(|one| one == "gpt-6-terra"), "{names:?}");
    runtime.click("usage-prices-open");
    settle(&mut runtime);
    runtime.click("prices-add");
    settle(&mut runtime);
    runtime.click("price-new:1-Model-names-trigger");
    settle(&mut runtime);
    runtime.click("price-new:1-Model-names-gpt-6-terra");
    settle(&mut runtime);
    let main = runtime.state.main().expect("the main screen");
    let editor = main.prices_editor().expect("the dialog");
    assert!(editor.rows().iter().any(|row| row.model() == "gpt-6-terra"));
}

#[test]
fn a_machine_is_pinned_above_the_others_once_the_list_is_opened_again() {
    let mut runtime = scene("usage-many");
    let order = |runtime: &Runtime<App>| {
        (runtime.state.usage_together().machines.into_iter())
            .map(|row| (row.1, row.4))
            .collect::<Vec<_>>()
    };
    let before = order(&runtime);
    assert!(before.iter().all(|one| !one.1), "{before:?}");
    runtime.click("usage-machines-trigger");
    settle(&mut runtime);
    let chosen = sessions(&runtime);
    runtime.click("usage-pin-env-cellar");
    settle(&mut runtime);
    // The row stays where it is while the list is open, and stays chosen.
    let held = order(&runtime);
    let names = |rows: &[(String, bool)]| rows.iter().map(|one| one.0.clone()).collect::<Vec<_>>();
    assert_eq!(names(&held), names(&before));
    assert!(held.iter().any(|one| one.0 == "Cellar" && one.1));
    assert_eq!(sessions(&runtime), chosen);
    runtime.click("usage-machines-trigger");
    settle(&mut runtime);
    runtime.click("usage-machines-trigger");
    settle(&mut runtime);
    assert_eq!(order(&runtime)[0], ("Cellar".to_owned(), true));
    runtime.click("usage-pin-env-cellar");
    settle(&mut runtime);
    assert!(order(&runtime).iter().all(|one| !one.1));

    // And by the web app's `thread.pin` on the row that has the keyboard.
    runtime.update(|_, tx| tx.focus("usage-machine-env-cellar".to_owned(), true));
    settle(&mut runtime);
    let mut keys = KeyEvent::from(Key::Text("p".into()));
    keys.mods = Mods {
        ctrl: true,
        shift: true,
        ..Mods::default()
    };
    runtime.key(keys);
    settle(&mut runtime);
    assert!(order(&runtime).iter().any(|one| one.0 == "Cellar" && one.1));
}
