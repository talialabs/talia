//! Linking one machine by picking it: "Desk" to "Attic", "Porch" and "Tower", all made up.

use rune::{Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native_client::Refusal;
use talia_native_client::client::InUse;
use talia_native_client::connection::State as Connection;
use talia_native_client::handoff::Link;

use crate::link_several::{LINK, access, answer, code, ends, off, refuse_code, wants};
use crate::machines_map::{asked, named, press, says, title, typed};
use crate::{scene, settle};

fn nothing_sent(runtime: &mut Runtime<App>) {
    for environment in ["env-desk", "env-tower", "env-attic", "env-porch"] {
        assert_eq!(asked(runtime, environment, LINK), [], "{environment}");
    }
}

fn pick(runtime: &mut Runtime<App>, id: &str) {
    press(runtime, "link-machine-trigger");
    press(runtime, &format!("link-machine-option-{id}"));
}

fn refused(words: &str) -> Result<Value, Refusal> {
    Err(Refusal {
        tag: "PeerLinkError".to_owned(),
        text: words.to_owned(),
    })
}

#[test]
fn a_machine_that_is_picked_is_linked_with_a_code_that_nobody_types() {
    let mut runtime = scene("link-one-list");
    // Every machine but the one that links, and what is to be known of each.
    for (id, there) in [
        ("env-tower", true),
        ("env-attic", true),
        ("env-porch", true),
        ("another-address", true),
        ("env-desk", false),
    ] {
        let rows = named(&runtime, &format!("link-machine-option-{id}"));
        assert_eq!(!rows.is_empty(), there, "{id}");
    }
    assert!(says(&runtime, "Tower · Linked"));
    assert!(says(&runtime, "Porch · Not connected"));
    assert!(off(&runtime, "link-send"), "nothing is picked");
    press(&mut runtime, "link-machine-option-env-attic");
    assert_eq!(title(&runtime, "link-dialog"), "Link Desk to Attic");
    assert!(says(&runtime, "There is nothing to paste."));
    assert!(says(&runtime, "https://env-attic.example.ts.net"));
    assert!(named(&runtime, "link-code").is_empty());
    assert!(named(&runtime, "link-address").is_empty());
    press(&mut runtime, "link-access-trigger");
    press(&mut runtime, "link-access-option-auto");
    // Picking alone asks for nothing.
    assert_eq!(access(&mut runtime, "env-attic"), []);
    press(&mut runtime, "link-send");
    let all = access(&mut runtime, "env-attic");
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].1, wants("auto"));
    nothing_sent(&mut runtime);
    assert!(off(&runtime, "link-send"), "it is on its way");

    code(&mut runtime, "env-attic", "ATTIC-CODE");
    let sent = asked(&mut runtime, "env-desk", LINK);
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0].1,
        json!({"url": "https://env-attic.example.ts.net", "pairingCode": "ATTIC-CODE",
            "access": "auto", "expectedEnvironmentId": "env-attic", "expectedLabel": "Attic"})
    );
    assert!(!says(&runtime, "ATTIC-CODE"));
    answer(
        &mut runtime,
        "env-desk",
        LINK,
        Ok(json!({"label": "Attic"})),
    );
    assert!(named(&runtime, "link-dialog").is_empty());
    assert!(says(&runtime, "Linked Attic"));
    // One that is linked keeps nothing to end.
    assert_eq!(access(&mut runtime, "env-attic").len(), 1);
}

#[test]
fn a_link_that_fails_ends_its_code_and_can_be_tried_again() {
    let mut runtime = scene("link-one");
    press(&mut runtime, "link-send");
    code(&mut runtime, "env-attic", "FIRST");
    let no = refused("Attic did not answer.");
    answer(&mut runtime, "env-desk", LINK, no);
    assert!(says(&runtime, "Could not link Attic"));
    assert!(says(&runtime, "Attic did not answer."));
    let ended = access(&mut runtime, "env-attic");
    assert_eq!(ended.last().expect("an end").1, ends("id-of-FIRST"));
    press(&mut runtime, "link-send");
    let again = access(&mut runtime, "env-attic");
    assert_eq!(again.last().expect("a code").1, wants("approval-required"));
}

