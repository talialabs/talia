//! The rendering, the filters and the signature check against what upstream's
//! own functions answer for the same requests (`tests/webhook.json`).

use serde_json::{Value, json};
use talia_contracts_rpc::{ScheduledTaskWebhookFilter, ScheduledTaskWebhookSignature};

use super::template::{self, Request, redact_headers, redact_query};
use super::{filter, verify};

fn recorded() -> Value {
    talia_json::parse(include_str!("../../tests/webhook.json")).expect("the recording")
}

fn text(value: &Value) -> String {
    value.as_str().expect("a text").to_owned()
}

fn request(value: &Value) -> Request {
    let headers = value["headers"].as_object().expect("headers");
    Request {
        method: text(&value["method"]),
        path: text(&value["path"]),
        query: text(&value["query"]),
        headers: headers
            .iter()
            .map(|(name, value)| (name.clone(), text(value)))
            .collect(),
        body_text: text(&value["bodyText"]),
    }
}

#[test]
fn a_prompt_is_filled_in_as_upstream_fills_it() {
    let recorded = recorded();
    let cases = recorded["render"].as_array().expect("cases");
    let differing: Vec<String> = cases
        .iter()
        .filter_map(|case| {
            let rendered = template::render(
                &text(&case["template"]),
                &request(&case["request"]),
                &text(&case["frameId"]),
                case["raw"] == json!(true),
            );
            let ours = json!({ "prompt": rendered.prompt, "missing": rendered.missing });
            (ours != case["result"]).then(|| {
                format!(
                    "{}:\n  upstream {}\n  talia    {ours}",
                    case["name"], case["result"]
                )
            })
        })
        .collect();
    assert!(differing.is_empty(), "{}", differing.join("\n"));
}

#[test]
fn credentials_are_redacted_as_upstream_redacts_them() {
    let recorded = recorded();
    let headers = request(&recorded["filterRequest"]).headers;
    assert_eq!(
        Value::Object(redact_headers(&headers)),
        recorded["redactions"]["headers"]
    );
    let query = text(&recorded["filterRequest"]["query"]);
    assert_eq!(redact_query(&query), text(&recorded["redactions"]["query"]));
    for case in recorded["redactions"]["queries"]
        .as_array()
        .expect("queries")
    {
        assert_eq!(redact_query(&text(&case["input"])), text(&case["output"]));
    }
}

#[test]
fn filters_pass_what_upstreams_pass() {
    let recorded = recorded();
    let base = request(&recorded["filterRequest"]);
    let mut big = base.clone();
    big.query = String::new();
    big.headers = vec![("content-type".into(), "application/json".into())];
    big.body_text = text(&recorded["bigBody"]);
    let filters = |value: &Value| -> Vec<ScheduledTaskWebhookFilter> {
        serde_json::from_value(value.clone()).expect("filters")
    };
    for case in recorded["filters"].as_array().expect("cases") {
        if let Some(one) = case.get("filter") {
            let failed = filter::failed(&filters(&json!([one])), &base);
            assert_eq!(failed.is_none(), case["passed"] == json!(true), "{one}");
            continue;
        }
        let asked = if case["big"] == json!(true) {
            &big
        } else {
            &base
        };
        let failed = filter::failed(&filters(&case["set"]), asked);
        let expected = case["failed"].as_object().map(|failed| {
            let number = failed["index"].as_u64().expect("an index") + 1;
            let path = text(&failed["path"]);
            format!("Filter {number} ({path}) did not match.")
        });
        assert_eq!(failed, expected, "{}", case["set"]);
    }
}

#[test]
fn a_signature_is_accepted_when_upstream_accepts_it() {
    let recorded = recorded();
    let secret = text(&recorded["secret"]);
    let body = text(&recorded["payload"]);
    let cases = recorded["signatures"].as_array().expect("cases");
    assert!(cases.iter().any(|case| case["ok"] == json!(true)));
    for case in cases {
        let signature: ScheduledTaskWebhookSignature = serde_json::from_value(json!({
            "header": "X-Signature",
            "encoding": case["encoding"],
            "prefix": case["prefix"],
        }))
        .expect("a signature");
        let value = text(&case["value"]);
        let ok = verify::signed(&signature, &secret, Some(&value), body.as_bytes());
        assert_eq!(ok, case["ok"] == json!(true), "{case}");
        assert!(!verify::signed(
            &signature,
            "other",
            Some(&value),
            body.as_bytes()
        ));
        assert!(!verify::signed(&signature, &secret, None, body.as_bytes()));
    }
}

#[test]
fn a_token_is_32_bytes_and_only_itself_matches() {
    let random = talia_prims::SystemRandom;
    let token = verify::new_token(&random);
    assert_eq!(token.len(), 43);
    assert!(verify::matches(&token, &token));
    assert!(!verify::matches(&token[1..], &token));
    assert!(!verify::matches("", &token));
    assert_ne!(token, verify::new_token(&random));
}

#[test]
fn a_value_far_longer_written_out_than_sent_is_cut() {
    // Sent in 5 kB; written out, 2,000 lines of 1,000 spaces each.
    let body = format!(
        "{}{}{}",
        "[".repeat(500),
        vec!["1"; 2_000].join(","),
        "]".repeat(500)
    );
    let request = Request {
        method: "POST".to_owned(),
        path: "/".to_owned(),
        query: String::new(),
        headers: vec![("content-type".to_owned(), "application/json".to_owned())],
        body_text: body,
    };
    for raw in [false, true] {
        let rendered = template::render("{{body.0}}{{body.0}}{{body.0}}", &request, "f", raw);
        assert_eq!(rendered.cut, !raw, "raw {raw}");
        assert!(rendered.missing.is_empty());
    }
    let prompt = template::render("{{body.0}}{{body.0}}{{body.0}}", &request, "f", false).prompt;
    assert!(
        prompt.len() > 3 * 120_000 && prompt.len() < 400_000,
        "{}",
        prompt.len()
    );
}
