//! What a server does with its log every few hours, done once at a given time:
//! `prune <state directory> <time>`. For `upstream/prove-prune`.

use std::sync::Arc;

use anyhow::Context as _;
use talia_kernel::Env;
use talia_kernel::testing::CountingUuids;
use talia_log::Log;
use talia_model::Timestamp;
use talia_prims::ManualClock;
use talia_store::{Options, StateDir, Store};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let usage = "usage: prune <state directory> <time>";
    let (state, at) = args.next().zip(args.next()).context(usage)?;
    let env = Env {
        clock: Arc::new(ManualClock::at(Timestamp::parse(&at)?.epoch_millis())),
        uuids: Arc::new(CountingUuids::default()),
    };
    let store = Store::open(Options::new(StateDir::new(&state))).await?;
    let log = Log::new(store.clone(), env);
    let counted = log.count_prunable().await?;
    let pruned = log.prune().await?;
    let effects = log.prune_settled_effects().await?;
    store.close().await;
    let answer = serde_json::json!({
        "counted": { "events": counted.events, "receipts": counted.receipts },
        "deleted": { "events": pruned.events, "receipts": pruned.receipts },
        "purged": pruned.purged,
        "effects": effects,
    });
    println!("{answer}");
    Ok(())
}
