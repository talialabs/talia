//! The widget tools against what upstream answered for them, with its `home_widgets` flag on
//! (`wire/widget-tools.json`).

use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use serde_json::{Value, json};

use crate::threads::stage;

/// A widget's id is random: the n-th one created is `home-widget:$n` on both sides.
fn named(text: &str, ids: &[String]) -> String {
    static TIME: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z").unwrap());
    let mut text = TIME.replace_all(text, "a time").into_owned();
    for (at, id) in ids.iter().enumerate() {
        text = text.replace(id, &format!("home-widget:${}", at + 1));
    }
    text
}

#[tokio::test]
async fn the_widget_tools_answer_as_upstreams() {
    let stage = stage("wire/widget-tools.json", json!({})).await;
    let (full, _full) = stage.world.sign_in("t-full").await;
    let (idle, _idle) = stage.world.sign_in("t-idle").await;
    let calls = stage.recorded["calls"].as_array().unwrap().clone();
    let mut ids: Vec<String> = Vec::new();
    let mut wrong = Vec::new();
    for call in &calls {
        // Widgets are listed by when they changed.
        stage.world.clock.advance(Duration::from_secs(1)).await;
        let authorization = match call["caller"].as_str().unwrap() {
            "full" => full.authorization.reveal().to_owned(),
            "idle" => idle.authorization.reveal().to_owned(),
            link => format!("Bearer {link}"),
        };
        let mut arguments = talia_json::stringify(&call["arguments"]);
        for (at, id) in ids.iter().enumerate() {
            arguments = arguments.replace(&format!("home-widget:${}", at + 1), id);
        }
        let arguments: Value = serde_json::from_str(&arguments).unwrap();
        let params = json!({ "name": call["tool"], "arguments": arguments });
        let asked = stage.world.ask_as(&authorization, "tools/call", params);
        let answer = stage.passing_time(asked).await;
        let created = answer["result"]["structuredContent"]["widget"]["id"].as_str();
        if let Some(created) = created
            && !ids.iter().any(|id| id == created)
        {
            ids.push(created.to_owned());
        }
        let (seen, expected) = match call.get("error") {
            Some(error) => (&answer["error"], error),
            None => (&answer["result"], &call["result"]),
        };
        let seen = named(&talia_json::stringify(seen), &ids);
        let expected = named(&talia_json::stringify(expected), &ids);
        if seen != expected {
            wrong.push(format!(
                "{}:\n  talia    {seen}\n  upstream {expected}",
                call["label"]
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert_eq!(ids.len(), 3);
}

/// Without the flag no agent hears of them.
#[tokio::test]
async fn without_the_flag_they_are_not_offered() {
    let stage = stage("wire/thread-tools.json", json!({})).await;
    let (session, _lease) = stage.world.sign_in("t-running").await;
    let authorization = session.authorization.reveal().to_owned();
    let listed = stage.world.ask_as(&authorization, "tools/list", json!({}));
    let listed = stage.passing_time(listed).await;
    let names = listed["result"]["tools"].as_array().unwrap().iter();
    let names: Vec<&str> = names.filter_map(|tool| tool["name"].as_str()).collect();
    assert!(!names.is_empty());
    assert!(!names.iter().any(|name| name.starts_with("t3_widget_")));
}
