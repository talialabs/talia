//! One pull request against what upstream asked GitHub and answered
//! (`record.sh detail`).

use serde_json::{Value, json};

use crate::list::{against_recording, project};

#[tokio::test]
async fn a_pull_request_is_read_as_upstream_reads_it() -> anyhow::Result<()> {
    let recorded = include_str!("../upstream/expected/detail.json");
    against_recording(
        recorded,
        vec![project("app", "Acme/App")?],
        |listing, input| Box::pin(async move { listing.detail(&input).await }),
        |answer: &mut Value| {
            if let Some(detail) = answer.pointer_mut("/ok") {
                detail["observedAt"] = json!(0);
            }
        },
    )
    .await
}
