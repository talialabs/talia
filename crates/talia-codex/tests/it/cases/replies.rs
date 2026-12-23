//! What Codex writes: its thoughts, its replies and its pictures.

use serde_json::{Value, json};

use super::{ROOT, completes, ends};
use crate::play::Play;

async fn delta(play: &mut Play, method: &str, item: &str, more: Value, text: &str) {
    let mut params = json!({
        "threadId": ROOT.0, "turnId": ROOT.1, "itemId": item, "delta": text,
    });
    let fields = params.as_object_mut().unwrap();
    fields.extend(more.as_object().unwrap().clone());
    play.says(method, params).await;
}

fn reply(id: &str, text: &str, phase: Option<&str>) -> Value {
    let mut item = json!({ "type": "agentMessage", "id": id, "text": text });
    if let Some(phase) = phase {
        item["phase"] = json!(phase);
    }
    item
}

async fn writes(play: &mut Play, id: &str, phase: Option<&str>, text: &str) {
    play.begins_item(ROOT.0, ROOT.1, reply(id, "", phase)).await;
    if !text.is_empty() {
        delta(play, "item/agentMessage/delta", id, json!({}), text).await;
    }
}

async fn wrote(play: &mut Play, id: &str, text: &str, phase: Option<&str>) {
    play.item(ROOT.0, ROOT.1, reply(id, text, phase)).await;
}

/// The texts of the agent's messages.
async fn texts(play: &mut Play) -> Vec<String> {
    let mut messages = play.messages().await;
    messages.retain(|message| message["role"] == "assistant");
    let texts = messages.iter().map(|it| it["text"].as_str().unwrap());
    texts.map(str::to_owned).collect()
}

fn of<'a>(rows: &'a [Value], native: &'a str) -> impl DoubleEndedIterator<Item = &'a Value> {
    { rows.iter() }.filter(move |row| row["nativeItemRef"]["nativeId"] == native)
}

// 4611
#[tokio::test]
async fn every_part_of_a_thought_is_kept() {
    const SUMMARY: &str = "item/reasoning/summaryTextDelta";
    const TRACE: &str = "item/reasoning/textDelta";
    for status in ["completed", "interrupted"] {
        let mut play = Play::new().await;
        play.start("go", ROOT.1).await;
        for (part, text) in [(0, "Summary "), (0, "one"), (1, "Summary two")] {
            let part = json!({ "summaryIndex": part });
            delta(&mut play, SUMMARY, "thought", part, text).await;
        }
        let part = json!({ "contentIndex": 0 });
        delta(&mut play, TRACE, "thought", part.clone(), "Raw trace").await;
        play.command(ROOT, "after", "1", "completed").await;
        let mut expected = vec!["Summary one", "Summary two", "Raw trace"];
        if status == "completed" {
            let thought = |id: &str, summary: Value, content: Value| json!({ "type": "reasoning", "id": id, "summary": summary, "content": content });
            let whole = json!(["Final summary one", "Summary two"]);
            let whole = thought("thought", whole, json!(["Raw trace"]));
            play.item(ROOT.0, ROOT.1, whole).await;
            let sudden = thought("sudden", json!(["Completion without deltas"]), json!([]));
            play.item(ROOT.0, ROOT.1, sudden).await;
            let text = "Retained when completion omits content";
            delta(&mut play, TRACE, "told", part, text).await;
            play.item(ROOT.0, ROOT.1, thought("told", json!([]), json!([])))
                .await;
            expected[0] = "Final summary one";
            expected.extend(["Completion without deltas", text]);
        }
        play.ends(ROOT.0, ROOT.1, status, Value::Null).await;
        let rows = play.latest("reasoning").await;
        let texts: Vec<_> = rows.iter().map(|row| row["text"].clone()).collect();
        assert_eq!(texts, expected);
        for row in rows {
            assert_eq!(row["status"], status);
            assert_eq!(row["streaming"], false);
        }
        assert!(self::texts(&mut play).await.is_empty());
    }
}

struct Drafts {
    drafts: [&'static str; 2],
    is_told: bool,
    /// The draft Codex ends, and its text.
    whole: Option<(&'static str, &'static str)>,
    status: &'static str,
    kept: &'static [&'static str],
}

