//! Settings, limits, accounts and the servers this app knows.

use rune::Runtime;
use talia_native::app::App;

use crate::window::main_of;
use crate::{scene, settle};

fn said(runtime: &Runtime<App>, key: &str) -> String {
    let elements = runtime.elements();
    let element = elements
        .iter()
        .find(|one| one.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("no {key}"));
    element.label.clone().unwrap_or_default()
}

#[test]
fn the_card_shows_what_is_left_of_the_limits() {
    let runtime = scene("limits");
    assert!(said(&runtime, "limit-five_hour").starts_with("Session: 54% left"));
    assert!(said(&runtime, "limit-seven_day").starts_with("Weekly: 59% left"));
    // A week of another model than the thread's is folded away.
    assert!(runtime.find("limit-seven_day_fable").is_none());
    assert!(runtime.find("limits-more").is_some());
    // Nothing is low, so nothing is said above the message field.
    assert!(runtime.find("low-limit").is_none());
}

#[test]
fn the_folded_limits_open_and_close() {
    let mut runtime = scene("limits");
    runtime.click("limits-more");
    settle(&mut runtime);
    assert!(said(&runtime, "limit-seven_day_fable").starts_with("Weekly · Fable: 88% left"));
    runtime.click("limits-more");
    settle(&mut runtime);
    assert!(runtime.find("limit-seven_day_fable").is_none());
}

#[test]
fn a_nearly_spent_session_is_said_until_it_is_put_away() {
    let mut runtime = scene("limits-low");
    assert_eq!(said(&runtime, "low-limit"), "Claude usage low, 14% left");
    runtime.click("low-dismiss");
    settle(&mut runtime);
    assert!(runtime.find("low-limit").is_none());
}

#[test]
fn the_notice_offers_another_provider() {
    let mut runtime = scene("limits-low");
    runtime.click("low-switch");
    settle(&mut runtime);
    let chosen = main_of(&runtime).selection().expect("a model");
    assert_eq!(chosen.instance_id, "codex");
    assert_eq!(chosen.model, "gpt-6-sol");
    assert!(runtime.find("low-limit").is_none());
}
