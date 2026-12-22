//! The review conversation, labels and reviewers against what upstream asked
//! GitHub and answered (`record.sh talk`).

use serde_json::Value;

use crate::list::{against_recording, project};

#[tokio::test]
async fn the_conversation_and_its_choices_are_as_upstream_has_them() -> anyhow::Result<()> {
    let recorded = include_str!("../upstream/expected/talk.json");
    against_recording(
        recorded,
        vec![project("app", "Acme/App")?],
        |listing, mut input| {
            Box::pin(async move {
                let method = input["method"].as_str().unwrap_or_default().to_owned();
                if let Some(input) = input.as_object_mut() {
                    input.remove("method");
                }
                if method.ends_with("Candidates") {
                    return listing.choices(&method, &input).await;
                }
                let done = listing.act(&method, &input).await;
                done.map(|_| Value::Null)
            })
        },
        |_| {},
    )
    .await
}
