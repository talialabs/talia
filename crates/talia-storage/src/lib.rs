//! Storage cleanup (`storageCleanup.ts`): removes worktrees, saved browser files
//! and old logs by the user's rules, which are all off until the user turns one
//! on, and tells what it did and why the rest stayed.

pub mod files;
pub mod rules;
mod service;
mod sweep;
pub mod threads;
mod worktrees;

use std::sync::Arc;

use talia_app::{EnvironmentCapabilities, Feature, Phase, Registry, ServerOptions};
use talia_kernel::{Env, OrchestrationRegistry as _, SettingsReader};

use crate::service::{Services, StorageCleanup};

pub struct StorageFeature;

impl Feature for StorageFeature {
    fn name(&self) -> &'static str {
        "storage"
    }

    fn register(&self, app: &mut Registry) {
        app.slot::<EnvironmentCapabilities>().announce(&[
            "storageCleanup",
            "storageCleanupRun",
            "projectWorktreeCleanup",
            "settledWorktreeCleanup",
        ]);
        let cleanup = StorageCleanup::new(Services {
            store: app.needs::<talia_store::Store>(),
            env: app.needs::<Env>(),
            options: app.needs::<ServerOptions>(),
            settings: app.needs::<dyn SettingsReader>(),
            worktrees: app.wants(),
            shells: app.wants(),
            sessions: app.wants(),
            terminals: app.wants(),
            holds: app.wants(),
        });
        app.stream("server.getStorageCleanupReport", cleanup.clone());
        let run = cleanup.clone();
        app.unary("server.runStorageCleanup", move |_| {
            let run = run.clone();
            async move { run.run_now().await }
        });
        app.reactor(Arc::new(cleanup.clone()));
        let started = cleanup.clone();
        app.on_start(Phase::Background, move |_stopping| {
            let cleanup = started.clone();
            async move {
                cleanup.start();
                Ok(())
            }
        });
        app.on_stop(move || {
            let cleanup = cleanup.clone();
            async move {
                cleanup.stop().await;
                Ok(())
            }
        });
    }
}
