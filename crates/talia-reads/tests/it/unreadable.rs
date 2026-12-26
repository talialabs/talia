//! Whether a failed read is the fault of a record or of the database.

use anyhow::Result;
use talia_kernel::{ReadError, Reads};
use talia_model::ThreadId;
use talia_reads::SqlReads;
use talia_store::{Options, StateDir, Store};

#[tokio::test]
async fn a_record_is_told_from_the_database() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let store = Store::open(Options::new(StateDir::new(directory.path()))).await?;
    let threads = "INSERT INTO orchestration_v2_projection_threads (thread_id, project_id, title,
          payload_json, default_provider, runtime_mode, interaction_mode, created_at, updated_at)
        VALUES ('newer', 'p', 't', '{}', '', '', '', '', ''),
          ('blank', 'p', 't', '', '', '', '', '', '')";
    store
        .exclusive(move |conn| Ok::<_, talia_store::Error>(conn.execute_batch(threads)?))
        .await?;
    let reads = SqlReads::new(store.clone());
    let read = async |id: &str| {
        let id = ThreadId::try_from(id.to_owned()).expect("an id");
        reads.recovery_records(&id).await.expect_err("no thread")
    };
    assert!(read("newer").await.is_unreadable());
    assert!(read("blank").await.is_unreadable());
    assert!(matches!(read("none").await, ReadError::NotFound(_)));
    store.close().await;
    let closed = read("newer").await;
    assert!(!closed.is_unreadable(), "{closed:?}");
    Ok(())
}
