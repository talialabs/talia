//! Linking one machine by picking it: "Desk" to "Attic", "Porch" and "Tower", all made up.

use rune::{Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native_client::Refusal;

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
    press(&mut runtime, "link-access:auto");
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
fn a_machine_that_is_linked_says_that_another_link_renews_it() {
    let mut runtime = scene("link-one");
    assert!(named(&runtime, "link-renews").is_empty());
    pick(&mut runtime, "env-tower");
    assert!(says(&runtime, "Already linked. Linking again renews it"));
    // The list closes with Escape and leaves the dialog.
    press(&mut runtime, "link-machine-trigger");
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(!named(&runtime, "link-dialog").is_empty());
}
