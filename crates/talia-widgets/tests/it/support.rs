//! A store in a temporary folder, a clock that stands still until a test moves
//! it, and ids that repeat what the recording's random bytes give.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use talia_app::Need;
use talia_kernel::Env;
use talia_prims::{ManualClock, UuidSource};
use talia_store::{Options, StateDir, Store};
use tempfile::TempDir;

/// 2026-01-02T03:04:05.006Z, where the recording's clock starts.
pub const START: i64 = 1_767_323_045_006;

#[derive(Default)]
pub struct Ids(AtomicU8);

impl UuidSource for Ids {
    /// The n-th id has n in every byte, but for the version and variant.
    fn v4(&self) -> String {
        let n = self.0.fetch_add(1, Ordering::Relaxed) + 1;
        let byte = format!("{n:02x}");
        let version = (n & 0x0f) | 0x40;
        let variant = (n & 0x3f) | 0x80;
        format!(
            "{}-{}-{version:02x}{byte}-{variant:02x}{byte}-{}",
            byte.repeat(4),
            byte.repeat(2),
            byte.repeat(6)
        )
    }

    fn v7(&self) -> String {
        unreachable!("widgets have version 4 ids")
    }
}

pub struct Server {
    pub store: Arc<Store>,
    pub env: Arc<Env>,
    pub clock: ManualClock,
    _folder: TempDir,
}

impl Server {
    pub async fn start() -> Server {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::open(Options::new(StateDir::new(folder.path())))
            .await
            .unwrap();
        let clock = ManualClock::at(START);
        let env = Env {
            clock: Arc::new(clock.clone()),
            uuids: Arc::new(Ids::default()),
        };
        Server {
            store: Arc::new(store),
            env: Arc::new(env),
            clock,
            _folder: folder,
        }
    }

    pub fn needs(&self) -> (Need<Store>, Need<Env>) {
        (
            Need::ready(Arc::clone(&self.store)),
            Need::ready(Arc::clone(&self.env)),
        )
    }

    pub async fn sql(&self, sql: String) {
        self.store
            .write(move |tx| -> Result<(), talia_store::Error> {
                tx.execute_batch(&sql)?;
                Ok(())
            })
            .await
            .unwrap();
    }
}
