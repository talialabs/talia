//! An agent on "Desk" asks for a machine: the card's dialog lists "Tower", "Attic" and "Porch", all
//! made up.

use rune::Runtime;
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native_client::Refusal;
use talia_native_client::handoff::Link;
use talia_native_client::link_request::METHOD;

use crate::link_one::connected;
use crate::link_several::{access, answer, code, ends, off, refuse_code, wants};
use crate::machines_map::{asked, named, press, says, title, typed};
use crate::mcp_sign_in::press as press_named;
use crate::{scene, settle};

fn sent(runtime: &mut Runtime<App>) -> Vec<Value> {
    let all = asked(runtime, "env-desk", METHOD).into_iter();
    all.map(|(_, payload)| payload).collect()
}

fn linked(urls: &[&str], id: &str, label: &str, access: &str, code: &str) -> Value {
    json!({"threadId": "t1", "turnItemId": "waits", "answer": {"type": "link",
        "environmentId": id, "label": label, "urls": urls, "access": access,
        "pairingCode": code}})
}

const ATTIC: [&str; 1] = ["https://env-attic.example.ts.net"];

fn open(runtime: &Runtime<App>) -> bool {
    let main = runtime.state.main().expect("the main screen");
    main.link_cards.dialog().is_some()
}

#[test]
fn the_agents_words_pick_the_machine_and_nobody_types_a_code() {
    let mut runtime = scene("link-asked");
    assert_eq!(title(&runtime, "link-asked"), "Link Desk to Attic");
    assert!(says(&runtime, "gets the pairing code from Attic itself"));
    assert!(says(&runtime, ATTIC[0]));
    // Full access is only what the agent wants.
    assert!(says(&runtime, "The agent asked for: my attic, full access"));
    assert!(says(&runtime, "The agent asked for: Full access."));
    assert!(named(&runtime, "address").is_empty());
    // To open the card asks for nothing there.
    assert_eq!(access(&mut runtime, "env-attic"), []);
    press(&mut runtime, "answer-link");
    let all = access(&mut runtime, "env-attic");
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].1, wants("approval-required"));
    assert!(sent(&mut runtime).is_empty());

    code(&mut runtime, "env-attic", "ATTIC-CODE");
    assert_eq!(
        sent(&mut runtime),
        [linked(
            &ATTIC,
            "env-attic",
            "Attic",
            "approval-required",
            "ATTIC-CODE"
        )]
    );
    assert!(!says(&runtime, "ATTIC-CODE"));
    answer(&mut runtime, "env-desk", METHOD, Ok(Value::Null));
    assert!(!open(&runtime));
    // The server says yes to a link that failed too, so the code is ended in any case.
    let ended = access(&mut runtime, "env-attic");
    assert_eq!(ended.last().expect("an end").1, ends("id-of-ATTIC-CODE"));
}

#[test]
fn words_that_name_no_machine_pick_none() {
    let mut runtime = scene("link-asked-list");
    for id in ["env-tower", "env-attic", "env-porch", "another-address"] {
        let rows = named(&runtime, &format!("link-machine-option-{id}"));
        assert!(!rows.is_empty(), "{id}");
    }
    assert!(named(&runtime, "link-machine-option-env-desk").is_empty());
    assert!(off(&runtime, "answer-link"));
    press(&mut runtime, "link-machine-option-another-address");
    typed(&mut runtime, "address", "https://anchor.example.test");
    assert!(says(&runtime, "Check this address"));
    typed(&mut runtime, "code", "FOR-ANCHOR");
    press(&mut runtime, "answer-link");
    let sent = sent(&mut runtime);
    assert_eq!(
        sent[0]["answer"],
        json!({"type": "link", "urls": ["https://anchor.example.test"],
            "access": "approval-required", "pairingCode": "FOR-ANCHOR"})
    );
}

#[test]
fn a_machine_that_is_linked_is_used_as_it_is() {
    let mut runtime = scene("link-asked-linked");
    assert!(says(
        &runtime,
        "Desk is already linked to Tower, with: Full access."
    ));
    assert!(named(&runtime, "code").is_empty());
    assert!(named(&runtime, "link-access").is_empty());
    press(&mut runtime, "answer-link");
    assert_eq!(
        sent(&mut runtime),
        [json!({"threadId": "t1", "turnItemId": "waits",
            "answer": {"type": "use-existing", "environmentId": "env-tower"}})]
    );
    assert_eq!(access(&mut runtime, "env-tower"), []);
}

