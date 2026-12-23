//! The host of an app against what the web app's own says (`tests/upstream/mcp_frame.mjs`).

use std::collections::VecDeque;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use talia_native_client::mcp_frame::{self, App, Ask, Download, Host, Out, Refusal};

fn expected() -> Value {
    serde_json::from_str(include_str!("../upstream/expected/mcp_frame.json"))
        .expect("the script wrote it")
}

fn app(value: &Value) -> App {
    let output = json!({ "t3McpApp": value });
    mcp_frame::of("harbour.tides", &output).expect("the script's app")
}

/// One thing the host did, as the script writes down what the web's does.
fn written(out: &Out) -> Value {
    match out {
        Out::Post(message) => json!({ "post": message }),
        Out::Height(height) => json!({ "height": height }),
        Out::Close => json!({ "close": true }),
        Out::Ask(_, ask) => match ask {
            Ask::CallTool { name, arguments } => {
                json!({ "ask": "callTool", "name": name, "arguments": arguments })
            }
            Ask::ReadResource { uri } => json!({ "ask": "readResource", "uri": uri }),
            Ask::OpenLink { url } => json!({ "ask": "openLink", "url": url }),
            Ask::SendMessage { text } => json!({ "ask": "sendMessage", "text": text }),
            Ask::UpdateContext {
                content,
                structured,
            } => {
                let mut said = json!({ "ask": "updateContext" });
                if let Some(content) = content {
                    said["content"] = content.clone();
                }
                if let Some(structured) = structured {
                    said["structuredContent"] = structured.clone();
                }
                said
            }
            Ask::Fullscreen { on } => {
                json!({ "ask": "displayMode", "mode": if *on { "fullscreen" } else { "inline" } })
            }
            Ask::Download(files) => {
                let files: Vec<Value> = (files.iter())
                    .map(|file| match file {
                        Download::Bytes { name, mime, bytes } => {
                            json!({ "name": name, "mime": mime, "bytes": STANDARD.encode(bytes) })
                        }
                        Download::Link { name, uri, mime } => {
                            json!({ "name": name, "uri": uri, "mime": mime })
                        }
                    })
                    .collect();
                json!({ "ask": "download", "files": files })
            }
        },
    }
}

/// Numbers are one kind in the web app's JSON and two in this one's.
fn same(value: &Value) -> Value {
    match value {
        Value::Number(number) => json!(number.as_f64()),
        Value::Array(list) => Value::Array(list.iter().map(same).collect()),
        Value::Object(map) => {
            let map = map.iter().map(|(key, value)| (key.clone(), same(value)));
            Value::Object(map.collect())
        }
        other => other.clone(),
    }
}

#[test]
fn the_app_is_told_and_asked_for_what_the_web_tells_and_asks() {
    let expected = expected();
    let the_app = app(&expected["app"]);
    let conversations = expected["conversations"].as_object().unwrap();
    assert!(!conversations.is_empty());
    for (name, steps) in conversations {
        let mut host = Host::new(&the_app, "0.0.1");
        let mut context = expected["context"].clone();
        let mut waiting = VecDeque::new();
        for (index, step) in steps.as_array().unwrap().iter().enumerate() {
            let out = if let Some(message) = step.get("receive") {
                host.receive(message, &context)
            } else if let Some(call) = step.get("toolCall") {
                host.set_tool_call(call["arguments"].clone(), call.get("result").cloned())
            } else if let Some(next) = step.get("context") {
                context = next.clone();
                host.context_changed(&context)
            } else {
                let answer = &step["answer"];
                let answer = if let Some(value) = answer.get("ok") {
                    Ok(value.clone())
                } else if let Some(why) = answer["refuse"].as_str() {
                    Err(Refusal::Host(why.to_owned()))
                } else {
                    Err(Refusal::Failed(answer["fail"].as_str().unwrap().to_owned()))
                };
                host.answered(waiting.pop_front().unwrap(), answer)
            };
            waiting.extend(out.iter().filter_map(|out| match out {
                Out::Ask(token, _) => Some(*token),
                _ => None,
            }));
            let mut said: Vec<Value> = out.iter().map(written).collect();
            // The one thing this app does not say it has: what a server declared of a camera or
            // a clipboard. The scripted app declares none.
            said.iter_mut().for_each(|one| *one = same(one));
            let web = same(&step["said"]);
            assert_eq!(Value::Array(said), web, "{name}, step {index}: {step}");
        }
    }
}

#[test]
fn a_call_shows_an_app_where_the_web_shows_one() {
    let expected = expected();
    for case in expected["outputs"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let read = mcp_frame::of(name, &case["output"]).map(|app| {
            let mut said = json!({
                "attachmentId": app.attachment, "server": app.server, "tool": app.tool,
                "resourceUri": app.uri,
            });
            if let Some(csp) = app.csp {
                said["csp"] = csp;
            }
            if let Some(border) = app.border {
                said["prefersBorder"] = Value::Bool(border);
            }
            said
        });
        let mut web = case["app"].clone();
        // Of the permissions only the clipboard is given here.
        let copies = web["permissions"].get("clipboardWrite").is_some();
        let ours = mcp_frame::of(name, &case["output"]).is_some_and(|app| app.copies);
        assert_eq!(ours, copies, "{case}");
        if let Some(web) = web.as_object_mut() {
            web.remove("permissions");
        }
        assert_eq!(read.unwrap_or(Value::Null), web, "{case}");
    }
}

#[test]
fn heights_and_colours_are_the_webs() {
    let expected = expected();
    for case in expected["heights"].as_array().unwrap() {
        let height = mcp_frame::height(case[0].as_f64().unwrap());
        assert_eq!(u64::from(height), case[1].as_u64().unwrap(), "{case}");
    }
    let theme = |name: &str| Some(expected["theme"][name].as_str()?.to_owned());
    assert_eq!(mcp_frame::style_variables(theme), expected["variables"]);
}

#[test]
fn a_message_too_large_is_refused_and_not_passed_on() {
    let mut host = Host::new(&app(&expected()["app"]), "0.0.1");
    let big = "b".repeat(mcp_frame::MAX_MESSAGE);
    let asked = json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": "x", "arguments": { "big": big } },
    });
    let out = host.receive(&asked, &json!({}));
    let [Out::Post(message)] = out.as_slice() else {
        panic!("{out:?}");
    };
    assert_eq!(message["error"]["code"], -32600);
    let told = json!({ "jsonrpc": "2.0", "method": "ui/notifications/size-changed", "params": { "height": 1, "big": big } });
    assert!(host.receive(&told, &json!({})).is_empty());
}
