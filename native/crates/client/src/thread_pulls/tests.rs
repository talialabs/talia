//! Against what the web app's own code answers for the same input
//! (`tests/upstream/thread-pulls.mjs`).

use serde_json::{Value, json};

use super::identity::Identity;
use super::input::{self, Resolved};
use super::{Line, Link, Sort, chains, lines, link_command, sorted};

fn expected() -> Value {
    let text = include_str!("../../tests/upstream/expected/thread-pulls.json");
    serde_json::from_str(text).expect("the expectations are JSON")
}

fn name(link: &Link) -> String {
    format!("{}/{}#{}", link.host, link.repository, link.number)
}

fn listed(lines: &[Line<'_>]) -> Value {
    lines
        .iter()
        .map(|line| json!([name(line.link), line.depth, line.stack]))
        .collect()
}

#[test]
fn stacks_and_orders_as_the_web_app() {
    let expected = expected();
    let cases = expected["stacked"].as_array().expect("lists");
    assert!(cases.len() > 100);
    for (at, case) in cases.iter().enumerate() {
        let links: Vec<Link> = serde_json::from_value(case["links"].clone()).expect("links");
        let found: Value = chains(&links)
            .iter()
            .map(|chain| {
                let layers: Vec<String> = chain.layers.iter().map(|link| name(link)).collect();
                json!([chain.native, layers, chain.depths])
            })
            .collect();
        assert_eq!(
            found, case["chains"],
            "chains of list {at}: {}",
            case["links"]
        );
        let orders = &case["lines"];
        assert_eq!(listed(&lines(&links)), orders["updated"], "list {at}");
        for (sort, key) in Sort::ALL
            .into_iter()
            .zip(["ready", "blocked", "updated", "number"])
        {
            assert_eq!(
                listed(&sorted(&links, sort)),
                orders[key],
                "list {at} by {key}"
            );
        }
    }
}

#[test]
fn reads_what_is_typed_and_sends_as_the_web_app() {
    let expected = expected();
    let cases = expected["resolved"].as_array().expect("inputs");
    assert!(cases.len() > 150);
    for case in cases {
        let typed = case["reference"].as_str().expect("what was typed");
        let identity: Option<Identity> =
            serde_json::from_value(case["identity"].clone()).expect("a repository");
        let found = input::resolve(typed, identity.as_ref());
        let written = match &found {
            None => Value::Null,
            Some(Resolved::Error(why)) => json!({"error": why}),
            Some(Resolved::Link {
                host,
                repository,
                number,
                url,
            }) => json!({"link": {
                "host": host, "repository": repository, "number": number, "url": url,
            }}),
        };
        assert_eq!(written, case["found"], "{typed:?} of {}", case["identity"]);
        let command = match found {
            Some(Resolved::Link { url, .. }) => link_command("t1", &url).map(|mut command| {
                let fields = command.as_object_mut().expect("an object");
                fields.remove("type");
                fields.remove("threadId");
                command
            }),
            _ => None,
        };
        assert_eq!(
            command.unwrap_or(Value::Null),
            case["command"],
            "{typed:?} of {}",
            case["identity"]
        );
    }
}