// 4733
#[tokio::test]
async fn only_the_last_try_of_a_reply_is_kept() {
    let lost = ["Incomplete 1", "Incomplete 2"];
    let cases = [
        Drafts {
            drafts: lost,
            is_told: true,
            whole: Some(("draft-1", "The completed reply")),
            status: "completed",
            kept: &["The completed reply"],
        },
        Drafts {
            drafts: lost,
            is_told: false,
            whole: Some(("final", "The completed reply")),
            status: "completed",
            kept: &["The completed reply"],
        },
        Drafts {
            drafts: lost,
            is_told: false,
            whole: None,
            status: "failed",
            kept: &["Incomplete 2"],
        },
        Drafts {
            drafts: ["Incomplete 1", "\n"],
            is_told: false,
            whole: None,
            status: "interrupted",
            kept: &["Incomplete 1"],
        },
        Drafts {
            drafts: ["Incomplete 1", ""],
            is_told: false,
            whole: Some(("draft-2", "")),
            status: "interrupted",
            kept: &["", "Incomplete 1"],
        },
    ];
    for (case, it) in cases.iter().enumerate() {
        let mut play = Play::new().await;
        play.start("go", ROOT.1).await;
        let answer = Some("final_answer");
        wrote(
            &mut play,
            "status",
            "Checking the sources",
            Some("commentary"),
        )
        .await;
        for (index, text) in it.drafts.into_iter().enumerate() {
            let id = format!("draft-{}", index + 1);
            writes(&mut play, &id, answer, text).await;
            if index == 0 {
                play.passes(50).await;
                let rows = play.rows("assistant_message").await;
                let row = of(&rows, "draft-1").next_back().unwrap();
                assert_eq!(row["streaming"], true, "{case}");
            }
            if it.is_told {
                let error = json!({
                    "message": "Reconnecting... waiting for network",
                    "additionalDetails": "Upstream rate limit exceeded",
                    "codexErrorInfo": { "responseStreamDisconnected": { "httpStatusCode": 429 } },
                });
                let params = json!({
                    "threadId": ROOT.0, "turnId": ROOT.1, "willRetry": true, "error": error,
                });
                play.says("error", params).await;
            }
        }
        let mut items = json!([]);
        if let Some((id, text)) = it.whole {
            wrote(&mut play, id, text, answer).await;
            items = json!([reply(id, text, answer)]);
        }
        let error = match it.status {
            "failed" => json!({ "message": "stream disconnected before completion" }),
            _ => Value::Null,
        };
        let turn = json!({
            "id": ROOT.1, "items": items, "status": it.status, "error": error,
            "startedAt": 1, "completedAt": 1,
        });
        play.says(
            "turn/completed",
            json!({ "threadId": ROOT.0, "turn": turn }),
        )
        .await;
        let mut expected = vec!["Checking the sources"];
        expected.extend(it.kept);
        assert_eq!(texts(&mut play).await, expected, "{case}");
        // A row that was seen has to go when another try takes its place.
        let rows = play.rows("assistant_message").await;
        for (index, text) in it.drafts.into_iter().enumerate() {
            let id = format!("draft-{}", index + 1);
            let is_whole = it.whole.is_some_and(|(whole, _)| whole == id);
            let last = of(&rows, &id).next_back();
            if !text.is_empty() && !it.kept.contains(&text) && !is_whole {
                // It went once, unless it was never shown.
                let gone: Vec<_> = { of(&rows, &id) }
                    .filter(|row| row["status"] == "cancelled")
                    .collect();
                assert_eq!(gone.len(), 1, "{case} {id}");
                assert_eq!(last, Some(gone[0]), "{case} {id}");
                assert_eq!(gone[0]["text"], "", "{case} {id}");
            }
        }
    }
}

// 4908
#[tokio::test]
async fn a_reply_is_kept_whatever_its_phase() {
    let mut play = Play::new().await;
    play.start("go", ROOT.1).await;
    let replies = [
        ("status", "Checking the files", Some("commentary")),
        ("partial", "CODEX_RECOVERY_OK", Some("partial_answer")),
        ("final", "CODEX_RECOVERY_OK", Some("final_answer")),
        ("phaseless", "Checking the files", None),
    ];
    for (id, text, phase) in replies {
        writes(&mut play, id, phase, text).await;
        play.passes(50).await;
        let rows = play.rows("assistant_message").await;
        assert_eq!(of(&rows, id).next_back().unwrap()["streaming"], true);
        wrote(&mut play, id, text, phase).await;
    }
    completes(&mut play).await;
    assert_eq!(texts(&mut play).await, replies.map(|(_, text, _)| text));
}

