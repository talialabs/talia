//! What a thread asks for in the request's own words, against the `refurnish` fork's own code
//! (`tests/upstream/asked.mjs`).

use std::sync::Arc;

use serde_json::{Value, json};
use talia_native_client::requests::{Approval, Asked, Reply, Waiting};
use talia_native_client::secret;
use talia_native_client::shell::inbox::request_words;
use talia_native_client::thread::{Item, Kind, Status};

fn kind(asked: &Value) -> Kind {
    let words = asked["words"].as_str().expect("words").to_owned();
    let pending = asked["pending"] == true;
    let waiting = Waiting {
        pending,
        reply: Reply::Live,
        since: asked["at"].as_i64(),
        decision: None,
    };
    match asked["kind"].as_str() {
        Some("approval") => Kind::Approval(Approval {
            request: "r".to_owned(),
            what: "command".to_owned(),
            prompt: words,
            reason: asked["reason"].as_str().unwrap_or_default().to_owned(),
            app: String::new(),
            options: None,
            still_asks: None,
            files: Vec::new(),
            waiting,
        }),
        Some("question") => Kind::Question(Asked {
            request: "r".to_owned(),
            questions: serde_json::from_value(json!([{"question": words}])).expect("a question"),
            message: false,
            given: Vec::new(),
            files: Vec::new(),
            waiting,
        }),
        _ => Kind::Secret(Box::new(secret::Request {
            thread: "t".to_owned(),
            label: words,
            reason: String::new(),
            url: None,
            inputs: Vec::new(),
            named: false,
            file: false,
            state: if pending {
                secret::State::Pending
            } else {
                secret::State::Saved
            },
            elsewhere: false,
        })),
    }
}

#[test]
fn a_request_is_told_in_its_own_words() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../upstream/expected/asked.json")).expect("answers");
    assert!(cases.len() > 15);
    for case in cases {
        let asked = case["asked"].as_array().expect("requests").iter();
        let items: Vec<Arc<Item>> = asked
            .enumerate()
            .map(|(at, one)| {
                Arc::new(Item {
                    id: at.to_string(),
                    run: None,
                    status: Status::Running,
                    ending: None,
                    started: None,
                    completed: None,
                    kind: kind(one),
                    message: None,
                })
            })
            .collect();
        let words = request_words(&items);
        assert_eq!(
            words.as_deref(),
            case["words"].as_str(),
            "{}",
            case["asked"]
        );
    }
}