#[test]
fn an_address_of_a_known_machine_is_that_machine() {
    let mut runtime = scene("link-asked-address");
    // The agent chose, so there is no list.
    assert!(named(&runtime, "link-machine").is_empty());
    assert_eq!(title(&runtime, "link-asked"), "Link Desk to Attic");
    assert!(!says(&runtime, "Check this address"));
    press(&mut runtime, "answer-link");
    code(&mut runtime, "env-attic", "ATTIC-CODE");
    let sent = sent(&mut runtime);
    // The code goes to the app's own address, and not to the agent's.
    assert_eq!(sent[0]["answer"]["urls"], json!(ATTIC));
    assert_eq!(sent[0]["answer"]["environmentId"], "env-attic");
}

#[test]
fn a_machine_that_is_another_one_since_the_press_gets_no_code() {
    let mut runtime = scene("link-asked");
    press(&mut runtime, "answer-link");
    runtime.update(|app, _| {
        let known = app.machines.known.iter_mut();
        let attic = { known }.find(|one| one.environment_id == "env-attic");
        attic.expect("Attic").origin = "https://elsewhere.example.test".to_owned();
    });
    code(&mut runtime, "env-attic", "ATTIC-CODE");
    assert!(sent(&mut runtime).is_empty());
    assert!(says(&runtime, "another one since you pressed Link"));
    let ended = access(&mut runtime, "env-attic");
    assert_eq!(ended.last().expect("an end").1, ends("id-of-ATTIC-CODE"));
    assert!(!off(&runtime, "answer-link"), "it can be tried again");
}

#[test]
fn a_code_that_comes_after_the_thread_was_left_is_ended() {
    let mut runtime = scene("link-asked");
    press(&mut runtime, "answer-link");
    runtime.update(|app, _| app.main_mut().expect("the screen").open_thread("t2"));
    code(&mut runtime, "env-attic", "LATE");
    assert!(sent(&mut runtime).is_empty());
    let ended = access(&mut runtime, "env-attic");
    assert_eq!(ended.last().expect("an end").1, ends("id-of-LATE"));
}

#[test]
fn a_machine_that_gives_no_code_takes_one_that_is_typed() {
    let mut runtime = scene("link-asked");
    press(&mut runtime, "answer-link");
    refuse_code(&mut runtime, "env-attic");
    assert!(says(&runtime, "Could not get a pairing code there"));
    assert!(off(&runtime, "answer-link"));
    typed(&mut runtime, "code", "BY-HAND");
    press(&mut runtime, "answer-link");
    assert_eq!(
        sent(&mut runtime),
        [linked(
            &ATTIC,
            "env-attic",
            "Attic",
            "approval-required",
            "BY-HAND"
        )]
    );
    // A refusal is said in the dialog, which stays.
    let refused = Refusal {
        tag: "PeerLinkRequestError".to_owned(),
        text: json!({"reason": "already_answered"}).to_string(),
    };
    answer(&mut runtime, "env-desk", METHOD, Err(refused));
    assert!(says(&runtime, "This link request was already answered."));
}

#[test]
fn a_machine_that_was_away_is_asked_for_a_code_again() {
    let mut runtime = scene("link-asked");
    press(&mut runtime, "answer-link");
    refuse_code(&mut runtime, "env-attic");
    assert!(says(&runtime, "Could not get a pairing code there"));
    connected(&mut runtime, "env-attic", false);
    assert!(!named(&runtime, "link-away").is_empty());
    assert!(!says(&runtime, "Could not get a pairing code there"));
    press(&mut runtime, "link-by-hand");
    assert!(named(&runtime, "link-away").is_empty());
    connected(&mut runtime, "env-attic", true);
    assert!(says(&runtime, "gets the pairing code from Attic itself"));
    assert!(!off(&runtime, "answer-link"));
    connected(&mut runtime, "env-attic", false);
    assert!(!named(&runtime, "link-away").is_empty());
}

#[test]
fn a_code_is_for_the_machine_it_was_typed_for() {
    let mut runtime = scene("link-asked-away");
    assert!(!named(&runtime, "link-away").is_empty());
    assert!(off(&runtime, "answer-link"));
    press(&mut runtime, "link-by-hand");
    typed(&mut runtime, "code", "FOR-PORCH");
    assert!(!off(&runtime, "answer-link"));
    press(&mut runtime, "link-machine-trigger");
    press(&mut runtime, "link-machine-option-another-address");
    let main = runtime.state.main().expect("the main screen");
    let open = main.link_cards.dialog().expect("a dialog");
    assert_eq!(open.code.text.to_string(), "");
    assert!(off(&runtime, "answer-link"));
}

const LIST: &str = "peerLinks.list";

fn read_only(id: &str, label: &str, url: &str) -> Value {
    json!({"environmentId": id, "label": label, "urls": [url], "access": "read-only",
        "status": "reachable"})
}

