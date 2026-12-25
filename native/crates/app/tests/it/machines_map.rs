//! Settings, "Environments": the map of the machines and their links.

use rune::{ElementInfo, Key, KeyEvent, MagnifyEvent, Mods, Runtime};
use talia_native::app::App;
use talia_native::scenes;

use crate::{scene, scene_in, settle};

fn named(runtime: &Runtime<App>, key: &str) -> Vec<ElementInfo> {
    let all = runtime.elements().into_iter();
    all.filter(|one| !one.exiting && one.key.as_deref().is_some_and(|k| k.starts_with(key)))
        .collect()
}

fn says(runtime: &Runtime<App>, words: &str) -> bool {
    let all = runtime.elements();
    all.iter()
        .any(|one| !one.exiting && one.text.as_deref().is_some_and(|text| text.contains(words)))
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    runtime.click(key);
    settle(runtime);
}

#[test]
fn a_machine_on_the_map_says_what_it_is_and_opens_with_its_links() {
    let mut runtime = scene("machines-map");
    assert_eq!(named(&runtime, "map-node:").len(), 6);
    assert!(says(&runtime, "5 machines, 5 links"));
    assert!(says(&runtime, "3 need attention"));
    let desk = named(&runtime, "map-node:env:env-desk");
    let name = desk[0].accessible_name.as_deref().unwrap_or_default();
    assert!(
        name.contains("Desk, 3 links out, This device: In use"),
        "{name}"
    );

    press(&mut runtime, "map-node:env:env-desk");
    assert!(says(&runtime, "Links to 3 machines"));
    assert!(says(&runtime, "Linked from 1 machine"));
    assert_eq!(named(&runtime, "machine:env-desk").len(), 1);
    // Pressed again it is let go.
    press(&mut runtime, "map-node:env:env-desk");
    assert!(says(&runtime, "5 machines, 5 links"));
}

#[test]
fn a_link_both_ways_is_told_as_two_and_leads_to_its_ends() {
    let mut runtime = scene("machines-map-link");
    assert!(says(&runtime, "Two links, one each way."));
    assert_eq!(named(&runtime, "map-link-details:").len(), 2);
    assert!(says(&runtime, "Allow commands and edits without prompts."));
    let to = named(&runtime, "map-link-to:")[0]
        .key
        .clone()
        .expect("a key");
    press(&mut runtime, &to);
    assert_eq!(named(&runtime, "map-link-details:").len(), 0);
    assert!(says(&runtime, "Links to"));
}

#[test]
fn removing_a_machine_is_asked_under_the_map() {
    let mut runtime = scene("machines-map-machine");
    press(&mut runtime, "machine-remove:env-desk");
    let asks = runtime.elements();
    assert!(asks.iter().any(|one| one.path.contains("remove-question")));
}

#[test]
fn a_question_about_removal_goes_with_the_machine_it_is_about() {
    let mut runtime = scene("machines-map-machine");
    press(&mut runtime, "machine-remove:env-desk");
    assert!(runtime.state.machines.removing.is_some());
    press(&mut runtime, "map-node:env:env-attic");
    assert!(runtime.state.machines.removing.is_none());
    press(&mut runtime, "map-node:env:env-desk");
    let all = runtime.elements();
    let asks = |one: &ElementInfo| !one.exiting && one.path.contains("remove-question");
    assert!(!all.iter().any(asks));
}

#[test]
fn a_stack_opens_and_closes_and_lists_every_machine() {
    let mut runtime = scene("machines-map-stack");
    assert!(says(&runtime, "30 machines · Desk · Auto · 27 reachable"));
    assert_eq!(named(&runtime, "map-member:").len(), 30);
    // Twenty-four are drawn on the map, and one card stands for the rest.
    assert_eq!(named(&runtime, "map-node:env:env-node-").len(), 24);
    assert!(says(&runtime, "and 6 more"));
    press(&mut runtime, "map-stack-show");
    assert_eq!(named(&runtime, "map-node:env:env-node-").len(), 0);
}

#[test]
fn a_narrow_page_has_the_list_and_a_wide_one_both() {
    let mut runtime = scene("machines-map");
    assert_eq!(named(&runtime, "machines-map").len(), 1);
    press(&mut runtime, "environments-as-list");
    assert_eq!(named(&runtime, "machines-map").len(), 0);
    assert_eq!(named(&runtime, "saved-environments").len(), 1);

    let narrow = scene_in("machines-map", (500.0, 700.0), || scenes::NOW);
    assert_eq!(named(&narrow, "machines-map").len(), 0);
    assert_eq!(named(&narrow, "environments-as-map").len(), 0);
    assert_eq!(named(&narrow, "saved-environments").len(), 1);
}

