//! The widget tools against what upstream answered for them, with its `home_widgets` flag on
//! (`wire/widget-tools.json`).

use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use serde_json::{Value, json};

use crate::support::{fixture, told};
use crate::threads::{stage, stage_of};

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
    // Threads here that a link started, one of which the user has since taken over.
    let (linked, _linked) = stage.world.sign_in("t-linked").await;
    let (adopted, _adopted) = stage.world.sign_in("t-adopted").await;
    let calls = stage.recorded["calls"].as_array().unwrap().clone();
    let mut ids: Vec<String> = Vec::new();
    let mut wrong = Vec::new();
    for call in &calls {
        // Widgets are listed by when they changed.
        stage.world.clock.advance(Duration::from_secs(1)).await;
        let authorization = match call["caller"].as_str().unwrap() {
            "full" => full.authorization.reveal().to_owned(),
            "idle" => idle.authorization.reveal().to_owned(),
            "started-by-link" => linked.authorization.reveal().to_owned(),
            "adopted" => adopted.authorization.reveal().to_owned(),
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
        let expected = match authorization.starts_with("Bearer link") {
            true => expected.clone(),
            false => told(expected),
        };
        let seen = named(&talia_json::stringify(seen), &ids);
        let expected = named(&talia_json::stringify(&expected), &ids);
        if seen != expected {
            wrong.push(format!(
                "{}:\n  talia    {seen}\n  upstream {expected}",
                call["label"]
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert_eq!(ids.len(), 4);
}

/// Without the flag no agent hears of them, and none can call one by its name.
#[tokio::test]
async fn without_the_flag_they_are_neither_listed_nor_called() {
    for flags in [None, Some("home_widgets=false"), Some("home_widgets=ON")] {
        let mut recorded = fixture("wire/widget-tools.json");
        recorded["flagList"] = json!(flags);
        let stage = stage_of(recorded, json!({})).await;
        let (session, _lease) = stage.world.sign_in("t-full").await;
        for authorization in [session.authorization.reveal(), "Bearer link-full-access"] {
            let listed = stage.world.ask_as(authorization, "tools/list", json!({}));
            let listed = stage.passing_time(listed).await;
            let names = listed["result"]["tools"].as_array().unwrap().iter();
            let names: Vec<&str> = names.filter_map(|tool| tool["name"].as_str()).collect();
            assert!(!names.is_empty());
            assert!(!names.iter().any(|name| name.contains("widget_")));
            for tool in ["t3_widget_set", "t3_widget_list", "t3_widget_delete"] {
                let params = json!({ "name": tool, "arguments": {} });
                let asked = stage.world.ask_as(authorization, "tools/call", params);
                let answer = stage.passing_time(asked).await;
                let message = answer["error"]["message"].as_str().unwrap();
                let named = match authorization.starts_with("Bearer link") {
                    true => tool,
                    false => talia_agent_names::shown(tool),
                };
                assert_eq!(message, format!("Tool '{named}' not found"), "{flags:?}");
            }
        }
    }
}