/// The dialog is closed and opened again: it asks for the list of links anew.
fn opened_again(runtime: &mut Runtime<App>) {
    press_named(runtime, "Cancel");
    assert!(!open(runtime));
    press_named(runtime, "Choose machine…");
    assert!(open(runtime));
}

#[test]
fn nothing_is_linked_before_the_list_of_links_is_there() {
    let mut runtime = scene("link-asked");
    opened_again(&mut runtime);
    // The list from before says nothing.
    assert!(says(&runtime, "Looking at what is linked already…"));
    assert!(off(&runtime, "answer-link"));
    let refused = Refusal {
        tag: String::new(),
        text: "Desk is busy.".to_owned(),
    };
    answer(&mut runtime, "env-desk", LIST, Err(refused));
    assert!(says(&runtime, "Could not see what is linked already."));
    assert!(off(&runtime, "answer-link"));
    press(&mut runtime, "link-lists-again");
    assert!(says(&runtime, "Looking at what is linked already…"));
    let links = json!({"links": [read_only("env-attic", "Attic", ATTIC[0])]});
    answer(&mut runtime, "env-desk", LIST, Ok(links));
    // It is linked, for reading: that stays, and nothing makes more of it.
    assert!(says(
        &runtime,
        "Desk is already linked to Attic, with: Read only."
    ));
    press(&mut runtime, "answer-link");
    assert_eq!(
        sent(&mut runtime)[0]["answer"],
        json!({"type": "use-existing", "environmentId": "env-attic"})
    );
    assert_eq!(access(&mut runtime, "env-attic"), []);
}

fn links(runtime: &mut Runtime<App>, link: &Value) {
    let link: Link = serde_json::from_value(link.clone()).expect("a link");
    runtime.update(|app, _| {
        app.main_mut().expect("the screen").handoff.links = Some(Ok(vec![link]));
    });
    settle(runtime);
}

#[test]
fn a_link_that_came_since_the_press_stays_as_it_is() {
    let mut runtime = scene("link-asked");
    press(&mut runtime, "answer-link");
    links(&mut runtime, &read_only("env-attic", "Attic", ATTIC[0]));
    code(&mut runtime, "env-attic", "ATTIC-CODE");
    assert!(sent(&mut runtime).is_empty());
    let ended = access(&mut runtime, "env-attic");
    assert_eq!(ended.last().expect("an end").1, ends("id-of-ATTIC-CODE"));
    assert!(says(&runtime, "already linked to Attic, with: Read only."));
}

#[test]
fn an_address_that_is_linked_says_what_another_link_replaces() {
    let mut runtime = scene("link-asked-list");
    let shed = "https://shed.example.test";
    links(&mut runtime, &read_only("env-shed", "Shed", shed));
    press(&mut runtime, "link-machine-option-another-address");
    typed(&mut runtime, "address", shed);
    assert!(says(&runtime, "Shed is linked already, with: Read only."));
}

fn rename(runtime: &mut Runtime<App>, id: &str, name: &str) {
    runtime.update(|app, _| {
        let main = app.screen_of_mut(id).expect("a machine");
        main.environment = name.to_owned();
    });
    settle(runtime);
}

#[test]
fn the_first_pick_is_made_once_and_not_between_two_alike() {
    let mut runtime = scene("link-asked");
    // One that fits as well, and one that fits no more: the pick stays.
    rename(&mut runtime, "env-tower", "Attic");
    rename(&mut runtime, "env-attic", "Loft");
    assert_eq!(title(&runtime, "link-asked"), "Link Desk to Loft");

    rename(&mut runtime, "env-attic", "Attic");
    opened_again(&mut runtime);
    answer(&mut runtime, "env-desk", LIST, Ok(json!({"links": []})));
    assert_eq!(
        title(&runtime, "link-asked"),
        "Link Desk to another machine"
    );
    assert!(off(&runtime, "answer-link"));
}

#[test]
fn an_access_is_for_the_machine_it_was_picked_for() {
    let picked = |runtime: &Runtime<App>| {
        let main = runtime.state.main().expect("the main screen");
        let open = main.link_cards.dialog().expect("a dialog");
        open.access.clone()
    };
    let mut runtime = scene("link-asked");
    assert_eq!(picked(&runtime), "approval-required");
    press(&mut runtime, "link-access-trigger");
    press(&mut runtime, "link-access-option-full-access");
    assert_eq!(picked(&runtime), "full-access");
    press(&mut runtime, "link-machine-trigger");
    press(&mut runtime, "link-machine-option-env-porch");
    assert_eq!(title(&runtime, "link-asked"), "Link Desk to Porch");
    assert_eq!(picked(&runtime), "approval-required");
}
