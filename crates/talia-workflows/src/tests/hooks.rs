//! Which requests on a hook are one (`deliver` in `WorkflowEngine.ts`).

use serde_json::{Value, json};
use talia_kernel::RelayedDelivery;

use super::{World, world_of};
use crate::{hooks, store};

async fn send(world: &World, headers: Value, relayed: Option<&str>) -> String {
    let id = hooks::hooks(&world.engine.registered())[0].id.clone();
    let tokens = world.store.read(store::hook_tokens).await.unwrap();
    let request = json!({ "method": "POST", "headers": headers, "query": "", "body": "" });
    let relayed = relayed.map(|id| RelayedDelivery {
        id: id.to_owned(),
        received_at: "2026-01-02T03:04:05.678Z".to_owned(),
    });
    let sent = hooks::deliver(&world.engine, &id, &tokens[&id], request, relayed).await;
    sent.ok().flatten().expect("a hook that is open")
}

#[tokio::test]
async fn what_the_account_service_sends_again_is_one_run() {
    let source = r#"const { workflow, webhook, WebhookRequest } = T3;
export default workflow(
  "t",
  { version: 1, payload: WebhookRequest, triggers: [webhook("in")] },
  Effect.fn(function* () {}),
);
"#;
    let Some(world) = world_of(source).await else {
        return;
    };
    hooks::keep(&world.engine).await.unwrap();
    let first = send(&world, json!({}), Some("one")).await;
    assert_eq!(send(&world, json!({}), Some("one")).await, first);
    assert_ne!(send(&world, json!({}), Some("two")).await, first);
    assert_ne!(send(&world, json!({}), None).await, first);
    // The sender's own id comes first: it is the same on both ways here.
    let sent = json!({ "x-github-delivery": "a" });
    let own = send(&world, sent.clone(), None).await;
    assert_ne!(own, first);
    assert_eq!(send(&world, sent.clone(), Some("three")).await, own);
    assert_eq!(send(&world, sent, Some("one")).await, own);
}
