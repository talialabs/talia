//! The history of another conversation.

use serde_json::json;
use talia_model::HistoricalMessage;
use talia_provider::AdapterError;

use super::threads::{Served, asked, causes, does};
use super::{ROOT, completes};
use crate::codex::{ensure, from, native, resume};
use crate::play::{Play, soon};

fn past() -> Vec<HistoricalMessage> {
    ["user", "assistant"]
        .map(|role| {
            from(json!({
                "role": role, "text": format!("What the {role} said"), "threadId": "source",
                "runId": "source run", "itemId": format!("source {role}"),
                "providerThreadId": null, "kind": format!("{role}_message"),
                "status": "interrupted",
            }))
        })
        .to_vec()
}

// 1695
#[tokio::test]
async fn history_goes_into_the_thread_or_to_whoever_sends_it_otherwise() {
    let cases = [
        (None, Ok(true)),
        (Some(-32601), Ok(false)),
        (Some(-32602), Err("Injection rejected")),
    ];
    for (code, expected) in cases {
        let mut play = Play::new().await;
        assert!(play.runtime.features().inject_history);
        let injected = does(&play, |runtime, thread| async move {
            let context = "Historical conversation".to_owned();
            runtime.inject_history(&thread, past(), context).await
        });
        let served = play.codex.serves(|_, _| match code {
            None => Ok(json!({})),
            Some(code) => Err(json!({ "code": code, "message": "Injection rejected" })),
        });
        let served = served.await;
        let params = asked(&served, "thread/inject_items");
        let items = params[0]["items"].as_array().unwrap();
        assert_eq!(items.len(), 3);
        let context = json!([{ "type": "input_text", "text": "Historical conversation" }]);
        assert_eq!(
            items[0],
            json!({ "type": "message", "role": "user", "content": context })
        );
        for (item, (role, kind)) in items[1..]
            .iter()
            .zip([("user", "input_text"), ("assistant", "output_text")])
        {
            assert_eq!(item["role"], role);
            assert_eq!(item["content"][0]["type"], kind);
            let text = item["content"][0]["text"].as_str().unwrap();
            assert!(text.ends_with(&format!("\nWhat the {role} said")), "{text}");
        }
        match (soon(injected).await.unwrap(), expected) {
            (Ok(is_in), Ok(expected)) => assert_eq!(is_in, expected),
            (Err(error), Err(expected)) => {
                assert!(matches!(
                    error,
                    AdapterError::Protocol { payload: None, .. }
                ));
                assert!(causes(&error).contains(expected));
            }
            (injected, _) => panic!("{injected:?}"),
        }
    }
}

/// The turn start opens a new session when Codex refuses the history of the old
/// one. The old one stays with Codex as it is and can be read.
#[tokio::test]
async fn a_new_session_leaves_the_old_one_as_it_is() {
    let mut play = Play::new().await;
    play.start("Finish.", ROOT.1).await;
    completes(&mut play).await;
    let ensured = does(&play, |runtime, mut old| async move {
        old.native_thread_ref = None;
        let mut input = ensure();
        input.existing = Some(old);
        input.force_new = true;
        runtime.ensure_thread(input).await
    });
    let mut fresh = native();
    fresh["thread"]["id"] = json!("fresh");
    let served: Served = play.codex.serves(|_, _| Ok(fresh.clone())).await;
    let id = |thread: talia_model::ProviderThread| thread.native_thread_ref.unwrap().native_id;
    assert_eq!(json!(id(soon(ensured).await.unwrap().unwrap())), "fresh");
    let others = ["config/read", "thread/start", "thread/name/set"];
    assert!(
        served.iter().all(|(it, _)| others.contains(&it.as_str())),
        "{served:?}"
    );
    assert_eq!(asked(&served, "thread/start").len(), 1);

    let resumed = does(&play, |runtime, old| async move {
        runtime.resume_thread(resume(&old)).await
    });
    let served = play.codex.serves(|_, _| Ok(native())).await;
    assert_eq!(json!(id(soon(resumed).await.unwrap().unwrap())), ROOT.0);
    assert_eq!(asked(&served, "thread/resume")[0]["threadId"], ROOT.0);
}
