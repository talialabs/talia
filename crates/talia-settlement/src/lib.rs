//! What the server does by itself for the user: threads that have gone quiet
//! are settled (`orchestration-v2/ThreadSettlementService.ts`) and compacted
//! before their prompt cache expires (`IdleCompactionService.ts`), and a
//! working session gets a copy compacted beside it
//! (`BackgroundCompactionService.ts`).

mod background;
mod candidate;
mod command;
mod foreground;
mod idle;
mod limit_worker;
pub mod limits;
mod links;
mod rechecks;
pub mod rules;
mod scripts;
mod service;
mod sweep;

use std::sync::Arc;

pub use background::{BackgroundCompaction, BackgroundServices};
pub use candidate::{Candidate, QuietRun, candidates};
pub use command::{AutoSettle, Waiting};
pub use idle::{IdleCompaction, IdleServices};
pub use limit_worker::{LimitRecovery, RecoveryServices};
pub use links::{Chain, resolve_chains, visible};
pub use service::{Services, Settlement, closes_a_pull_request};
pub use sweep::{Ports, Sweeper};
use talia_app::{EnvironmentCapabilities, Feature, Phase, Registry};
use talia_kernel::{
    Dispatcher, Env, EventSink, FirstSweep, OrchestrationRegistry, Reads, Sessions, SettingsReader,
};
use talia_provider::BackgroundCompactions;

pub struct SettlementFeature;

impl Feature for SettlementFeature {
    fn name(&self) -> &'static str {
        "settlement"
    }

    fn register(&self, app: &mut Registry) {
        app.slot::<EnvironmentCapabilities>()
            .announce(&["threadAutoSettlement", "threadAutoSettlementScope"]);
        let settlement = Settlement::new(Services {
            store: app.needs::<talia_store::Store>(),
            env: app.needs::<Env>(),
            reads: app.needs::<dyn Reads>(),
            sink: app.needs::<dyn EventSink>(),
            dispatcher: app.needs::<dyn Dispatcher>(),
            settings: app.needs::<dyn SettingsReader>(),
            projects: app.wants(),
            terminals: app.wants(),
            shells: app.wants(),
            pull_requests: app.wants(),
            scripts: app.wants(),
            imported: app.wants(),
        });
        register_recovery(app);
        let compactions = Arc::new(BackgroundCompactions::default());
        app.provides(Arc::clone(&compactions));
        register_idle_compaction(app);
        register_background_compaction(app, compactions);
        let limits = Some(Waiting {
            store: app.needs::<talia_store::Store>(),
            settings: app.needs::<dyn SettingsReader>(),
            imported: app.wants(),
        });
        app.command("thread.auto-settle", Arc::new(AutoSettle { limits }));
        app.reactor(Arc::new(settlement.clone()));
        app.provides::<dyn FirstSweep>(Arc::new(settlement.clone()));
        let started = settlement.clone();
        app.on_start(Phase::Background, move |_stopping| {
            let settlement = started.clone();
            async move {
                settlement.start();
                Ok(())
            }
        });
        app.on_stop(move || {
            let settlement = settlement.clone();
            async move {
                settlement.stop().await;
                Ok(())
            }
        });
    }
}

/// Going on by itself when a usage limit resets.
fn register_recovery(app: &mut Registry) {
    let recovery = LimitRecovery::new(RecoveryServices {
        store: app.needs::<talia_store::Store>(),
        env: app.needs::<Env>(),
        reads: app.needs::<dyn Reads>(),
        sink: app.needs::<dyn EventSink>(),
        dispatcher: app.needs::<dyn Dispatcher>(),
        settings: app.needs::<dyn SettingsReader>(),
        imported: app.wants(),
    });
    app.reactor(Arc::new(recovery.clone()));
    let started = recovery.clone();
    app.on_start(Phase::Background, move |_stopping| {
        let recovery = started.clone();
        async move {
            recovery.start();
            Ok(())
        }
    });
    app.on_stop(move || {
        let recovery = recovery.clone();
        async move {
            recovery.stop().await;
            Ok(())
        }
    });
}

/// Compacting idle threads before their prompt cache expires.
fn register_idle_compaction(app: &mut Registry) {
    let idle = IdleCompaction::new(IdleServices {
        env: app.needs::<Env>(),
        reads: app.needs::<dyn Reads>(),
        dispatcher: app.needs::<dyn Dispatcher>(),
        settings: app.needs::<dyn SettingsReader>(),
        tasks: app.wants(),
        compactions: app.wants(),
    });
    app.reactor(Arc::new(idle.clone()));
    let started = idle.clone();
    app.on_start(Phase::Background, move |_stopping| {
        let idle = started.clone();
        async move {
            idle.start();
            Ok(())
        }
    });
    app.on_stop(move || {
        let idle = idle.clone();
        async move {
            idle.stop().await;
            Ok(())
        }
    });
}

/// Compacting a copy of a working session beside it.
fn register_background_compaction(app: &mut Registry, compactions: Arc<BackgroundCompactions>) {
    let background = BackgroundCompaction::new(
        BackgroundServices {
            env: app.needs::<Env>(),
            reads: app.needs::<dyn Reads>(),
            sessions: app.needs::<dyn Sessions>(),
            settings: app.needs::<dyn SettingsReader>(),
        },
        compactions,
    );
    app.reactor(Arc::new(background.clone()));
    let started = background.clone();
    app.on_start(Phase::Background, move |_stopping| {
        let background = started.clone();
        async move {
            background.start();
            Ok(())
        }
    });
    app.on_stop(move || {
        let background = background.clone();
        async move {
            background.stop().await;
            Ok(())
        }
    });
}