// 4992
#[tokio::test]
async fn a_reply_a_stop_cuts_off_is_interrupted() {
    let mut play = Play::new().await;
    play.start("go", ROOT.1).await;
    wrote(
        &mut play,
        "status",
        "Checking the files",
        Some("commentary"),
    )
    .await;
    writes(&mut play, "reply", Some("final_answer"), "Partial reply").await;
    play.ends(ROOT.0, ROOT.1, "interrupted", Value::Null).await;
    let (rows, nodes) = (play.rows("assistant_message").await, play.nodes().await);
    let expected = [
        ("status", "Checking the files", "completed"),
        ("reply", "Partial reply", "interrupted"),
    ];
    for (id, text, status) in expected {
        let row = of(&rows, id).next_back().unwrap();
        assert_eq!(row["text"], text);
        assert_eq!(row["streaming"], false);
        assert_eq!(row["status"], status);
        assert_eq!(of(&nodes, id).next_back().unwrap()["status"], status);
    }
}

const SECRET: &str = "aW1hZ2UtYnl0ZXMtbXVzdC1uZXZlci1yZWFjaC1jbGllbnRz";

fn picture(id: &str, more: Value) -> Value {
    let mut item = json!({
        "type": "imageGeneration", "id": id, "status": "completed", "result": SECRET,
        "revisedPrompt": "A tree", "transparentBackground": true,
    });
    let fields = item.as_object_mut().unwrap();
    fields.extend(more.as_object().unwrap().clone());
    item
}

// 5066
#[tokio::test]
async fn pictures_are_in_the_reply() {
    let many = [
        json!({ "savedPath": "/tmp/a.png" }),
        json!({ "savedPath": "/tmp/a.png" }),
        json!({ "savedPath": "/tmp/failed.png", "status": "failed" }),
        json!({
            "savedPath": "/tmp/limited.png",
            "failure": { "type": "usageLimitExceeded", "limitId": "image-generation" },
        }),
        json!({ "savedPath": null }),
    ];
    let cases = [
        (Some("Done."), &many[..], "Done.\n\n![](</tmp/a.png>)"),
        (None, &many[..1], "![](</tmp/a.png>)"),
    ];
    for (text, pictures, expected) in cases {
        let mut play = Play::new().await;
        play.start("go", ROOT.1).await;
        if let Some(text) = text {
            wrote(&mut play, "answer", text, Some("final_answer")).await;
        }
        for (index, more) in pictures.iter().enumerate() {
            let item = picture(&format!("image-{index}"), more.clone());
            play.item(ROOT.0, ROOT.1, item).await;
        }
        completes(&mut play).await;
        let mut rows = play.rows("dynamic_tool").await;
        rows.retain(|row| row["toolName"] == "image_gen.imagegen");
        let statuses: Vec<_> = rows.iter().map(|row| row["status"].clone()).collect();
        let failed = |it: &Value| it["status"] == "failed" || it.get("failure").is_some();
        let expected_statuses = pictures.iter().map(|it| match failed(it) {
            true => "failed",
            false => "completed",
        });
        assert_eq!(statuses, expected_statuses.collect::<Vec<_>>());
        assert_eq!(texts(&mut play).await.last().unwrap(), expected);
        let seen = format!("{:?}", play.seen().await);
        assert!(!seen.contains(SECRET));
    }
}

// 5148
#[tokio::test]
async fn pictures_that_are_not_ready_hold_the_work_open() {
    let mut play = Play::new().await;
    play.start("go", ROOT.1).await;
    let running = json!({ "status": "inProgress", "result": "" });
    for id in ["first", "second"] {
        play.begins_item(ROOT.0, ROOT.1, picture(id, running.clone()))
            .await;
    }
    wrote(&mut play, "answer", "Done.", Some("final_answer")).await;
    completes(&mut play).await;
    assert_eq!(ends(&mut play).await, ["completed"]);
    let mut expected = "Done.".to_owned();
    for id in ["first", "second"] {
        assert!(play.runtime.has_background_work(None).await);
        let path = format!("/tmp/{id}.png");
        play.item(ROOT.0, ROOT.1, picture(id, json!({ "savedPath": path })))
            .await;
        expected += &format!("\n\n![](<{path}>)");
        assert_eq!(texts(&mut play).await.last(), Some(&expected));
    }
    assert!(!play.runtime.has_background_work(None).await);
}
