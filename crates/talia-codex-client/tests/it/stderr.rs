use serde_json::Value;
use talia_codex_client::stderr::{append, excerpt};

fn recorded() -> Value {
    serde_json::from_str(include_str!("../fixtures/stderr.json")).unwrap()
}

#[test]
fn the_excerpt_is_upstreams() {
    for case in recorded()["excerpts"].as_array().unwrap() {
        let input = case["input"].as_str().unwrap();
        assert_eq!(
            excerpt(input).as_deref(),
            case["excerpt"].as_str(),
            "{input:?}"
        );
    }
}

#[test]
fn the_tail_is_cut_as_upstream_cuts_it() {
    for case in recorded()["tails"].as_array().unwrap() {
        let mut tail = case["current"].as_str().unwrap().to_owned();
        append(&mut tail, case["chunk"].as_str().unwrap());
        assert_eq!(tail, case["tail"].as_str().unwrap());
    }
}
