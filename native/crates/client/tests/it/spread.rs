//! The choice of a machine against what the web app's own code answers
//! (`tests/upstream/spread.mjs`).

use serde_json::Value;
use talia_native_client::spread::{self, Balancing, Candidate, Resources};

fn expected() -> Value {
    serde_json::from_str(include_str!("../upstream/expected/spread.json")).expect("expectations")
}

#[test]
fn the_machine_chosen_is_the_web_apps() {
    let expected = expected();
    let now = expected["now"].as_i64().expect("a time");
    for case in expected["choices"].as_array().expect("cases") {
        let listed = case["candidates"].as_array().expect("candidates");
        let candidates: Vec<Candidate> = listed
            .iter()
            .map(|one| Candidate {
                environment: one["environmentId"].as_str().expect("an id"),
                resources: Resources::read(&one["resources"]),
                received_at: one["receivedAt"].as_i64(),
                weight: one["weight"].as_f64().expect("a weight"),
                always_on: one["alwaysOn"] != false,
            })
            .collect();
        assert_eq!(
            spread::choose(&candidates, now),
            case["chosen"].as_str(),
            "{case}"
        );
    }
}

#[test]
fn a_provider_is_enabled_where_the_web_app_says_so() {
    for case in expected()["enabled"].as_array().expect("cases") {
        let got = spread::enabled(&case["settings"], "p", &case["provider"]);
        assert_eq!(Value::Bool(got), case["enabled"], "{case}");
    }
}

#[test]
fn the_preferences_and_the_words_are_the_web_apps() {
    let expected = expected();
    for pair in expected["preferences"].as_array().expect("pairs") {
        let mut chosen = Balancing::default();
        let weight = u8::try_from(pair[0].as_u64().expect("a weight")).expect("small");
        chosen.weights.insert("m".into(), weight);
        assert_eq!(u64::from(chosen.preference("m")), pair[1], "{pair}");
    }
    let (pending, pending_says) = spread::warning(true);
    let (none, none_says) = spread::warning(false);
    let said: Vec<&str> = (expected["warnings"].as_array().expect("words").iter())
        .filter_map(Value::as_str)
        .collect();
    // The third is for attached threads of another machine, which this app's drafts have not.
    assert_eq!(said[..2], [pending, pending_says]);
    assert_eq!(said[2], none);
    assert!(said.contains(&none_says), "{said:?}");
}