#[test]
fn a_machine_that_is_another_one_since_the_press_is_not_linked() {
    let mut runtime = scene("link-one");
    press(&mut runtime, "link-send");
    runtime.update(|app, _| {
        let known = app.machines.known.iter_mut();
        let attic = { known }.find(|one| one.environment_id == "env-attic");
        attic.expect("Attic").origin = "https://elsewhere.example.test".to_owned();
    });
    code(&mut runtime, "env-attic", "ATTIC-CODE");
    nothing_sent(&mut runtime);
    let ended = access(&mut runtime, "env-attic");
    assert_eq!(ended.last().expect("an end").1, ends("id-of-ATTIC-CODE"));
    assert!(says(&runtime, "another one since you pressed Link"));
}

#[test]
fn a_code_that_comes_after_the_page_was_left_is_ended() {
    let mut runtime = scene("link-one");
    press(&mut runtime, "link-send");
    runtime.update(|app, _| app.main_mut().expect("the screen").close_settings());
    settle(&mut runtime);
    code(&mut runtime, "env-attic", "LATE");
    nothing_sent(&mut runtime);
    let ended = access(&mut runtime, "env-attic");
    assert_eq!(ended.last().expect("an end").1, ends("id-of-LATE"));
}

#[test]
fn a_machine_that_gives_no_code_is_linked_with_one_that_is_typed() {
    let mut runtime = scene("link-one");
    press(&mut runtime, "link-send");
    refuse_code(&mut runtime, "env-attic");
    assert!(says(&runtime, "Could not get a pairing code there"));
    assert!(off(&runtime, "link-send"));
    typed(&mut runtime, "link-code", "BY-HAND");
    press(&mut runtime, "link-send");
    let sent = asked(&mut runtime, "env-desk", LINK);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].1["pairingCode"], "BY-HAND");
    assert_eq!(sent[0].1["expectedEnvironmentId"], "env-attic");
    assert_eq!(sent[0].1["url"], "https://env-attic.example.ts.net");
    // It was not asked a second time.
    assert_eq!(access(&mut runtime, "env-attic").len(), 1);
}

#[test]
fn a_session_that_may_not_make_codes_there_asks_for_none() {
    let mut runtime = scene("link-one");
    runtime.update(|app, _| {
        let attic = app.screen_of_mut("env-attic").expect("Attic");
        attic.handoff.may_link = None;
    });
    settle(&mut runtime);
    assert!(says(&runtime, "Checking access on Attic…"));
    assert!(off(&runtime, "link-send"));
    runtime.update(|app, _| {
        let attic = app.screen_of_mut("env-attic").expect("Attic");
        attic.handoff.may_link = Some(false);
    });
    settle(&mut runtime);
    assert!(says(
        &runtime,
        "Your session on Attic cannot create pairing codes."
    ));
    typed(&mut runtime, "link-code", "BY-HAND");
    press(&mut runtime, "link-send");
    assert_eq!(asked(&mut runtime, "env-desk", LINK).len(), 1);
    assert_eq!(access(&mut runtime, "env-attic"), []);
}

#[test]
fn a_machine_that_is_away_says_so_and_takes_a_code() {
    let mut runtime = scene("link-one-away");
    assert!(!named(&runtime, "link-away").is_empty());
    assert!(off(&runtime, "link-send"));
    assert!(named(&runtime, "link-code").is_empty());
    press(&mut runtime, "link-by-hand");
    typed(&mut runtime, "link-code", "BY-HAND");
    press(&mut runtime, "link-send");
    let sent = asked(&mut runtime, "env-desk", LINK);
    assert_eq!(sent[0].1["expectedEnvironmentId"], "env-porch");
    assert_eq!(access(&mut runtime, "env-porch"), []);
}

#[test]
fn a_code_goes_with_the_machine_it_was_typed_for() {
    let mut runtime = scene("link-one-away");
    press(&mut runtime, "link-by-hand");
    typed(&mut runtime, "link-code", "FOR-PORCH");
    pick(&mut runtime, "another-address");
    assert_eq!(
        title(&runtime, "link-dialog"),
        "Link another machine",
        "it names nobody"
    );
    let main = runtime.state.main().expect("the screen");
    let form = main.handoff.link.form.as_ref().expect("the form");
    assert_eq!(form.code.text.to_string(), "");
    typed(&mut runtime, "link-address", "https://anchor.example.test");
    typed(&mut runtime, "link-code", "FOR-ANCHOR");
    press(&mut runtime, "link-send");
    let sent = asked(&mut runtime, "env-desk", LINK);
    assert_eq!(sent[0].1["url"], "https://anchor.example.test");
    assert!(sent[0].1.get("expectedEnvironmentId").is_none());
}

