//! The log as the server takes it in.

use std::sync::Arc;

use talia_app::Registry;
use talia_kernel::testing::env;
use talia_kernel::{Env, EventSink, Lane, Outbox};
use talia_log::LogFeature;
use talia_store::{Options, StateDir, Store};
use tempfile::TempDir;

#[tokio::test]
async fn the_feature_offers_the_sink_and_the_outbox() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(Options::new(StateDir::new(directory.path())))
        .await
        .unwrap();
    let mut app = Registry::new();
    app.provides::<Store>(Arc::new(store));
    app.provides::<Env>(Arc::new(env()));
    app.add(&LogFeature);
    let sink = app.needs::<dyn EventSink>();
    let outbox = app.needs::<dyn Outbox>();
    assert!(app.finish().is_ok());

    assert_eq!(sink.get().latest_sequence(None).await.unwrap(), 0);
    let claimed = outbox.get().claim_next(Lane::Turns, "worker:1").await;
    assert!(claimed.unwrap().is_none());
}
