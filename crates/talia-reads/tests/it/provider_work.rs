//! `has_provider_work`, against what upstream's own query said about the same
//! rows (`upstream/make-provider-work.mjs`).

use anyhow::Result;
use serde_json::Value;
use talia_kernel::Reads;
use talia_reads::SqlReads;
use talia_store::{Options, StateDir, Store};

#[tokio::test]
async fn work_is_what_upstream_calls_work() -> Result<()> {
    let cases: Vec<Value> = serde_json::from_str(include_str!("../upstream/provider-work.json"))?;
    assert!(!cases.is_empty());
    for case in cases {
        let directory = tempfile::tempdir()?;
        let store = Store::open(Options::new(StateDir::new(directory.path()))).await?;
        let statements: Vec<String> = serde_json::from_value(case["statements"].clone())?;
        store
            .write(move |tx| -> Result<(), talia_store::Error> {
                for statement in &statements {
                    tx.execute_batch(statement)?;
                }
                Ok(())
            })
            .await?;
        let work = SqlReads::new(store).has_provider_work().await?;
        assert_eq!(case["work"], work, "{}", case["name"]);
    }
    Ok(())
}
