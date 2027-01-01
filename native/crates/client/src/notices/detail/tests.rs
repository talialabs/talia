//! Against what the web app's own code says (`tests/upstream/spoken.mjs`), and the pacing of
//! `ThreadActivityAnnouncer`.

use serde_json::Value;

use super::*;
use crate::background::Wake;
use crate::thread::Tool;

fn expected() -> Value {
    serde_json::from_str(include_str!("../../../tests/upstream/expected/spoken.json"))
        .expect("JSON")
}

fn item(id: &str, run: &str, status: Status, kind: Kind) -> Arc<Item> {
    Arc::new(Item {
        id: id.to_owned(),
        run: Some(run.to_owned()),
        status,
        ending: None,
        started: None,
        completed: None,
        kind,
        message: None,
    })
}

fn tool(title: &str) -> Tool {
    Tool {
        kind: ToolKind::Other,
        title: title.to_owned(),
        subject: String::new(),
        output: String::new(),
        lines: None,
        exit_code: None,
        args: Vec::new(),
        omitted: false,
        description: String::new(),
        declined: false,
        pictures: 0,
        viewed: None,
        changes: Vec::new(),
        found: Vec::new(),
        own: None,
        other: None,
    }
}

fn user(id: &str, run: &str) -> Arc<Item> {
    let kind = Kind::User {
        steer: None,
        text: "go".into(),
        attachments: Vec::new(),
        context: Value::Null,
        retried: false,
        author: crate::events::Author::You,
        fresh: false,
        script: None,
        switch: None,
    };
    item(id, run, Status::Done, kind)
}

fn answer(id: &str, run: &str, text: &str, streaming: bool) -> Arc<Item> {
    let status = if streaming {
        Status::Running
    } else {
        Status::Done
    };
    let kind = Kind::Assistant {
        text: text.to_owned(),
        streaming,
    };
    item(id, run, status, kind)
}

