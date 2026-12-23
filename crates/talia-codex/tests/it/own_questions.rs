//! A question one of talia's own tools asks through Codex: a person answers it
//! even in full access, and every other question is answered as before.

use serde_json::{Value, json};
use talia_model::{ThreadId, TurnItem};
use talia_provider::{AdapterEvent, ApprovalRequest, RequestResponse};

use crate::codex::from;
use crate::play::{Play, soon};

const QUESTION: &str = "Push main and run this repository's hook file .git/hooks/pre-push?";

/// A thread in full access in which `server` asks, with the request a tool of
/// talia's left there first.
async fn asks(server: &str, recorded: bool) -> Play {
    let mut play = Play::new().await;
    play.start("go", "turn-0").await;
    if recorded {
        let request = ApprovalRequest {
            message: QUESTION.to_owned(),
            push_hooks: Some(from(json!({"branch": "main",
                "files": [".git/hooks/pre-push"], "commands": []}))),
            state: "one".to_owned(),
        };
        let thread: ThreadId = from(json!("thread"));
        play.mcp
            .approvals
            .record(&thread, "kept".to_owned(), request);
    }
    let params = json!({"threadId": "native", "turnId": "turn-0", "serverName": server,
        "mode": "form", "message": QUESTION,
        "requestedSchema": {"type": "object", "properties": {}}});
    let request = json!({"id": 100, "method": "mcpServer/elicitation/request", "params": params});
    play.codex.say(request).await;
    play
}

/// What Codex is told.
async fn told(play: &mut Play) -> Value {
    loop {
        let message = soon(play.codex.request()).await;
        if message["id"] == 100 {
            return message["result"]["action"].clone();
        }
    }
}

/// The card, and the id its answer goes to.
async fn card(play: &mut Play) -> (Value, String) {
    let (mut card, mut id) = (None, None);
    play.until(|event| {
        match event {
            AdapterEvent::TurnItemUpdated { item, .. } => {
                if let TurnItem::ApprovalRequest(_) = &**item {
                    card = Some(serde_json::to_value(item).unwrap());
                }
            }
            AdapterEvent::RuntimeRequestUpdated { request, .. } => {
                id = Some(request.id.to_string());
            }
            _ => {}
        }
        card.is_some() && id.is_some()
    })
    .await;
    (card.unwrap(), id.unwrap())
}

/// The answer left with the request.
fn kept(play: &Play) -> Option<bool> {
    let thread: ThreadId = from(json!("thread"));
    play.mcp.approvals.take(&thread, "kept").unwrap().approved
}

#[tokio::test]
async fn talia_s_own_question_waits_for_a_person_in_full_access() {
    for (decision, action, approved) in [
        ("accept", "accept", true),
        ("acceptAlways", "accept", true),
        ("decline", "decline", false),
        ("cancel", "cancel", false),
    ] {
        let mut play = asks("t3-code", true).await;
        let (card, id) = card(&mut play).await;
        assert_eq!(card["pushHooks"]["files"][0], ".git/hooks/pre-push");
        assert_eq!(card.get("appName"), None);
        let options = card["options"].as_array().unwrap().iter();
        assert!(
            options
                .map(|option| &option["decision"])
                .all(|offered| offered != "acceptAlways")
        );
        let answer = RequestResponse {
            request_id: from(json!(id)),
            decision: Some(from(json!(decision))),
            feedback: None,
            answers: None,
        };
        play.runtime.respond_to_request(answer).await.unwrap();
        assert_eq!(told(&mut play).await, action, "{decision}");
        assert_eq!(kept(&play), Some(approved), "{decision}");
    }
}

#[tokio::test]
async fn a_card_nobody_answers_approves_nothing() {
    let mut play = asks("t3-code", true).await;
    card(&mut play).await;
    assert_eq!(kept(&play), None);
}

#[tokio::test]
async fn every_other_question_in_full_access_is_answered_as_before() {
    for (server, recorded) in [("tickets", true), ("t3-code", false)] {
        let mut play = asks(server, recorded).await;
        assert_eq!(told(&mut play).await, "accept", "{server}");
        if recorded {
            assert_eq!(kept(&play), None);
        }
        let cards = play
            .seen()
            .await
            .iter()
            .filter(|event| matches!(event, AdapterEvent::RuntimeRequestUpdated { .. }));
        assert_eq!(cards.count(), 0, "{server}");
    }
}
