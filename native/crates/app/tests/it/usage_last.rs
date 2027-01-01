//! The usage of several machines side by side.

use rune::{Color, ElementInfo, Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::usage_many_scenes::{tower_settings, tower_summary};
use talia_native::{usage_rest_scenes, usage_scenes};
use talia_native_client::usage::SUMMARY;
use talia_native_client::{Action, Event, NOT_REACHED, Refusal};

use crate::{scene, scene_in, settle};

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

/// The button itself: what holds its menu has the same key.
fn button(runtime: &Runtime<App>, key: &str) -> ElementInfo {
    let mut all = runtime.elements().into_iter();
    let found =
        all.find(|one| !one.exiting && one.role == "button" && one.key.as_deref() == Some(key));
    found.unwrap_or_else(|| panic!("no {key}"))
}

/// The colour of the sign on a button.
fn sign_of(runtime: &Runtime<App>, key: &str) -> Color {
    let path = button(runtime, key).path;
    let mut all = runtime.elements().into_iter();
    let sign = all
        .find(|one| one.path.starts_with(&path) && one.text.is_none() && one.text_color.is_some());
    sign.and_then(|one| one.text_color).expect("its sign")
}

#[test]
fn a_machine_that_cannot_report_is_a_red_warning_in_the_header() {
    let mut runtime = scene("usage-many");
    let red = runtime.state.look(false).failed;
    let machines = "usage-machines-trigger";
    assert_ne!(sign_of(&runtime, machines), red);
    runtime.click("usage-days-7");
    settle(&mut runtime);
    // What it saved, and then the files themselves.
    for _ in 0..2 {
        let tower = runtime.state.scripted_aside("env-tower").expect("Tower");
        usage_scenes::refuse(tower, "UsageReadError", "The disk is full.");
        settle(&mut runtime);
    }
    assert_eq!(sign_of(&runtime, machines), red);
    let name = button(&runtime, machines).accessible_name;
    assert_eq!(
        name.as_deref(),
        Some("All environments, some environments could not report usage")
    );
}

#[test]
fn in_a_narrow_window_the_period_is_a_button_that_says_what_it_chooses() {
    let runtime = scene_in("usage-many", (400.0, 860.0), || talia_native::scenes::NOW);
    let period = button(&runtime, "usage-period-trigger");
    let name = period.accessible_name.unwrap_or_default();
    assert!(name.starts_with("Usage period: "), "{name}");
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
    runtime.click("usage-machines-trigger");
    settle(&mut runtime);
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
        shift: true,
        ..crate::keyboard::primary()
    };
    runtime.key(keys);
    settle(&mut runtime);
    assert!(order(&runtime).iter().any(|one| one.0 == "Cellar" && one.1));
}

/// The writes of the settings a machine was asked for, by number.
fn price_writes(runtime: &mut Runtime<App>, tower: bool) -> Vec<(u64, Value)> {
    let main = if tower {
        runtime.state.scripted_aside("env-tower")
    } else {
        runtime.state.main_mut()
    };
    let talia_native::app::Server::Scripted(actions) = &main.expect("a screen").server else {
        panic!("a scripted server");
    };
    actions
        .iter()
        .filter_map(|action| match action {
            Action::Call { number, call } if call.method == "server.updateSettings" => {
                Some((*number, call.payload["patch"].clone()))
            }
            _ => None,
        })
        .collect()
}

fn answer_write(
    runtime: &mut Runtime<App>,
    tower: bool,
    number: u64,
    answer: Result<Value, Refusal>,
) {
    let main = if tower {
        runtime.state.scripted_aside("env-tower")
    } else {
        runtime.state.main_mut()
    };
    main.expect("a screen")
        .heard(Event::Answered { number, answer });
    settle(runtime);
}

fn named(runtime: &Runtime<App>, key: &str) -> Option<String> {
    let elements = runtime.elements().into_iter();
    let mut found = elements.filter(|one| one.key.as_deref().is_some_and(|one| one.ends_with(key)));
    found.find_map(|one| one.accessible_name)
}

