//! The files and skills the message field draws as chips, against the web app's own answers
//! (`tests/upstream/composer_tokens.mjs`).

use serde_json::{Value, json};
use talia_native_client::composer_tokens::{Kind, base_name, tokens};

#[test]
fn the_files_and_skills_are_where_the_web_app_finds_them() {
    let expected: Value =
        serde_json::from_str(include_str!("../upstream/expected/composer_tokens.json"))
            .expect("the web app's answers");
    for case in expected.as_array().expect("cases") {
        let words = case["words"].as_str().expect("words");
        let found: Vec<Value> = { tokens(words).into_iter() }
            .map(|token| {
                let (kind, name) = match &token.kind {
                    Kind::File(path) => ("mention", base_name(path).to_owned()),
                    Kind::Skill(name) => ("skill", name.clone()),
                };
                json!([token.range.start, token.range.end, kind, name])
            })
            .collect();
        assert_eq!(Value::Array(found), case["tokens"], "{words:?}");
    }
}

#[test]
fn a_formula_is_no_skill() {
    assert!(tokens("$x$ and $a + b$ and $$\\sum_i x$$ here").is_empty());
    assert_eq!(tokens("[a$b.rs](a$b.rs) and $run now").len(), 2);
}
