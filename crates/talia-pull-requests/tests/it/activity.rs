//! The conversation of a pull request against what upstream asked GitHub and
//! answered (`record.sh activity`).

use crate::list::{against_recording, project};

#[tokio::test]
async fn a_conversation_is_read_as_upstream_reads_it() -> anyhow::Result<()> {
    let recorded = include_str!("../upstream/expected/activity.json");
    against_recording(
        recorded,
        vec![project("app", "Acme/App")?],
        |listing, input| Box::pin(async move { listing.activity(&input).await }),
        |_| {},
    )
    .await
}
