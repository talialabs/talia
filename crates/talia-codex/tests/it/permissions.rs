//! What Codex is given is what the card named, also when a newer one asks for
//! more.

use serde_json::{Value, json};
use talia_model::RuntimeMode;
use talia_provider::{AdapterEvent, RequestResponse};

use crate::codex::from;
use crate::play::{Play, soon};

async fn asks(permissions: Value) -> Play {
    let mut play = Play::new().await;
    let mut input = play.input("go");
    input.runtime_policy.runtime_mode = RuntimeMode::ApprovalRequired;
    play.start_with(input, "root").await;
    let params = json!({
        "threadId": "native", "turnId": "root", "itemId": "more", "startedAtMs": 0,
        "cwd": "/", "reason": null, "permissions": permissions,
    });
    let method = "item/permissions/requestApproval";
    let request = json!({ "id": 7, "method": method, "params": params });
    play.codex.say(request).await;
    play
}

#[tokio::test]
async fn a_permission_the_card_does_not_name_is_not_granted() {
    let mut play = asks(json!({
        "network": { "enabled": true, "listen": true },
        "fileSystem": { "write": ["/out"], "execute": ["/bin"] },
        "screen": { "enabled": true },
    }))
    .await;
    let mut asked = None;
    play.until(|event| match event {
        AdapterEvent::RuntimeRequestUpdated { request, .. } => {
            asked = Some(request.id.clone());
            true
        }
        _ => false,
    })
    .await;
    let answer = RequestResponse {
        request_id: asked.unwrap(),
        decision: Some(from(json!("acceptForSession"))),
        feedback: None,
        answers: None,
    };
    play.runtime.respond_to_request(answer).await.unwrap();
    let answer = soon(play.codex.request()).await;
    assert_eq!(answer["id"], 7);
    let known = json!({ "network": { "enabled": true }, "fileSystem": { "write": ["/out"] } });
    let given = json!({ "permissions": known, "scope": "session" });
    assert_eq!(answer["result"], given);
}

/// One that cannot be read is refused without asking, as upstream's client does.
#[tokio::test]
async fn a_place_of_an_unknown_kind_is_refused() {
    let path = json!({ "type": "device", "path": "/dev/x" });
    let entries = json!([{ "access": "write", "path": path }]);
    let mut play = asks(json!({ "fileSystem": { "entries": entries } })).await;
    let answer = soon(play.codex.request()).await;
    assert_eq!(answer["id"], 7);
    assert!(answer["error"].is_object(), "{answer}");
}
