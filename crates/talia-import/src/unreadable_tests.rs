//! What no broken record of the tests on a whole import leads to.

use std::collections::BTreeSet;
use std::sync::Arc;

use talia_kernel::Env;
use talia_kernel::testing::CountingUuids;
use talia_model::ThreadId;
use talia_prims::ManualClock;
use talia_reads::SqlReads;
use talia_store::rusqlite::Connection;
use talia_store::{Options, StateDir, Store};

use super::Aside;
use crate::error::Error;
use crate::park::Stopped;

#[path = "../tests/it/busy.rs"]
mod busy;

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_that_could_still_start_is_left_out() {
    let dir = tempfile::tempdir().unwrap();
    let state = StateDir::new(dir.path());
    let store = Store::open(Options::new(state.clone())).await.unwrap();
    let db = Connection::open(state.database()).unwrap();
    busy::load(&db);
    let broken = "UPDATE orchestration_v2_projection_runs SET payload_json = '{}'
         WHERE thread_id = 'parity-asking' AND status = 'running'";
    assert_eq!(db.execute(broken, []).unwrap(), 1);

    let env = Env {
        clock: Arc::new(ManualClock::at(1_798_000_000_000)),
        uuids: Arc::new(CountingUuids::default()),
    };
    let reads = Arc::new(SqlReads::new(store.clone()));
    for starts in [false, true] {
        let mut aside = Aside::new(&store, reads.clone(), &env, BTreeSet::new());
        let id = ThreadId::new("parity-asking").unwrap();
        let error = Error::Changed(dir.path().to_owned());
        aside
            .put(&id, error, &mut Stopped::default())
            .await
            .unwrap();
        if starts {
            let queued = "UPDATE orchestration_v2_projection_runs SET status = 'queued'
                 WHERE thread_id = 'parity-asking'";
            assert!(db.execute(queued, []).unwrap() > 0);
        }
        let threads = aside.finish().await.unwrap();
        let [thread] = threads.as_slice() else {
            panic!("{threads:?}");
        };
        assert_eq!(thread.left_out, starts);
    }
    store.close().await;
}