fn type_into(runtime: &mut Runtime<App>, key: &str, words: &str) {
    runtime.click(key);
    settle(runtime);
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

#[test]
fn one_price_goes_to_each_machine_and_only_the_failed_one_again() {
    let mut runtime = scene("usage-many-prices");
    let targets = |runtime: &Runtime<App>| {
        let main = runtime.state.main().expect("a screen");
        main.price_table().expect("the table").targets.len()
    };
    // By the keyboard, which stays on the button while it runs and after a failure.
    let save = |runtime: &mut Runtime<App>| {
        let mut all = runtime.elements().into_iter();
        let held = all.find(|one| one.focused).and_then(|one| one.key);
        assert_eq!(held.as_deref(), Some("prices-save"));
        runtime.key(KeyEvent::from(Key::Enter));
        settle(runtime);
    };
    // All three of the page, also the one that is not connected: it says so when written to.
    assert_eq!(targets(&runtime), 3);
    // They differ in this rate: it says so, and each keeps its own until one is typed.
    type_into(&mut runtime, "price-model:gpt-6-sol-Rate(0)", "3");
    runtime.update(|_, tx| tx.focus("prices-save", true));
    settle(&mut runtime);
    save(&mut runtime);
    let desk = price_writes(&mut runtime, false);
    let tower = price_writes(&mut runtime, true);
    assert_eq!((desk.len(), tower.len()), (1, 1));
    for write in [&desk[0].1, &tower[0].1] {
        assert_eq!(
            write["usagePriceOverrides"]["gpt-6-sol"]["inputCostPerMillionTokens"],
            json!(3)
        );
    }
    // Nothing is pressed or changed again while it runs.
    save(&mut runtime);
    assert_eq!(price_writes(&mut runtime, false).len(), 1);

    let mut saved = usage_rest_scenes::settings();
    saved["usagePriceOverrides"]["gpt-6-sol"]["inputCostPerMillionTokens"] = json!(3);
    answer_write(&mut runtime, false, desk[0].0, Ok(saved));
    let lost = Refusal {
        tag: NOT_REACHED.to_owned(),
        text: "The connection was lost.".to_owned(),
    };
    answer_write(&mut runtime, true, tower[0].0, Err(lost));
    assert_eq!(
        named(&runtime, "prices-result:env-desk").as_deref(),
        Some("Desk: Saved")
    );
    assert_eq!(
        named(&runtime, "prices-result:env-tower").as_deref(),
        Some("Tower: No answer came; it may have been done.")
    );
    assert_eq!(
        named(&runtime, "prices-result:env-cellar").as_deref(),
        Some("Cellar: Not saved: Offline")
    );
    assert_eq!(
        named(&runtime, "prices-save").as_deref(),
        Some("Retry failed saves")
    );

    save(&mut runtime);
    assert_eq!(price_writes(&mut runtime, false).len(), 1);
    let again = price_writes(&mut runtime, true);
    assert_eq!(again.len(), 2);
    assert_eq!(again[1].1, tower[0].1);
    let mut saved = tower_settings();
    saved["usagePriceOverrides"]["gpt-6-sol"]["inputCostPerMillionTokens"] = json!(3);
    answer_write(&mut runtime, true, again[1].0, Ok(saved));
    assert_eq!(
        named(&runtime, "prices-result:env-tower").as_deref(),
        Some("Tower: Saved")
    );
}

#[test]
fn a_machine_taken_out_of_apply_to_is_not_written() {
    let mut runtime = scene("usage-many-prices");
    runtime.click("prices-apply-trigger");
    settle(&mut runtime);
    runtime.click("prices-apply-env-tower");
    settle(&mut runtime);
    runtime.click("prices-apply-trigger");
    settle(&mut runtime);
    type_into(&mut runtime, "price-model:gpt-6-sol-Rate(0)", "3");
    runtime.click("prices-save");
    settle(&mut runtime);
    assert_eq!(price_writes(&mut runtime, false).len(), 1);
    assert!(price_writes(&mut runtime, true).is_empty());
}

/// After a reset nothing stands behind the names, so there is room for them in the narrowest window.
#[test]
fn the_accounts_keep_their_names_after_a_reset() {
    let late = || talia_native::scenes::NOW + 30 * 86_400_000;
    let runtime = scene_in("usage-limits-three", (400.0, 860.0), late);
    let all = runtime.elements();
    let card = |one: &&ElementInfo| one.path.contains("usage-card-claudeAgent-");
    let said: Vec<&str> = { all.iter().filter(card) }
        .filter_map(|one| one.text.as_deref())
        .collect();
    for name in ["Work", "Spare", "Night"] {
        assert!(
            said.iter().any(|one| one.contains(name)),
            "{name}: {said:?}"
        );
    }
    // The word is no larger than the one behind it, unlike a number.
    let tall = |words: &str| {
        let all = { all.iter().filter(card) }.filter(|one| one.text.as_deref() == Some(words));
        all.map(|one| one.rect[3]).fold(0.0, f32::max)
    };
    assert!(tall("reset") > 0.0 && tall("reset") < tall("Weekly") + 1.0);
}