fn step(id: &str, run: &str, label: &str) -> Arc<Item> {
    item(id, run, Status::Done, Kind::Tool(tool(label)))
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

/// An entry of the recorded threads as an item of this app.
fn made(entry: &Value) -> Arc<Item> {
    let (id, run) = (text(&entry["id"]), text(&entry["run"]));
    match text(&entry["kind"]) {
        "user" | "steer" => user(id, run),
        "message" => answer(id, run, text(&entry["text"]), entry["streaming"] == true),
        "work" => step(id, run, text(&entry["label"])),
        "think" => {
            let kind = Kind::Reasoning {
                text: "hm".into(),
                streaming: false,
                cut: false,
            };
            item(id, run, Status::Done, kind)
        }
        "wake" => {
            let wake = Wake::of("command", "completed", "done", None);
            item(id, run, Status::Done, Kind::Wake(wake))
        }
        "compact" => {
            let kind = Kind::Compaction {
                words: text(&entry["label"]).to_owned(),
                failure: None,
                running: entry["running"] == true,
                ahead: false,
            };
            item(id, run, Status::Done, kind)
        }
        _ => item(id, run, Status::Done, Kind::Todo(Vec::new())),
    }
}

fn status(value: &Value) -> Activity {
    match value.as_str() {
        Some("working") => Activity::Working,
        Some("approval") => Activity::Approval,
        Some("input") => Activity::Input,
        _ => Activity::Idle,
    }
}

#[test]
fn a_turns_messages_and_steps_are_read_as_the_web_app_reads_them() {
    let all = expected();
    for (number, steps) in all["details"].as_array().expect("cases").iter().enumerate() {
        let mut before: Option<(Level, DetailMemory)> = None;
        for (at, one) in steps.as_array().expect("steps").iter().enumerate() {
            let items: Vec<Arc<Item>> = one["items"]
                .as_array()
                .expect("items")
                .iter()
                .map(made)
                .collect();
            let level = Level::of(text(&one["level"]));
            let kept = before.as_ref().filter(|(of, _)| *of == level);
            let seen = if level == Level::Status {
                Detail::default()
            } else {
                turn_detail(
                    &items,
                    None,
                    kept.and_then(|(_, memory)| memory.tail.as_deref()),
                )
            };
            let status = status(&one["status"]);
            let (memory, messages, activity) =
                next_detail(kept.map(|(_, memory)| memory), &seen, level, status);
            let wanted: Vec<&str> = one["messages"]
                .as_array()
                .expect("messages")
                .iter()
                .map(text)
                .collect();
            let wanted: Vec<String> = wanted
                .iter()
                .map(|words| words.replacen("T3 Code:", "talia:", 1))
                .collect();
            assert_eq!(messages, wanted, "case {number}, step {at}: {one}");
            assert_eq!(
                activity.as_deref(),
                one["activity"].as_str(),
                "case {number}, step {at}: {one}"
            );
            before = Some((level, memory));
        }
    }
}

#[test]
fn a_long_message_is_cut_and_a_hold_lasts_as_the_web_app_counts() {
    let all = expected();
    for case in all["cuts"].as_array().expect("cuts") {
        let next = Detail {
            activity: None,
            messages: vec![Message {
                id: "m".into(),
                text: text(&case["text"]).to_owned(),
                finished: true,
                fresh: true,
            }],
            tail: Some("m".into()),
        };
        let previous = DetailMemory::default();
        let (_, said, _) = next_detail(Some(&previous), &next, Level::Messages, Activity::Working);
        let wanted: Vec<String> = case["said"]
            .as_array()
            .expect("said")
            .iter()
            .map(|words| text(words).replacen("T3 Code:", "talia:", 1))
            .collect();
        assert_eq!(said, wanted);
    }
    for case in all["holds"].as_array().expect("holds") {
        assert_eq!(
            hold_after(text(&case["text"])),
            case["hold"].as_i64().expect("a hold")
        );
    }
    for case in all["joined"].as_array().expect("joined") {
        let parts: Vec<String> = case["parts"]
            .as_array()
            .expect("parts")
            .iter()
            .map(|part| text(part).to_owned())
            .collect();
        assert_eq!(as_one(&parts), text(&case["one"]));
    }
}

fn turn(status: Activity) -> Turn {
    Turn {
        status,
        request: None,
        run: Some("r1".into()),
        run_status: Some(
            if status == Activity::Idle {
                "completed"
            } else {
                "running"
            }
            .into(),
        ),
    }
}

fn heard(speaker: &mut Speaker, level: Level, items: &[Arc<Item>], now: Millis) -> Vec<String> {
    let detail = turn_detail(items, None, speaker.tail(level));
    speaker.hear(level, turn(Activity::Working), &detail, false, now)
}

#[test]
fn a_message_is_read_once_it_is_done_and_the_step_waits_for_it() {
    let mut speaker = Speaker::default();
    let level = Level::Everything;
    let mut items = vec![user("u", "r1")];
    assert!(
        heard(&mut speaker, level, &items, 0).is_empty(),
        "the first look is silent"
    );
    items.push(answer("a", "r1", "I look into it", true));
    assert!(heard(&mut speaker, level, &items, 100).is_empty());
    items[1] = answer("a", "r1", "I look into it now.", false);
    items.push(step("s", "r1", "Reading the file"));
    let said = heard(&mut speaker, level, &items, 200);
    assert_eq!(said, ["talia: I look into it now."]);
    // The message is being read: the step waits, and a newer one takes its place.
    items.push(step("s2", "r1", "Searching"));
    assert!(heard(&mut speaker, level, &items, 300).is_empty());
    let due = speaker.due().expect("a step waits");
    assert_eq!(due, 200 + 2_000);
    assert_eq!(speaker.tick(due - 1), None);
    assert_eq!(speaker.tick(due).as_deref(), Some("Searching"));
    assert_eq!(speaker.due(), None);
    // Nothing of it again when the thread is only looked at anew.
    assert!(heard(&mut speaker, level, &items, due + 5_000).is_empty());
}

#[test]
fn a_raised_level_replays_nothing_and_a_late_detail_says_nothing() {
    let mut speaker = Speaker::default();
    let items = vec![
        user("u", "r1"),
        answer("a", "r1", "First.", false),
        step("s", "r1", "Reading"),
    ];
    heard(&mut speaker, Level::Status, &items, 0);
    assert!(heard(&mut speaker, Level::Everything, &items, 10).is_empty());
    let detail = turn_detail(&items, None, speaker.tail(Level::Everything));
    let said = speaker.hear(
        Level::Everything,
        turn(Activity::Working),
        &detail,
        true,
        20,
    );
    assert!(said.is_empty());
}