fn rect(runtime: &Runtime<App>, key: &str) -> [f32; 4] {
    named(runtime, key).first().expect(key).rect
}

/// How far it is from where it was.
fn moved(runtime: &Runtime<App>, key: &str, from: [f32; 4]) -> [f32; 2] {
    let to = rect(runtime, key);
    [to[0] - from[0], to[1] - from[1]]
}

#[test]
fn the_map_follows_a_drag_and_goes_back_to_the_whole() {
    const DESK: &str = "map-node:env:env-desk";
    let mut runtime = scene("machines-map-machine");
    let before = rect(&runtime, DESK);
    let canvas = rect(&runtime, "map-canvas");
    // Empty ground, between the card of the app and the lower edge.
    let (x, y) = (canvas[0] + 40.0, canvas[1] + canvas[3] - 20.0);
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.pointer_move(x + 30.0, y - 12.0);
    runtime.pointer_up(x + 30.0, y - 12.0);
    settle(&mut runtime);
    let [dx, dy] = moved(&runtime, DESK, before);
    assert!(
        (dx - 30.0).abs() < 1.0 && (dy + 12.0).abs() < 1.0,
        "{dx} {dy}"
    );
    // What is chosen stays: this was no press on the ground.
    assert!(says(&runtime, "Links to 3 machines"));

    press(&mut runtime, "map-larger");
    assert!(rect(&runtime, DESK)[2] > before[2] * 1.2);
    press(&mut runtime, "map-fit");
    let [dx, dy] = moved(&runtime, DESK, before);
    assert!(dx.abs() < 1.0 && dy.abs() < 1.0, "{dx} {dy}");
    assert!((rect(&runtime, DESK)[2] - before[2]).abs() < 1.0);
}

#[test]
fn a_stack_that_opens_stays_where_it_is() {
    let mut runtime = scene("machines-map-stack");
    press(&mut runtime, "map-stack-show");
    let closed = rect(&runtime, "map-stack:");
    press(&mut runtime, "map-stack-show");
    let [dx, dy] = moved(&runtime, "map-stack:", closed);
    assert!(dx.abs() < 1.0 && dy.abs() < 1.0, "{dx} {dy}");
}

#[test]
fn every_step_of_the_wheel_counts_and_none_glides() {
    const DESK: &str = "map-node:env:env-desk";
    let mut runtime = scene("machines-map");
    let before = rect(&runtime, DESK);
    // Both before the next picture, about the corner of a card.
    for _ in 0..2 {
        runtime.magnify_event(
            MagnifyEvent::new(0.2)
                .at(before[0] + 1.0, before[1] + 1.0)
                .wheel(true),
        );
    }
    runtime.frame(1.0 / 60.0);
    let at_once = rect(&runtime, DESK);
    assert!((at_once[2] / before[2] - 1.44).abs() < 0.02, "{at_once:?}");
    let [dx, dy] = moved(&runtime, DESK, before);
    assert!(dx.abs() < 2.0 && dy.abs() < 2.0, "{dx} {dy}");
    settle(&mut runtime);
    let [dx, dy] = moved(&runtime, DESK, at_once);
    assert!(dx.abs() < 0.5 && dy.abs() < 0.5, "{dx} {dy}");
}

#[test]
fn escape_clears_the_filter_of_a_stack_and_leaving_the_map_the_search() {
    let mut runtime = scene("machines-map-found");
    runtime.click("map-members-find");
    settle(&mut runtime);
    runtime.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    settle(&mut runtime);
    // The page is still there, with every machine of the stack.
    assert_eq!(named(&runtime, "map-member:").len(), 30);
    assert!(says(&runtime, "1 match"));
    press(&mut runtime, "environments-as-list");
    press(&mut runtime, "environments-as-map");
    assert!(!says(&runtime, "1 match"));
}

#[test]
fn a_machine_is_found_by_its_name() {
    let mut runtime = scene("machines-map");
    runtime.click("map-find");
    settle(&mut runtime);
    for letter in "SHED".chars() {
        runtime.key(KeyEvent {
            key: Key::Text(letter.to_string()),
            mods: Mods::default(),
        });
    }
    settle(&mut runtime);
    assert!(says(&runtime, "1 match"));
    runtime.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    settle(&mut runtime);
    assert!(says(&runtime, "Known only through a link"));

    let runtime = scene("machines-map-found");
    assert!(says(&runtime, "1 of 30"));
    assert_eq!(named(&runtime, "map-member:").len(), 1);
}
