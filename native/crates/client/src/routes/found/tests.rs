use serde_json::Value;

use super::super::label_as;
use super::*;

const CONNECT: &str =
    "https://0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef.connect.invalid";

/// The address talia saves for one of the script's.
fn saved(address: &str) -> String {
    match address {
        "connect" => CONNECT.to_owned(),
        "ssh" => "http://0123456789abcdef.ssh.invalid".to_owned(),
        _ => address.to_owned(),
    }
}

/// Address, whether it was found, and what it is called, of the whole list.
fn listed(own: &[String], told: &FoundWays) -> Vec<(String, bool, String)> {
    let mut all: Vec<_> = { own.iter() }
        .map(|way| (way.clone(), false, super::super::label(way)))
        .collect();
    for (at, one) in told.among(own) {
        let label = label_as(&one.origin, one.kind());
        all.insert(at, (one.origin.clone(), true, label));
    }
    all
}

#[test]
fn what_a_machine_tells_goes_among_the_ways_as_upstreams() {
    let said = include_str!("../../../tests/upstream/expected/routes_found.json");
    let said: Value = serde_json::from_str(said).unwrap();
    let cases = said["cases"].as_array().unwrap();
    assert!(!cases.is_empty());
    for case in cases {
        let own: Vec<String> = { case["saved"].as_array().unwrap().iter() }
            .map(|one| saved(one.as_str().unwrap()))
            .collect();
        // Nothing is taken over SSH, which the worker sees to.
        let opens = case["over"] == "connect";
        let mut told = FoundWays::default();
        for step in case["steps"].as_array().unwrap() {
            let before = listed(&own, &told);
            if opens {
                told.hear(&step["told"], CONNECT, true);
            }
            let now = listed(&own, &told);
            assert_eq!(step["news"], before != now, "{step}");
            let expected: Vec<_> = { step["routes"].as_array().unwrap().iter() }
                .map(|one| {
                    let label = one["label"].as_str().unwrap().replace("T3", "Talia");
                    let found = one["found"].as_bool().unwrap();
                    (saved(one["address"].as_str().unwrap()), found, label)
                })
                .collect();
            assert_eq!(now, expected, "{step}");
        }
        let left: Vec<String> = own.iter().filter(|way| *way != CONNECT).cloned().collect();
        let expected: Vec<_> = { case["left"].as_array().unwrap().iter() }
            .map(|one| saved(one["address"].as_str().unwrap()))
            .collect();
        assert_eq!(left, expected);
        assert!(told.among(&left).is_empty());
    }
}

#[test]
fn over_another_way_one_goes_and_none_comes() {
    let (one, two) = ("http://192.168.1.10:3773", "http://10.0.0.7:3773");
    let tells = |origins: &[&str]| -> Value {
        let one = |origin: &&str| serde_json::json!({"httpBaseUrl": origin, "kind": "lan"});
        origins.iter().map(one).collect()
    };
    let mut told = FoundWays::default();
    assert!(told.hear(&tells(&[one]), CONNECT, true));
    assert!(!told.hear(&tells(&[one, two]), CONNECT, false));
    assert!(told.of(one).is_some() && told.of(two).is_none());
    assert!(told.hear(&tells(&[two]), CONNECT, false));
    assert!(told.found.is_empty());

    // Another way over the account begins with none.
    assert!(told.hear(&tells(&[one]), CONNECT, true));
    let other = CONNECT.replace("012345", "543210");
    assert!(told.among(std::slice::from_ref(&other)).is_empty());
    assert!(told.hear(&tells(&[one, two]), &other, false));
    assert!(told.found.is_empty());
}
