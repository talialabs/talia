//! Settings, "Environments": the map of the machines and their links.

use rune::{ElementInfo, Runtime};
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
