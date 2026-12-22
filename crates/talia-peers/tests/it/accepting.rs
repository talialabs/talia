//! The requests of `upstream/requests.json`: the sign-in of a link, what is
//! refused on the way, and what a link's token opens. `upstream/accepting.mjs`
//! sent them to upstream.

use std::collections::HashMap;

use regex::Regex;
use serde_json::{Map, Value, json};

use crate::support::{Expected, Side, ask, plain};

fn filled(text: &str, kept: &HashMap<String, String>) -> String {
    let hole = Regex::new(r"\{\{([^}]+)\}\}").unwrap();
    let fill = |found: &regex::Captures<'_>| {
        let kept = kept.get(&found[1]);
        kept.unwrap_or_else(|| panic!("no {}", &found[1])).clone()
    };
    hole.replace_all(text, fill).into_owned()
}

fn body_of(step: &Value, kept: &HashMap<String, String>) -> (Option<&'static str>, String) {
    if let Some(body) = step.get("json") {
        return (Some("application/json"), filled(&body.to_string(), kept));
    }
    if let Some(form) = step.get("form").and_then(Value::as_object) {
        let mut body = url::form_urlencoded::Serializer::new(String::new());
        for (name, value) in form {
            body.append_pair(name, &filled(value.as_str().unwrap(), kept));
        }
        return (Some("application/x-www-form-urlencoded"), body.finish());
    }
    let text = step.get("text").and_then(Value::as_str);
    (None, text.unwrap_or_default().to_owned())
}

#[tokio::test]
async fn answers_as_upstream_does() {
    let mut expected = Expected::read("accepting.json");
    let script = include_str!("../upstream/requests.json");
    let script: Vec<Value> = serde_json::from_str(script).unwrap();
    let side = Side::start("right").await;
    let mut kept = HashMap::from([("origin".to_owned(), side.origin())]);
    // The newest first, as a kept value may hold an older one.
    let mut names = vec![(side.origin(), "<origin>")];
    for step in &script {
        if let Some(name) = step.get("code").and_then(Value::as_str) {
            let code = side.code(step["of"].clone()).await;
            kept.insert(name.to_owned(), code.clone());
            names.insert(0, (code, name_of(name)));
            continue;
        }
        let name = step["step"].as_str().unwrap();
        if name == "the token: the clients" {
            // The page for a route nobody has: not a part of these crates.
            expected.take(name);
            continue;
        }
        let (kind, body) = body_of(step, &kept);
        let mut headers: Vec<(String, String)> = kind
            .map(|kind| ("content-type".to_owned(), kind.to_owned()))
            .into_iter()
            .collect();
        for (name, value) in step["headers"].as_object().into_iter().flatten() {
            headers.push((name.clone(), filled(value.as_str().unwrap(), &kept)));
        }
        let method = step["method"].as_str().unwrap_or("POST");
        let url = side.origin() + step["path"].as_str().unwrap();
        let answer = ask(method, &url, &headers, body).await;
        for (name, pattern) in step["keep"].as_object().into_iter().flatten() {
            let pattern = Regex::new(pattern.as_str().unwrap()).unwrap();
            let found = pattern.captures(&answer.body);
            let found = found.unwrap_or_else(|| panic!("{name}: {answer:?}"))[1].to_owned();
            names.insert(0, (found.clone(), name_of(name)));
            kept.insert(name.clone(), found);
        }
        let mut got = Map::new();
        got.insert("status".to_owned(), json!(answer.status));
        for (key, header) in [("type", "content-type"), ("cache", "cache-control")] {
            if let Some(value) = answer.header(header) {
                got.insert(key.to_owned(), json!(value));
            }
        }
        let port = (side.port.to_string(), "<port>");
        let mut names = names.clone();
        names.push(port);
        got.insert("body".to_owned(), json!(plain(&answer.body, &names)));
        assert_eq!(Value::Object(got), expected.take(name), "{name}");
    }
    assert!(expected.left().is_empty(), "{:?}", expected.left());
}

/// Upstream reads 1 MiB from anybody. Nothing a linking server sends comes near
/// this.
#[tokio::test]
async fn a_strangers_body_is_short() {
    let side = Side::start("right").await;
    let body = json!({ "client_name": "x".repeat(16 * 1024) });
    for path in ["/oauth/mcp/register", "/oauth/mcp/decision"] {
        let answer = side.post(path, &body, false).await;
        assert_eq!(answer.status, 413, "{path}");
    }
}

fn name_of(name: &str) -> &'static str {
    Box::leak(format!("<{name}>").into_boxed_str())
}