#[test]
fn a_machine_that_is_linked_says_what_another_link_replaces() {
    let mut runtime = scene("link-one");
    assert!(named(&runtime, "link-renews").is_empty());
    pick(&mut runtime, "env-tower");
    assert!(says(
        &runtime,
        "Tower is linked already, with: Full access. Linking again replaces that"
    ));
    // The list closes with Escape and leaves the dialog.
    press(&mut runtime, "link-machine-trigger");
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(!named(&runtime, "link-dialog").is_empty());
}

/// The connection to a machine goes or comes back.
pub(crate) fn connected(runtime: &mut Runtime<App>, id: &str, is_there: bool) {
    runtime.update(|app, _| {
        let main = app.screen_of_mut(id).expect("a machine");
        main.view.connection = if is_there {
            Connection::Connected { failures: 0 }
        } else {
            Connection::Waiting {
                failures: 2,
                reason: "Connection refused (os error 111)".into(),
            }
        };
    });
    settle(runtime);
}

#[test]
fn a_machine_that_was_away_is_asked_for_a_code_again() {
    let mut runtime = scene("link-one");
    press(&mut runtime, "link-send");
    refuse_code(&mut runtime, "env-attic");
    assert!(!named(&runtime, "link-code").is_empty(), "one is typed");
    connected(&mut runtime, "env-attic", false);
    assert!(!named(&runtime, "link-away").is_empty());
    press(&mut runtime, "link-by-hand");
    assert!(!named(&runtime, "link-code").is_empty());
    connected(&mut runtime, "env-attic", true);
    assert!(says(&runtime, "There is nothing to paste."));
    assert!(!off(&runtime, "link-send"));
    // Another outage offers to connect again, and not only the field for a code.
    connected(&mut runtime, "env-attic", false);
    assert!(!named(&runtime, "link-away").is_empty());
}

const LIST: &str = "peerLinks.list";

/// The links of "Desk" as the page has them.
fn links(runtime: &mut Runtime<App>, links: Option<Result<Vec<Link>, String>>) {
    runtime.update(|app, _| app.main_mut().expect("the screen").handoff.links = links);
    settle(runtime);
}

fn read_only(id: &str, label: &str, url: &str) -> Link {
    Link {
        environment_id: id.to_owned(),
        label: label.to_owned(),
        urls: vec![url.to_owned()],
        access: "read-only".to_owned(),
        status: "reachable".to_owned(),
        ..Link::default()
    }
}

#[test]
fn nothing_is_linked_before_it_is_known_what_is_linked() {
    let mut runtime = scene("link-one");
    links(&mut runtime, None);
    assert!(says(&runtime, "Looking at what is linked already…"));
    assert!(off(&runtime, "link-send"));
    links(&mut runtime, Some(Err("Desk is busy.".to_owned())));
    assert!(says(&runtime, "Could not see what is linked already."));
    assert!(says(&runtime, "Desk is busy."));
    assert!(off(&runtime, "link-send"));
    let before = asked(&mut runtime, "env-desk", LIST).len();
    press(&mut runtime, "link-lists-again");
    assert_eq!(asked(&mut runtime, "env-desk", LIST).len(), before + 1);
    assert!(says(&runtime, "Looking at what is linked already…"));
    let none = Ok(json!({"links": []}));
    answer(&mut runtime, "env-desk", LIST, none);
    assert!(!off(&runtime, "link-send"));
    assert_eq!(access(&mut runtime, "env-attic"), []);
}

#[test]
fn a_list_from_before_the_dialog_does_not_say_what_is_linked() {
    let mut runtime = scene("link-one");
    let before = asked(&mut runtime, "env-desk", LIST).len();
    press(&mut runtime, "link-cancel");
    press(&mut runtime, "link-add");
    assert_eq!(asked(&mut runtime, "env-desk", LIST).len(), before + 1);
    pick(&mut runtime, "env-attic");
    // The page has a list, in which Attic is not.
    assert!(says(&runtime, "Looking at what is linked already…"));
    assert!(off(&runtime, "link-send"));
    let attic = json!({"environmentId": "env-attic", "label": "Attic", "access": "read-only",
        "status": "reachable", "urls": ["https://env-attic.example.ts.net"]});
    let links = Ok(json!({"links": [attic]}));
    answer(&mut runtime, "env-desk", LIST, links);
    assert!(says(&runtime, "Attic is linked already, with: Read only."));
    assert!(!off(&runtime, "link-send"));
    assert_eq!(access(&mut runtime, "env-attic"), []);
}

