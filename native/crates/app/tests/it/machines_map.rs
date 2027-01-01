//! Settings, "Environments": the map of the machines and their links.

use rune::{ElementInfo, Key, KeyEvent, MagnifyEvent, Mods, Runtime};
use serde_json::{Value, json};
use talia_native::app::{App, Server};
use talia_native::scenes;
use talia_native_client::Action;
use talia_native_client::client::Event;
use talia_native_client::machines_map::{Focus, node_id};

use crate::threads::wait_out_a_double_click;
use crate::{scene, scene_in, settle};

pub(crate) fn named(runtime: &Runtime<App>, key: &str) -> Vec<ElementInfo> {
    let all = runtime.elements().into_iter();
    all.filter(|one| !one.exiting && one.key.as_deref().is_some_and(|k| k.starts_with(key)))
        .collect()
}

pub(crate) fn says(runtime: &Runtime<App>, words: &str) -> bool {
    let all = runtime.elements();
    all.iter()
        .any(|one| !one.exiting && one.text.as_deref().is_some_and(|text| text.contains(words)))
}

pub(crate) fn press(runtime: &mut Runtime<App>, key: &str) {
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
fn removing_a_machine_is_asked_over_the_map() {
    let mut runtime = scene("machines-map-machine");
    crate::machines::in_row_menu(&mut runtime, "machine-remove:env-desk");
    let asks = runtime.elements();
    let named = asks.iter().find(|one| one.role == "alertdialog");
    let named = named.and_then(|one| one.accessible_name.as_deref());
    assert_eq!(named, Some("Remove Desk from this device?"));
}

#[test]
fn a_question_about_removal_goes_with_the_machine_it_is_about() {
    let mut runtime = scene("machines-map-machine");
    crate::machines::in_row_menu(&mut runtime, "machine-remove:env-desk");
    assert!(runtime.state.machines.removing.is_some());
    // The map lies under the question: what is chosen on it changes by itself alone.
    for other in ["env-attic", "env-desk"] {
        runtime.update(|app, _| app.choose_on_map(Focus::Node(node_id(other))));
        settle(&mut runtime);
        assert!(runtime.state.machines.removing.is_none());
    }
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
    // In a box as small as a machine's the number alone is drawn, and the whole is said.
    let more = named(&runtime, "map-stack-more:").remove(0);
    assert_eq!(more.accessible_name.as_deref(), Some("and 6 more"));
    assert!(says(&runtime, "+6") && !says(&runtime, "and 6 more"));
    press(&mut runtime, "map-stack-show");
    assert_eq!(named(&runtime, "map-node:env:env-node-").len(), 0);
}

#[test]
fn the_small_buttons_of_the_map_say_what_they_do() {
    let mut runtime = scene("machines-map-stack");
    let toggle = |runtime: &Runtime<App>| {
        let found = named(runtime, "map-stack-toggle:");
        (found[0].accessible_name.clone(), found[0].expanded)
    };
    let (name, open) = toggle(&runtime);
    assert_eq!(
        (name.as_deref(), open),
        (Some("Collapse these machines"), Some(true))
    );
    press(&mut runtime, "map-stack-show");
    let (name, open) = toggle(&runtime);
    let name = name.unwrap_or_default();
    assert!(
        name.starts_with("Show") && name.ends_with("on the map"),
        "{name}"
    );
    assert_eq!(open, Some(false));

    let runtime = scene("machines-map");
    let several = named(&runtime, "map-link-several").remove(0);
    assert_eq!(several.accessible_name.as_deref(), Some("Link several…"));
    // As the description too: what is only shown is not read aloud.
    let help = "Shift-click or Shift-drag to select several";
    assert_eq!(several.help.as_deref(), Some(help));
    assert_eq!(several.description.as_deref(), Some(help));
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

pub(crate) fn rect(runtime: &Runtime<App>, key: &str) -> [f32; 4] {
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

/// What the server of a machine was asked, with the numbers of the requests.
pub(crate) fn asked(
    runtime: &mut Runtime<App>,
    environment: &str,
    method: &str,
) -> Vec<(u64, Value)> {
    let main = runtime.state.screen_of_mut(environment).expect("a server");
    let Server::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    let calls = actions.iter().filter_map(|action| match action {
        Action::Call { number, call } if call.method == method => {
            Some((*number, call.payload.clone()))
        }
        _ => None,
    });
    calls.collect()
}

fn nothing_sent(runtime: &mut Runtime<App>) {
    for environment in ["env-desk", "env-tower"] {
        for method in ["peerLinks.link", "peerLinks.unlink"] {
            assert_eq!(asked(runtime, environment, method), [], "{environment}");
        }
    }
}

pub(crate) fn answer(runtime: &mut Runtime<App>, environment: &str, number: u64, answer: Value) {
    let environment = environment.to_owned();
    runtime.update(move |app, _| {
        let main = app.screen_of_mut(&environment).expect("a server");
        main.heard(Event::Answered {
            number,
            answer: Ok(answer),
        });
    });
    settle(runtime);
}

pub(crate) fn typed(runtime: &mut Runtime<App>, key: &str, words: &str) {
    runtime.click(key);
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

pub(crate) fn middle([x, y, width, height]: [f32; 4]) -> (f32, f32) {
    (x + width / 2.0, y + height / 2.0)
}

/// Draws the plus of `from` to the middle of `to`, and lets go of it there.
fn pull(runtime: &mut Runtime<App>, from: &str, to: &str) {
    let (x, y) = middle(rect(runtime, &format!("map-plus:env:{from}")));
    let (to_x, to_y) = middle(rect(runtime, to));
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.pointer_move(x + 8.0, y);
    runtime.pointer_move(to_x, to_y);
    settle(runtime);
    assert!(named(runtime, "map-pull-hint").len() == 1);
    assert_eq!(named(runtime, "link-dialog").len(), 0);
}

fn let_go(runtime: &mut Runtime<App>, over: &str) {
    let (x, y) = middle(rect(runtime, over));
    runtime.pointer_up(x, y);
    settle(runtime);
}

pub(crate) fn title(runtime: &Runtime<App>, key: &str) -> String {
    let all = named(runtime, key).into_iter();
    let dialog = { all }.find(|one| one.key.as_deref() == Some(key));
    let dialog = dialog.expect(key);
    dialog.accessible_name.expect("a name")
}

#[test]
fn a_plus_drawn_to_a_machine_only_opens_the_dialog_that_names_both() {
    let mut runtime = scene("machines-map");
    pull(&mut runtime, "env-tower", "map-node:env:env-shed");
    assert!(says(&runtime, "Link Tower to Shed…"));
    // The machine stands at the right edge of the map: the words are not cut off there.
    let (hint, canvas) = (
        rect(&runtime, "map-pull-hint"),
        rect(&runtime, "map-canvas"),
    );
    assert!(hint[0] >= canvas[0] && hint[0] + hint[2] <= canvas[0] + canvas[2]);
    let_go(&mut runtime, "map-node:env:env-shed");
    assert_eq!(title(&runtime, "link-dialog"), "Link Tower to Shed");
    assert!(says(&runtime, "What agents on Tower may do on Shed"));
    assert!(says(&runtime, "https://env-shed.example.ts.net"));
    nothing_sent(&mut runtime);
    press(&mut runtime, "link-cancel");
    assert_eq!(named(&runtime, "link-dialog").len(), 0);
    nothing_sent(&mut runtime);
}

#[test]
fn a_plus_goes_to_what_is_under_the_pointer_when_the_map_moves_too() {
    let mut runtime = scene("machines-map");
    let shed = "map-node:env:env-shed";
    pull(&mut runtime, "env-tower", shed);
    let (x, y) = middle(rect(&runtime, shed));
    // The map grows, and the machine goes away from its nearer edge, while the pointer holds still.
    let [_, over, _, high] = rect(&runtime, "map-canvas");
    let edge = if y - over < high / 2.0 {
        over
    } else {
        over + high
    };
    let grown = MagnifyEvent::new(0.9).at(x, edge).wheel(true);
    runtime.magnify_event(grown);
    settle(&mut runtime);
    let [left, top, width, height] = rect(&runtime, shed);
    let on = (left..=left + width).contains(&x) && (top..=top + height).contains(&y);
    assert!(!on, "the machine has to be somewhere else now");
    assert!(
        !says(&runtime, "Link Tower to Shed…"),
        "it is not under the pointer"
    );
    // It goes on to where the machine is now.
    let (x, y) = middle([left, top, width, height]);
    runtime.pointer_move(x, y);
    settle(&mut runtime);
    assert!(says(&runtime, "Link Tower to Shed…"));
    runtime.pointer_up(x, y);
    settle(&mut runtime);
    assert_eq!(title(&runtime, "link-dialog"), "Link Tower to Shed");
    nothing_sent(&mut runtime);
}

#[test]
fn a_plus_let_go_beside_a_machine_or_given_up_does_nothing() {
    let mut runtime = scene("machines-map");
    // On the app itself, which nothing links to.
    pull(&mut runtime, "env-tower", "map-node:client");
    assert!(says(&runtime, "Drop on a machine to link"));
    let_go(&mut runtime, "map-node:client");
    assert_eq!(named(&runtime, "link-dialog").len(), 0);
    pull(&mut runtime, "env-tower", "map-node:env:env-shed");
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert_eq!(named(&runtime, "map-pull").len(), 0);
    let_go(&mut runtime, "map-node:env:env-shed");
    assert_eq!(named(&runtime, "link-dialog").len(), 0);
    nothing_sent(&mut runtime);
}

#[test]
fn a_link_from_the_map_takes_a_code_and_goes_out_from_the_machine_that_links() {
    let mut runtime = scene("machines-map-linking");
    // Without a code nothing goes.
    press(&mut runtime, "link-send");
    nothing_sent(&mut runtime);
    let mut runtime = scene("machines-map-linking");
    // The address is there, so what is typed is the code.
    for letter in "MADE-UP".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    press(&mut runtime, "link-send");
    assert_eq!(asked(&mut runtime, "env-desk", "peerLinks.link"), []);
    let sent = asked(&mut runtime, "env-tower", "peerLinks.link");
    let [(number, payload)] = sent.as_slice() else {
        panic!("{} requests", sent.len());
    };
    assert_eq!(
        *payload,
        json!({
            "url": "https://env-shed.example.ts.net",
            "pairingCode": "MADE-UP",
            "access": "approval-required",
            "expectedEnvironmentId": "env-shed",
            "expectedLabel": "Shed",
        })
    );
    let lists = asked(&mut runtime, "env-tower", "peerLinks.list").len();
    answer(&mut runtime, "env-tower", *number, json!({"label": "Shed"}));
    assert_eq!(named(&runtime, "link-dialog").len(), 0);
    // The map asks for the links again.
    let again = asked(&mut runtime, "env-tower", "peerLinks.list").len();
    assert_eq!(again, lists + 1);
}

#[test]
fn another_address_is_no_longer_the_machine_that_was_named() {
    let mut runtime = scene("machines-map-linking");
    typed(&mut runtime, "link-code", "FIRST");
    typed(&mut runtime, "link-address", "x");
    assert_eq!(
        title(&runtime, "link-dialog"),
        "Link Tower to another machine"
    );
    // The code was for the other address, and is gone.
    press(&mut runtime, "link-send");
    nothing_sent(&mut runtime);
    typed(&mut runtime, "link-code", "SECOND");
    press(&mut runtime, "link-send");
    let sent = asked(&mut runtime, "env-tower", "peerLinks.link");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].1["pairingCode"], "SECOND");
    assert!(sent[0].1.get("expectedEnvironmentId").is_none());
}

#[test]
fn a_machine_linked_one_way_can_be_linked_back() {
    let mut runtime = scene("machines-map-link");
    assert_eq!(named(&runtime, "map-link-back:").len(), 0);
    // Tower links to none any more.
    let lists = asked(&mut runtime, "env-tower", "peerLinks.list");
    let number = lists.last().expect("a request").0;
    answer(&mut runtime, "env-tower", number, json!({"links": []}));
    runtime.update(|app, _| {
        let main = app.screen_of_mut("env-tower").expect("Tower");
        main.handoff.links = Some(Ok(Vec::new()));
    });
    settle(&mut runtime);
    let back = named(&runtime, "map-link-back:");
    let key = back.first().expect("the button").key.clone();
    press(&mut runtime, &key.expect("a key"));
    assert_eq!(title(&runtime, "link-dialog"), "Link Tower to Desk");
    // Desk is known here only at an address of this device, which leads Tower to itself.
    assert!(says(&runtime, "This app has no address for Desk"));
    nothing_sent(&mut runtime);
}

#[test]
fn a_link_is_forgotten_from_the_map_only_after_the_question() {
    let mut runtime = scene("machines-map-forget");
    assert_eq!(
        title(&runtime, "link-question"),
        "Forget the link from Tower to Desk?"
    );
    assert!(says(&runtime, "Agents on Tower stop working on Desk"));
    press(&mut runtime, "link-keep");
    assert_eq!(named(&runtime, "link-question").len(), 0);
    nothing_sent(&mut runtime);

    let mut runtime = scene("machines-map-forget");
    wait_out_a_double_click(&mut runtime);
    press(&mut runtime, "link-forget-yes:env-desk");
    assert_eq!(asked(&mut runtime, "env-desk", "peerLinks.unlink"), []);
    let sent = asked(&mut runtime, "env-tower", "peerLinks.unlink");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].1, json!({"environmentId": "env-desk"}));
}

#[test]
fn links_on_the_map_are_changed_only_by_a_session_known_to_be_allowed() {
    let mut runtime = scene("machines-map-link");
    assert_eq!(named(&runtime, "map-link-forget:").len(), 2);
    assert_eq!(named(&runtime, "map-plus:").len(), 2);
    runtime.update(|app, _| {
        let main = app.screen_of_mut("env-tower").expect("Tower");
        main.handoff.may_link = None;
    });
    settle(&mut runtime);
    assert_eq!(named(&runtime, "map-link-forget:").len(), 1);
    let plus = named(&runtime, "map-plus:");
    let left: Vec<&str> = plus.iter().filter_map(|one| one.key.as_deref()).collect();
    assert_eq!(left, ["map-plus:env:env-desk"]);
}

#[test]
fn leaving_the_map_drops_the_dialog_and_its_code() {
    let mut runtime = scene("machines-map-linking");
    typed(&mut runtime, "link-code", "MADE-UP");
    runtime.update(|app, _| app.main_mut().expect("the screen").close_settings());
    settle(&mut runtime);
    let main = runtime.state.screen_of_mut("env-tower").expect("Tower");
    assert!(main.handoff.link.form.is_none());
}
