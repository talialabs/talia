//! The line counts of listed rows against what upstream asked GitHub and
//! answered (`record.sh stats`).

use crate::list::{against_recording, project};

#[tokio::test]
async fn listed_rows_are_counted_as_upstream_counts_them() -> anyhow::Result<()> {
    let recorded = include_str!("../upstream/expected/stats.json");
    against_recording(
        recorded,
        vec![
            project("app", "Acme/App")?,
            project("lib", "Acme/Lib")?,
            project("copy", "Acme/App")?,
        ],
        |listing, input| Box::pin(async move { listing.list_stats(&input).await }),
        |_| {},
    )
    .await
}
