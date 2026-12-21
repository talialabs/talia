//! A filter that is not built is an error, never a wider answer.

use anyhow::Result;
use talia_kernel::{ReadError, Reads, RecordFilter};
use talia_model::*;
use talia_reads::SqlReads;
use talia_store::{Options, StateDir, Store};

#[tokio::test]
async fn filters_that_are_not_built_are_refused() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let store = Store::open(Options::new(StateDir::new(directory.path()))).await?;
    let reads = SqlReads::new(store);
    let thread_id = ThreadId::new("thread:none")?;
    let filters = [
        RecordFilter {
            provider_threads_with_pending_background_tasks_only: true,
            ..RecordFilter::default()
        },
        RecordFilter {
            provider_turn_attempt_id: Some(None),
            ..RecordFilter::default()
        },
        RecordFilter {
            recent_message_limit: Some(1),
            ..RecordFilter::default()
        },
        RecordFilter {
            delegated_deliveries_only: true,
            ..RecordFilter::default()
        },
        RecordFilter {
            latest_run_limit: Some(1),
            ..RecordFilter::default()
        },
        RecordFilter {
            subagent_child_thread_ids: Some(Vec::new()),
            ..RecordFilter::default()
        },
    ];
    for filter in filters {
        let answer = reads.thread_records(&thread_id, &[], filter).await;
        assert!(matches!(answer, Err(ReadError::NotBuilt(_))), "{answer:?}");
    }
    // A thread that does not exist is told apart from a filter that is refused.
    let answer = reads
        .thread_records(&thread_id, &[], RecordFilter::default())
        .await;
    assert!(matches!(answer, Err(ReadError::NotFound(_))), "{answer:?}");
    Ok(())
}
