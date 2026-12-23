//! Against what the web app's own code says (`tests/upstream/spoken.mjs`).

use serde_json::Value;

use super::*;

fn expected() -> Value {
    serde_json::from_str(include_str!("../../../tests/upstream/expected/spoken.json"))
        .expect("JSON")
}

fn text(value: &Value) -> Option<String> {
    value.as_str().map(str::to_owned)
}

fn cases<'a>(all: &'a Value, name: &str) -> impl Iterator<Item = &'a Vec<Value>> {
    { all[name].as_array().expect("cases").iter() }.map(|case| case.as_array().expect("steps"))
}

#[test]
fn the_open_thread_is_said_as_the_web_app_says_it() {
    let all = expected();
    for (number, steps) in cases(&all, "open").enumerate() {
        let mut memory = None;
        for (at, step) in steps.iter().enumerate() {
            let turn = &step["turn"];
            let turn = Turn {
                status: match turn["status"].as_str() {
                    Some("working") => Activity::Working,
                    Some("approval") => Activity::Approval,
                    Some("input") => Activity::Input,
                    _ => Activity::Idle,
                },
                request: text(&turn["requestId"]),
                run: text(&turn["runId"]),
                run_status: text(&turn["runStatus"]),
            };
            let (next, said) = open(memory.as_ref(), turn);
            memory = Some(next);
            assert_eq!(said, step["said"].as_str(), "case {number}, step {at}");
        }
    }
}

#[test]
fn other_threads_are_said_as_the_web_app_says_them() {
    let all = expected();
    for (number, steps) in cases(&all, "others").enumerate() {
        let mut memory = Others::new();
        for (at, step) in steps.iter().enumerate() {
            let threads: Vec<Thread> = { step["threads"].as_array().expect("threads").iter() }
                .map(|thread| Thread {
                    id: text(&thread["key"]).expect("a key"),
                    title: text(&thread["title"]).expect("a title"),
                    request: match thread["request"].as_str() {
                        Some("approval") => Some(Asked::Approval),
                        Some("input") => Some(Asked::Input),
                        _ => None,
                    },
                    request_id: text(&thread["requestId"]),
                    run: text(&thread["runId"]),
                    run_status: text(&thread["runStatus"]),
                    active_run: text(&thread["activeRunId"]),
                    snoozed: thread["snoozed"] == true,
                })
                .collect();
            let shown: Vec<&str> = step["open"].as_str().into_iter().collect();
            let (next, said) = others(&memory, &threads, &shown);
            memory = next;
            assert_eq!(
                said.as_deref(),
                step["said"].as_str(),
                "case {number}, step {at}"
            );
        }
    }
}

#[test]
fn the_window_is_named_as_the_web_app_names_it() {
    let all = expected();
    for case in all["titles"].as_array().expect("titles") {
        let reader = case
            .get("screenReader")
            .map(|reader| reader["threadStatus"].as_str());
        let project = case["project"].as_str();
        let title = window_title("talia", project, case["thread"].as_str(), reader);
        assert_eq!(title, case["title"].as_str().expect("a title"), "{case}");
    }
}
