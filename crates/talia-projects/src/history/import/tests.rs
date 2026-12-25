//! What upstream's `parseAgentSessionTranscript` makes of made-up session
//! files (`upstream/make-transcripts.mjs`).

use serde_json::{Value, json};
use talia_contracts_rpc::AgentSessionSource as Source;

use super::parse::{self, About, Parsed, Role};

fn ours(source: Source, parsed: Parsed) -> Value {
    let Parsed::Thread(thread) = parsed else {
        return Value::Null;
    };
    let messages: Vec<Value> = thread
        .messages
        .iter()
        .map(|message| {
            let role = match message.role {
                Role::User => "user",
                Role::Assistant => "assistant",
            };
            json!({ "role": role, "text": message.text, "createdAt": message.created_at })
        })
        .collect();
    json!({
        "source": source,
        "providerInstanceId": source,
        "providerSessionId": thread.session_id,
        "title": thread.title,
        "model": thread.model,
        "createdAt": thread.created_at,
        "updatedAt": thread.updated_at,
        "messages": messages,
        "omittedMessageCount": thread.omitted,
    })
}

#[test]
fn session_files_read_as_upstream_reads_them() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../../../tests/fixtures/transcripts.json")).unwrap();
    assert!(cases.len() > 40);
    let mut wrong = Vec::new();
    for case in cases {
        let source: Source = serde_json::from_value(case["source"].clone()).unwrap();
        let about = About {
            source,
            file_name: case["fileName"].as_str().unwrap(),
            last_active: case["lastActiveAtMs"].as_i64().unwrap(),
            most: super::read::Most::LATEST.messages,
            only_said: false,
        };
        let parsed = parse::contents(&about, case["contents"].as_str().unwrap());
        let got = ours(source, parsed);
        if got != case["thread"] {
            wrong.push(format!(
                "{} {}:\n  upstream {}\n  talia    {got}",
                case["source"], case["name"], case["thread"]
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// What a real session of Codex has is in `talia-server`'s `sessions`.
#[test]
fn what_codex_adds_to_a_prompt_is_not_said_in_a_chosen_session() {
    let user = |words: &str| {
        json!({"type": "response_item", "payload": {"type": "message", "role": "user",
            "content": [{"type": "input_text", "text": words}]}})
    };
    let lines = [
        json!({"type": "session_meta", "payload": {"id": "codex-session"}}),
        user("<environment_context>\n  <cwd>/a</cwd>\n</environment_context>"),
        user("# AGENTS.md instructions for /a\n\n<INSTRUCTIONS>\nThe rules\n</INSTRUCTIONS>"),
        user("<image name=[Image #1] path=\"/a/shot.png\">\n</image>"),
        user("<user_action>\n  <action>review</action>\n</user_action>"),
        user("<environment_context> is what?"),
    ];
    let contents: Vec<String> = lines.iter().map(ToString::to_string).collect();
    let said = |only_said| {
        let about = About {
            source: Source::Codex,
            file_name: "rollout",
            last_active: 0,
            most: 10,
            only_said,
        };
        let thread = ours(Source::Codex, parse::contents(&about, &contents.join("\n")));
        let messages = thread["messages"].as_array().unwrap().iter();
        let words = messages.map(|message| message["text"].as_str().unwrap().to_owned());
        words.collect::<Vec<_>>()
    };
    assert_eq!(said(false).len(), 5);
    let all = said(true);
    assert_eq!(all.len(), 3, "{all:?}");
    assert!(all[0].starts_with("<image") && all[1].starts_with("<user_action>"));
    assert_eq!(all[2], "<environment_context> is what?");
}

/// `tests/upstream/progress.mjs` records the redesign's answers.
#[tokio::test]
async fn an_import_says_how_far_it_is_when_upstreams_does() {
    let recorded: Vec<Value> = serde_json::from_str(include_str!(
        "../../../tests/upstream/expected/progress.json"
    ))
    .unwrap();
    for case in recorded {
        let mut sink: Vec<Value> = Vec::new();
        let mut progress = super::Progress {
            sink: &mut sink,
            told_at: None,
        };
        for step in case["steps"].as_array().unwrap() {
            let number = |at: usize| step[at].as_u64().unwrap();
            let now = step[0].as_i64().unwrap();
            let report = progress.report(number(1) + number(2), now);
            assert!(report.await.is_ok());
        }
        let told: Vec<&Value> = sink.iter().map(|event| &event["processedCount"]).collect();
        assert_eq!(json!(told), case["told"], "{case}");
    }
}
