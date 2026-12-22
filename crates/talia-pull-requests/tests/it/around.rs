//! The stack and the artifacts against what upstream asked GitHub and answered
//! (`record.sh around`).

use crate::list::{against_recording, project};

#[tokio::test]
async fn a_stack_and_artifacts_are_read_as_upstream_reads_them() -> anyhow::Result<()> {
    let recorded = include_str!("../upstream/expected/around.json");
    against_recording(
        recorded,
        vec![project("app", "Acme/App")?],
        |listing, mut input| {
            Box::pin(async move {
                let method = input["method"].as_str().unwrap_or_default().to_owned();
                if let Some(input) = input.as_object_mut() {
                    input.remove("method");
                }
                if method == "stack" {
                    return listing.stack(&input).await;
                }
                listing.artifacts(&input).await
            })
        },
        |_| {},
    )
    .await
}
