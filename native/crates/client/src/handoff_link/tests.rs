use serde_json::{Value, json};

use super::*;
use crate::access::{Ask, Reply};

fn expected() -> Value {
    serde_json::from_str(include_str!(
        "../../tests/upstream/expected/handoff_link.json"
    ))
    .expect("expected")
}

fn words(value: &Value) -> &str {
    value.as_str().expect("words")
}

#[test]
fn the_card_offers_the_machines_the_web_apps_does() {
    let expected = expected();
    let machines: Vec<Machine> = (expected["environments"].as_array().expect("machines"))
        .iter()
        .filter(|one| one["connected"] == true)
        .map(|one| {
            let origins: Vec<&str> = (one["origins"].as_array().expect("origins"))
                .iter()
                .map(words)
                .collect();
            Machine {
                environment_id: words(&one["environmentId"]).to_owned(),
                label: words(&one["label"]).to_owned(),
                urls: urls(&one["config"], &origins),
            }
        })
        .collect();
    let links = crate::handoff::links(&json!({"links": expected["links"]})).expect("links");
    let found: Vec<Value> = linkable(&machines, "here", &links, &[])
        .into_iter()
        .map(|one| json!({"environmentId": one.environment_id, "urls": one.urls}))
        .collect();
    assert_eq!(Value::from(found), expected["candidates"]);
    // One the server offers is not linked a second time.
    let offered = Target {
        environment_id: "far".into(),
        ..Target::default()
    };
    let left = linkable(&machines, "here", &links, &[offered]);
    assert!(left.iter().all(|one| one.environment_id != "far"));
}

#[test]
fn a_failed_link_says_what_the_web_apps_says() {
    for case in expected()["failures"].as_array().expect("failures") {
        let failure = &case["failure"];
        let tag = words(&failure["_tag"]);
        // The web app's code for one of these is not a refusal of the server here.
        if tag == "PeerPairingCodeError" {
            continue;
        }
        let refusal = Refusal {
            tag: tag.to_owned(),
            text: words(&failure["message"]).to_owned(),
        };
        assert_eq!(link_failure(&refusal), words(&case["said"]), "{case}");
    }
}

#[test]
fn the_code_goes_into_one_link_and_is_not_written_out() {
    let machine = Machine {
        environment_id: "env-far".into(),
        label: "Far".into(),
        urls: vec![
            "https://far.example.test".into(),
            "http://192.0.2.7:1".into(),
        ],
    };
    let call = link(&machine, "SECRET-CODE", "approval-required").expect("a call");
    assert_eq!(
        call.payload,
        json!({"url": "https://far.example.test", "alternateUrls": ["http://192.0.2.7:1"],
            "pairingCode": "SECRET-CODE", "access": "approval-required",
            "expectedEnvironmentId": "env-far", "expectedLabel": "Far"})
    );
    assert!(!call.asks_again());
    assert!(!format!("{call:?}").contains("SECRET-CODE"));
    assert_eq!(link(&Machine::default(), "x", "auto"), None);
}

#[test]
fn a_code_for_something_else_is_not_taken() {
    let ask = Ask::PeerCode {
        access: "auto".into(),
    };
    let answer = json!({"id": "made-1", "credential": "SECRET-CODE", "purpose": "peer-link", "access": "auto"});
    let Some(Reply::PeerCode { id, code }) = ask.read(&answer) else {
        panic!("a code")
    };
    assert_eq!((id.as_str(), code.reveal()), ("made-1", "SECRET-CODE"));
    for (name, other) in [("purpose", Value::Null), ("access", json!("full-access"))] {
        let mut answer = answer.clone();
        answer[name] = other;
        assert_eq!(ask.read(&answer), None, "{answer}");
    }
}
