//! The ticked files against what upstream asked GitHub and answered
//! (`record.sh viewed`).

use serde_json::Value;

use crate::list::{against_recording, project};

#[tokio::test]
async fn ticked_files_are_read_and_written_as_upstream_does() -> anyhow::Result<()> {
    let recorded = include_str!("../upstream/expected/viewed.json");
    against_recording(
        recorded,
        vec![project("app", "Acme/App")?],
        |listing, mut input| {
            Box::pin(async move {
                let method = input["method"].as_str().unwrap_or_default().to_owned();
                if let Some(input) = input.as_object_mut() {
                    input.remove("method");
                }
                if method == "filesViewed" {
                    return listing.files_viewed(&input).await;
                }
                let done = listing.set_files_viewed(&input).await;
                done.map(|()| Value::Null)
            })
        },
        |_| {},
    )
    .await
}
