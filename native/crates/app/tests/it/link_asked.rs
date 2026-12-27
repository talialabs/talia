//! An agent on "Desk" asks for a machine: the card's dialog lists "Tower", "Attic" and "Porch", all
//! made up.

use rune::Runtime;
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native_client::Refusal;
use talia_native_client::link_request::METHOD;

use crate::link_several::{access, answer, code, ends, off, refuse_code, wants};
use crate::machines_map::{asked, named, press, says, typed};
use crate::scene;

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
    assert!(says(&runtime, "Link Attic"));
    assert!(says(&runtime, "There is nothing to paste."));
    assert!(says(&runtime, ATTIC[0]));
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
    answer(&mut runtime, "env-desk", METHOD, Ok(json!({})));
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
    assert!(says(&runtime, "already linked to Tower"));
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
    assert!(says(&runtime, "Link Attic"));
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
