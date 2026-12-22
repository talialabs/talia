//! What the server's tools answered, kept for the adapters, against upstream's
//! own `McpProviderSessions.ts` (`upstream/tool-results.mjs`).

use std::collections::BTreeSet;

use serde_json::{Map, Value, from_str, from_value, json};
use talia_provider::{McpSession, McpSessions, McpTools, Secret, ToolAnswer};

fn read<T: serde::de::DeserializeOwned>(value: Value) -> T {
    from_value(value).unwrap()
}

fn session(thread: &str, credential: &str) -> McpSession {
    McpSession {
        thread_id: read(json!(thread)),
        instance_id: read(json!("antigravity")),
        credential_id: credential.to_owned(),
        endpoint: String::new(),
        authorization: Secret::new(String::new()),
        capabilities: BTreeSet::default(),
        subagent: false,
        tools: McpTools::default(),
        project: None,
        missing_tools: BTreeSet::default(),
    }
}

#[test]
fn each_call_takes_what_upstream_would_give_it() {
    let recorded: Value = from_str(include_str!("../upstream/tool-results.json")).unwrap();
    let html = recorded["html"].as_array().unwrap();
    // The long pages are written as `\0html:<n>`.
    let whole = |value: &Value| -> Value {
        let named = value.as_str().and_then(|text| text.strip_prefix("\0html:"));
        named.map_or_else(
            || value.clone(),
            |index| html[index.parse::<usize>().unwrap()].clone(),
        )
    };
    let input = |step: &Value| -> Map<String, Value> {
        let fields = step["input"].as_object().unwrap().iter();
        fields
            .map(|(key, value)| (key.clone(), whole(value)))
            .collect()
    };
    for (run, steps) in recorded["runs"].as_array().unwrap().iter().enumerate() {
        let sessions = McpSessions::default();
        for (at, step) in steps.as_array().unwrap().iter().enumerate() {
            let text = |key: &str| step[key].as_str().unwrap();
            let thread = read(step["thread"].clone());
            let given = |key: &str| Some(&step[key]).filter(|value| !value.is_null());
            let answer = match text("op") {
                "set" => {
                    sessions.set(session(text("thread"), text("session")));
                    continue;
                }
                "clear" => {
                    sessions.clear(&thread, text("session"));
                    continue;
                }
                "turnOver" => {
                    sessions.clear_tool_results(&thread);
                    continue;
                }
                "record" => {
                    sessions.record_tool_result(ToolAnswer {
                        thread_id: &thread,
                        credential_id: text("session"),
                        epoch: step["epoch"].as_u64().unwrap(),
                        tool: text("tool"),
                        input: &input(step),
                        output: step["output"].clone(),
                    });
                    continue;
                }
                "page" => {
                    let mut input = input(step);
                    // A page named by its path is found by it alone.
                    input.entry("html").or_insert_with(|| json!("<p>file</p>"));
                    if input.contains_key("path") {
                        input.remove("html");
                    }
                    sessions.record_html_render(&thread, &input, step["reference"].clone());
                    continue;
                }
                "take" => {
                    let answer = sessions.take_tool_result(
                        &thread,
                        text("tool"),
                        &input(step),
                        given("reported"),
                    );
                    let epoch = sessions.tool_result_epoch(&thread);
                    assert_eq!(json!(epoch), step["epoch"], "run {run}, step {at}");
                    answer
                }
                "takePage" => sessions.take_html_render(&thread, &input(step), given("reported")),
                op => panic!("{op}"),
            };
            assert_eq!(
                answer.unwrap_or(Value::Null),
                step["answer"],
                "run {run}, step {at}: {step}"
            );
        }
    }
}

#[test]
fn only_the_thread_whose_agent_called_takes_the_answer() {
    let sessions = McpSessions::default();
    let (mine, other) = (read(json!("thread-1")), read(json!("thread-2")));
    sessions.set(session("thread-1", "one"));
    sessions.set(session("thread-2", "two"));
    let input = Map::from_iter([("message".to_owned(), json!("done"))]);
    let answer = |credential_id| ToolAnswer {
        thread_id: &mine,
        credential_id,
        epoch: sessions.tool_result_epoch(&mine),
        tool: "send_to_user",
        input: &input,
        output: json!({ "sentMessage": "done" }),
    };
    // Another thread's token is not this thread's session.
    sessions.record_tool_result(answer("two"));
    let taken = |thread| sessions.take_tool_result(thread, "send_to_user", &input, None);
    assert_eq!(taken(&mine), None);
    sessions.record_tool_result(answer("one"));
    assert_eq!(taken(&other), None);
    assert_eq!(taken(&mine), Some(json!({ "sentMessage": "done" })));
    assert_eq!(taken(&mine), None);
}
