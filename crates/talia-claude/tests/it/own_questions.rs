//! A question one of talia's own tools asks through Claude: the card names
//! what it is about, and the person's answer is left with the request. The
//! session runs in full access, where nothing else changes.

use serde_json::{Value, json};
use talia_claude_cli::fake::{Script, Step};
use talia_model::ThreadId;
use talia_provider::ApprovalRequest;

use crate::session::{SHOWN, Scripts, Session, Setup, read};

const QUESTION: &str = "Push main and run this repository's hook file .git/hooks/pre-push?";

enum Ends {
    /// The person decides.
    With(&'static str),
    /// Claude takes its question back with no answer given.
    Withdrawn,
}

/// The card of a question `server` asks, and what is left with the request.
async fn asked(server: &str, ends: Ends) -> (Value, Option<bool>) {
    let temp = tempfile::tempdir().unwrap();
    let scripts = Scripts::default();
    let init = json!({"type": "system", "subtype": "init", "uuid": "u"});
    let result = json!({"type": "result", "subtype": "success", "is_error": false,
        "uuid": "r", "result": ""});
    let ask = json!({"subtype": "elicitation", "mcp_server_name": server,
        "message": QUESTION, "requested_schema": {"type": "object", "properties": {}}});
    let script = Script::new().initialize().expect_user().send(init);
    let script = script.ask("ask", ask);
    let script = match ends {
        Ends::With(_) => script.expect_answer("ask"),
        Ends::Withdrawn => script
            .step(Step::Wait(SHOWN.to_owned()))
            .send(json!({"type": "control_cancel_request", "request_id": "ask"})),
    };
    scripts.push(script.send(result));
    let mut session = Session::open(temp.path(), Setup::default(), scripts).await;
    let thread: ThreadId = read(json!("thread-1"));
    let request = ApprovalRequest {
        message: QUESTION.to_owned(),
        push_hooks: Some(read(json!({"branch": "main",
            "files": [".git/hooks/pre-push"], "commands": []}))),
        state: "one".to_owned(),
    };
    session
        .mcp
        .approvals
        .record(&thread, "kept".to_owned(), request);
    session.start(&json!({"text": "Open it"})).await;
    let card = session
        .until(|event| event["turnItem"]["type"] == "approval_request")
        .await["turnItem"]
        .clone();
    match ends {
        Ends::With(decision) => {
            let answer = json!({ "decision": decision });
            session.respond(&answer).await.unwrap();
        }
        Ends::Withdrawn => {
            session
                .until(|event| event["turnItem"]["status"] == "cancelled")
                .await;
        }
    }
    session.terminal().await;
    let kept = session.mcp.approvals.take(&thread, "kept").unwrap();
    (card, kept.approved)
}

#[tokio::test]
async fn talia_s_own_question_shows_its_hooks_and_keeps_the_answer() {
    for (decision, approved) in [
        ("accept", true),
        ("acceptForSession", true),
        ("decline", false),
        ("cancel", false),
    ] {
        let (card, kept) = asked("t3-code", Ends::With(decision)).await;
        assert_eq!(kept, Some(approved), "{decision}");
        assert_eq!(card["pushHooks"]["files"][0], ".git/hooks/pre-push");
        assert_eq!(card.get("appName"), None);
        let offered = card["options"].as_array().unwrap();
        let offered: Vec<_> = offered.iter().map(|option| &option["decision"]).collect();
        assert_eq!(offered, ["cancel", "decline", "accept"]);
    }
}

#[tokio::test]
async fn a_withdrawn_card_means_no() {
    let (_, kept) = asked("t3-code", Ends::Withdrawn).await;
    assert_eq!(kept, Some(false));
}

#[tokio::test]
async fn another_server_s_question_is_as_before() {
    let (card, kept) = asked("tickets", Ends::With("accept")).await;
    assert_eq!(kept, None);
    assert_eq!(card["appName"], "tickets");
    assert_eq!(card.get("pushHooks"), None);
}
