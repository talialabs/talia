//! The run of calls of `tests/upstream/broker.record.ts`, asked of talia's
//! broker with a browser that answers as the script says.

use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_preview::tools::broker::{Ask, Broker, Host, HostError, Operation, Request, Scope};
use talia_prims::ManualClock;

#[derive(Default)]
struct Scripted {
    answer: Mutex<Value>,
    asked: Mutex<Value>,
}

#[async_trait]
impl Host for Scripted {
    async fn answer(&self, request: Request) -> Result<Value, HostError> {
        *self.asked.lock().unwrap_or_else(PoisonError::into_inner) = json!({
            "requestId": request.request_id,
            "threadId": request.thread_id,
            "tabId": request.tab_id,
            "tabIdExplicit": request.tab_id_explicit,
            "agentSessionId": request.agent_session_id,
            "operation": request.operation.name(),
            "input": request.input,
            "timeoutMs": request.timeout_ms,
        });
        let answer = self
            .answer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if answer["ok"] == true {
            return Ok(answer["result"].clone());
        }
        let error = &answer["error"];
        Err(HostError {
            tag: error["_tag"].as_str().unwrap_or_default().to_owned(),
            message: error["message"].as_str().unwrap_or_default().to_owned(),
            detail: error.get("detail").cloned(),
        })
    }
}

#[tokio::test]
async fn calls_go_to_the_browser_and_come_back_as_upstreams_do() {
    let recorded: Value = serde_json::from_str(include_str!("../fixtures/broker.json")).unwrap();
    let browser = Arc::new(Scripted::default());
    let broker = Broker::new(
        Arc::clone(&browser) as Arc<dyn Host>,
        Arc::new(ManualClock::at(0)),
        "connection".to_owned(),
    );
    for call in recorded["calls"].as_array().unwrap() {
        let step = &call["step"];
        let session = step["session"].as_str().unwrap_or("session-1");
        let scope = Scope {
            environment_id: "environment-1".to_owned(),
            thread_id: "thread-1".to_owned(),
            provider_session_id: session.to_owned(),
            provider_instance_id: "codex".to_owned(),
        };
        let operation = step["operation"].as_str().unwrap();
        let operation = Operation::ALL
            .into_iter()
            .find(|known| known.name() == operation)
            .unwrap();
        *browser.answer.lock().unwrap() = step["answer"].clone();
        let ask = Ask {
            timeout_ms: step["timeoutMs"].as_u64(),
            keeps_tab: step["updateCurrentTab"] != false,
            ..Ask::new(
                operation,
                step.get("input").cloned().unwrap_or_else(|| json!({})),
                step["tabId"].as_str().map(str::to_owned),
            )
        };
        let outcome = broker.invoke(&scope, ask).await;
        assert_eq!(*browser.asked.lock().unwrap(), call["asked"], "{step}");
        let outcome = match outcome.result {
            Ok(result) => json!({ "ok": result }),
            Err(failure) => json!({ "error": {
                "tag": failure.tag,
                "message": failure.message,
                "json": failure.wire,
            } }),
        };
        // As text: the order of the keys is what the agent reads.
        assert_eq!(
            talia_json::stringify(&outcome),
            talia_json::stringify(&call["outcome"]),
            "{step}"
        );
    }
}
