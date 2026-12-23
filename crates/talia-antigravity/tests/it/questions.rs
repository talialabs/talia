//! The questions and approvals of `agy`, against
//! `tests/fixtures/questions.json` (`tests/oracle/questions.mjs`).

use std::sync::LazyLock;

use serde_json::Value;
use talia_acp::js::Object;
use talia_antigravity::questions;

static FIXTURE: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../fixtures/questions.json")).expect("a fixture")
});

fn cases(name: &str) -> &'static [Value] {
    FIXTURE[name].as_array().expect("cases")
}

fn object(value: &Value) -> Object {
    value.as_object().expect("an object").clone()
}

#[test]
fn a_question_and_its_answer_are_upstreams() {
    for case in cases("permissions") {
        let request = object(&case["request"]);
        let form = questions::permission_question(&request);
        let asked = form.as_ref().map(|form| form.questions[0].clone());
        assert_eq!(asked.unwrap_or_default(), case["question"], "{case}");
        let Some(form) = form else { continue };
        for answer in case["answers"].as_array().unwrap() {
            let response = (form.respond)(Some(&object(&answer["answers"])));
            // Nothing to select leaves the request cancelled.
            let mut expected = answer["response"].clone();
            if expected.is_null() {
                expected = serde_json::json!({"outcome": {"outcome": "cancelled"}});
            }
            assert_eq!(response, expected, "{case}: {answer}");
        }
    }
}

#[test]
fn an_approval_offers_what_upstream_offers() {
    for case in cases("approvals") {
        let options = questions::card_options(&object(&case["request"]));
        assert_eq!(Value::Array(options), case["options"], "{case}");
    }
}

#[test]
fn a_form_of_ask_question_is_upstreams() {
    for (at, case) in cases("elicitations").iter().enumerate() {
        let form = questions::form(&object(&case["request"]));
        let asked = form
            .as_ref()
            .map(|form| Value::Array(form.questions.clone()));
        assert_eq!(asked.unwrap_or_default(), case["questions"], "form {at}");
        let Some(form) = form else { continue };
        for answer in case["answers"].as_array().unwrap() {
            let response = (form.respond)(Some(&object(&answer["answers"])));
            assert_eq!(response, answer["response"], "form {at}: {answer}");
        }
    }
}
