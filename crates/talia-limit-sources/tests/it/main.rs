//! The feature as the server assembles it.

mod sources;

use std::sync::{Arc, Mutex, PoisonError};

use talia_app::{Feature, Registry};
use talia_contracts::ServerSettings;
use talia_kernel::testing::CountingUuids;
use talia_kernel::{Env, SettingsReader};
use talia_prims::ManualClock;

/// 2026-12-22T00:00:00.000Z
const NOW: i64 = 1_797_897_600_000;

struct Settings(Mutex<Arc<ServerSettings>>);

impl SettingsReader for Settings {
    fn current(&self) -> Arc<ServerSettings> {
        Arc::clone(&self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// What the rest of the server gives the feature.
struct Around {
    clock: ManualClock,
    settings: Arc<Settings>,
}

impl Feature for Around {
    fn name(&self) -> &'static str {
        "around"
    }

    fn register(&self, app: &mut Registry) {
        app.provides::<Env>(Arc::new(Env {
            clock: Arc::new(self.clock.clone()),
            uuids: Arc::new(CountingUuids::default()),
        }));
        app.provides::<dyn SettingsReader>(Arc::clone(&self.settings) as _);
    }
}