#[test]
fn a_link_that_came_since_the_press_is_not_replaced() {
    let mut runtime = scene("link-one");
    press(&mut runtime, "link-send");
    let url = "https://env-attic.example.ts.net";
    let attic = read_only("env-attic", "Attic", url);
    links(&mut runtime, Some(Ok(vec![attic])));
    code(&mut runtime, "env-attic", "ATTIC-CODE");
    nothing_sent(&mut runtime);
    let ended = access(&mut runtime, "env-attic");
    assert_eq!(ended.last().expect("an end").1, ends("id-of-ATTIC-CODE"));
    assert!(says(&runtime, "Attic is linked already, with: Read only."));
    assert!(
        !off(&runtime, "link-send"),
        "it can be looked at and pressed"
    );
}

#[test]
fn an_address_that_is_linked_already_says_so_too() {
    let mut runtime = scene("link-one");
    let shed = read_only("env-shed", "Shed", "https://shed.example.test/");
    links(&mut runtime, Some(Ok(vec![shed])));
    pick(&mut runtime, "another-address");
    typed(&mut runtime, "link-address", "https://shed.example.tes");
    assert!(named(&runtime, "link-renews").is_empty());
    typed(&mut runtime, "link-address", "t");
    assert!(says(&runtime, "Shed is linked already, with: Read only."));
}

#[test]
fn two_machines_of_one_name_are_told_apart_and_every_address_is_listed() {
    let mut runtime = scene("link-one-list");
    runtime.update(|app, _| {
        let porch = app.screen_of_mut("env-porch").expect("Porch");
        porch.environment = "Attic".to_owned();
        let attic = app.screen_of_mut("env-attic").expect("Attic");
        let mut config = attic.server_config().value().clone();
        config["directEndpoints"] = json!([
            {"httpBaseUrl": "https://attic-one.example.test"},
            {"httpBaseUrl": "https://attic-two.example.test"},
        ]);
        attic.set_config(&config);
    });
    settle(&mut runtime);
    assert!(says(&runtime, "Attic · https://attic-one.example.test"));
    assert!(says(
        &runtime,
        "Attic · https://env-porch.example.ts.net · Not connected"
    ));
    press(&mut runtime, "link-machine-option-env-attic");
    for address in [
        "https://attic-one.example.test",
        "https://attic-two.example.test",
        "https://env-attic.example.ts.net",
    ] {
        let all = runtime.elements();
        let whole = |one: &rune::ElementInfo| one.text.as_deref() == Some(address);
        assert!(all.iter().any(whole), "{address}");
    }
}

/// What the machine tells of its addresses over plain HTTP at home can be from somebody in between.
/// The client takes that out and says so (`client/found.rs`), so the configuration is here as the
/// app gets it. The machine that links keeps only the address where the code was made.
#[test]
fn over_plain_http_at_home_only_the_address_in_use_goes_along() {
    const HOME: &str = "http://192.168.1.21:3773";
    let mut runtime = scene("link-one-list");
    runtime.update(|app, _| {
        let known = app.machines.known.iter_mut();
        let saved = { known }.find(|one| one.environment_id == "env-attic");
        saved.expect("Attic").origin = HOME.to_owned();
        let attic = app.screen_of_mut("env-attic").expect("Attic");
        attic.origin = HOME.to_owned();
        attic.view.way = Some(InUse {
            saved: HOME.to_owned(),
            origin: HOME.to_owned(),
            refused: Vec::new(),
            pairs: false,
            quick: false,
        });
        let mut config = attic.server_config().value().clone();
        let all = config.as_object_mut().expect("an object");
        all.remove("directEndpoints");
        all.insert("directEndpointsWithheld".to_owned(), true.into());
        attic.set_config(&config);
    });
    settle(&mut runtime);
    press(&mut runtime, "link-machine-option-env-attic");
    assert!(says(&runtime, HOME));
    press(&mut runtime, "link-send");
    code(&mut runtime, "env-attic", "ATTIC-CODE");
    let sent = asked(&mut runtime, "env-desk", LINK);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].1["url"], HOME);
    assert!(sent[0].1.get("alternateUrls").is_none(), "{}", sent[0].1);
}
