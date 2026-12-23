//! The pages kept for agents that lose a result, against what upstream's
//! `McpProviderSessions` answered to the same (`upstream/pages.mjs`).

use serde_json::{Map, Value, json};
use talia_model::ThreadId;
use talia_provider::McpSessions;

/// A page's text, written as `[piece, times]` pairs.
fn text(pieces: &Value) -> String {
    let pieces = pieces.as_array().unwrap().iter();
    pieces
        .map(|piece| {
            let times = usize::try_from(piece[1].as_u64().unwrap()).unwrap();
            piece[0].as_str().unwrap().repeat(times)
        })
        .collect()
}

/// A call's input, without what the recording adds to it.
fn input(written: &Value) -> Map<String, Value> {
    let mut input = written.as_object().unwrap().clone();
    input.remove("reported");
    input.remove("got");
    if let Some(html) = input.get_mut("html").filter(|html| html.is_array()) {
        *html = text(html).into();
    }
    input
}

#[test]
fn a_page_is_found_again_as_upstream_finds_it() {
    let cases: Value = serde_json::from_str(include_str!("../upstream/pages.json")).unwrap();
    let cases = cases.as_array().unwrap();
    assert!(cases.len() > 8);
    let sessions = McpSessions::default();
    for (number, case) in cases.iter().enumerate() {
        let thread = ThreadId::try_from(format!("thread-{number}")).unwrap();
        for (at, shown) in case["keep"].as_array().unwrap().iter().enumerate() {
            let mut input = input(shown);
            let html = input.remove("html").unwrap();
            let reference = json!({ "attachmentId": format!("page-{at}") });
            sessions.record_page(&thread, &input, html.as_str().unwrap(), reference);
        }
        for (turn, asked) in case["take"].as_array().unwrap().iter().enumerate() {
            let reported = asked["reported"]
                .as_u64()
                .map(|at| json!({ "attachmentId": format!("page-{at}") }));
            let got = sessions.take_page(&thread, &input(asked), reported.as_ref());
            let got = got.map_or(Value::Null, |page| page["attachmentId"].clone());
            assert_eq!(got, asked["got"], "{}, ask {turn}", case["name"]);
        }
    }
}
