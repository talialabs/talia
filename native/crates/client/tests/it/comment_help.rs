//! What a pull request's markdown field completes, against the web app's own code
//! (`tests/upstream/comment_help.mjs`).

use serde_json::Value;
use talia_native_client::comment_help::{self, Options, Support};

fn expected() -> Value {
    serde_json::from_str(include_str!("../upstream/expected/comment_help.json"))
        .expect("the expected file")
}

fn support(name: &str) -> Support {
    let sigils: &[&str] = match name {
        "both" => &["#"],
        "all" => &["#", "!"],
        "only" => &["!"],
        _ => &[],
    };
    Support {
        mentions: matches!(name, "both" | "all"),
        sigils: sigils.iter().map(|one| (*one).to_owned()).collect(),
    }
}

fn words(value: &Value) -> &str {
    value.as_str().expect("words")
}

fn place(value: &Value) -> usize {
    value
        .as_u64()
        .and_then(|at| at.try_into().ok())
        .expect("a place")
}

#[test]
fn a_trigger_is_found_where_the_web_app_finds_it() {
    for case in expected()["detect"].as_array().expect("a list") {
        let found = comment_help::detect(
            words(&case["text"]),
            place(&case["cursor"]),
            &support(words(&case["support"])),
        );
        let found = found.map_or(Value::Null, |one| {
            serde_json::json!({
                "sigil": one.sigil.to_string(),
                "query": one.query,
                "start": one.start,
                "end": one.end,
            })
        });
        assert_eq!(found, case["found"], "{case}");
    }
}

#[test]
fn a_choice_goes_in_as_the_web_app_puts_it() {
    for case in expected()["insert"].as_array().expect("a list") {
        let text = words(&case["text"]);
        let trigger =
            comment_help::detect(text, place(&case["cursor"]), &support("all")).expect("a trigger");
        let put = comment_help::insert(text, &trigger, words(&case["token"]));
        let after = format!(
            "{}{}{}",
            &text[..trigger.start],
            put.words,
            &text[trigger.end..]
        );
        assert_eq!(after, words(&case["after"]), "{case}");
        assert_eq!(put.cursor, place(&case["caret"]), "{case}");
        assert_eq!(Value::Bool(put.still_triggers), case["still"], "{case}");
    }
}

#[test]
fn the_host_is_searched_for_what_the_web_app_asks_for() {
    let expected = expected();
    for case in expected["keys"].as_array().expect("a list") {
        let trigger = comment_help::Trigger {
            sigil: '@',
            query: words(&case["query"]).to_owned(),
            start: 0,
            end: 0,
        };
        assert_eq!(comment_help::key(&trigger), words(&case["key"]));
    }
    for case in expected["search"].as_array().expect("a list") {
        let sigil = words(&case["sigil"]).chars().next().expect("a sigil");
        let found = comment_help::search(sigil, case["rested"].as_str());
        assert_eq!(found.as_deref(), case["search"].as_str(), "{case}");
    }
}

#[test]
fn the_list_is_narrowed_as_the_web_app_narrows_it() {
    let expected = expected();
    let options: Options =
        serde_json::from_value(expected["options"].clone()).expect("the options");
    for case in expected["narrow"].as_array().expect("a list") {
        let text = words(&case["text"]);
        let tokens =
            comment_help::detect(text, place(&case["cursor"]), &support("all")).map(|one| {
                let found = comment_help::completions(&one, &options);
                found
                    .iter()
                    .map(comment_help::Completion::token)
                    .collect::<Vec<_>>()
            });
        assert_eq!(serde_json::json!(tokens), case["tokens"], "{case}");
    }
}
