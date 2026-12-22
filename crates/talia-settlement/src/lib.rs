//! What the server does by itself for the user: threads that have gone quiet
//! are settled (`orchestration-v2/ThreadSettlementService.ts`).

mod candidate;
mod command;
mod foreground;
mod links;
mod rechecks;
pub mod rules;
mod scripts;
mod service;
mod sweep;

use std::sync::Arc;

pub use candidate::{Candidate, QuietRun, candidates};
pub use command::AutoSettle;
pub use links::{Chain, resolve_chains, visible};
pub use service::{Services, Settlement, closes_a_pull_request};
pub use sweep::{Ports, Sweeper};
use talia_app::{EnvironmentCapabilities, Feature, Phase, Registry};
use talia_kernel::{Dispatcher, Env, EventSink, OrchestrationRegistry, Reads, SettingsReader};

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
        app.command("thread.auto-settle", Arc::new(AutoSettle));
        app.reactor(Arc::new(settlement.clone()));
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
