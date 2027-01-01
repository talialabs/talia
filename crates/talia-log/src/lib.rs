//! The event log of the orchestration: every write is one transaction that
//! appends events and updates the read tables, and its events are published
//! after the commit, in commit order.

mod delegates;
mod error;
mod events;
mod fold;
mod guards;
mod log_runs;
mod maintain;
mod outbox;
mod prune;
mod publish;
mod purge;
mod receipts;
mod rewrite;
mod runs;
mod sink;
mod steps;
mod subscribe;

use std::sync::Arc;

use talia_app::{EnvironmentCapabilities, Feature, Need, Phase, Registry, Want};
use talia_kernel::{
    DeletedContent, Env, EventSink, LogRuns, OrchestrationRegistry as _, Outbox, SettingsReader,
};
use talia_model::Timestamp;
use talia_store::Store;

pub use fold::{FoldError, ReadTables, Tables};
pub use prune::{PruneError, Pruned};
pub use purge::PurgeError;
pub use steps::Steps;

use events::Prompts;
use outbox::{Cancellations, Lanes, Settled};
use publish::Publisher;

struct Shared {
    store: Need<Store>,
    env: Need<Env>,
    tables: Arc<dyn ReadTables>,
    settings: Want<dyn SettingsReader>,
    prompts: Prompts,
    publisher: Publisher,
    lanes: Lanes,
    cancellations: Cancellations,
    settled: Settled,
    counted_runs: runs::Counted,
}

impl Shared {
    fn now(&self) -> Timestamp {
        self.env.get().now()
    }
}

/// The log of one database. Clones share it.
#[derive(Clone)]
pub struct Log(Arc<Shared>);

impl Log {
    pub fn new(store: Store, env: Env) -> Self {
        Self::with_tables(store, env, Arc::new(Tables))
    }

    /// With other read tables than [`Tables`].
    pub fn with_tables(store: Store, env: Env, tables: Arc<dyn ReadTables>) -> Self {
        Self::from_needs(
            Need::ready(Arc::new(store)),
            Need::ready(Arc::new(env)),
            tables,
            Want::absent(),
        )
    }

    /// With settings, which only the deletion of old tool calls asks.
    pub fn with_settings(store: Store, env: Env, settings: Arc<dyn SettingsReader>) -> Self {
        Self::from_needs(
            Need::ready(Arc::new(store)),
            Need::ready(Arc::new(env)),
            Arc::new(Tables),
            Want::ready(settings),
        )
    }

    fn from_needs(
        store: Need<Store>,
        env: Need<Env>,
        tables: Arc<dyn ReadTables>,
        settings: Want<dyn SettingsReader>,
    ) -> Self {
        Self(Arc::new(Shared {
            store,
            env,
            tables,
            settings,
            prompts: Prompts::default(),
            publisher: Publisher::default(),
            lanes: Lanes::default(),
            cancellations: Cancellations::default(),
            settled: Settled::default(),
            counted_runs: runs::Counted::default(),
        }))
    }

    /// The effects whose cancellation token is held: those claimed and not yet
    /// over.
    #[must_use]
    pub fn armed_cancellations(&self) -> usize {
        self.0.cancellations.count()
    }

    fn store(&self) -> &Store {
        self.0.store.get()
    }

    fn publisher(&self) -> &Publisher {
        &self.0.publisher
    }
}

/// Provides the log as [`EventSink`] and [`Outbox`], and its [`LogRuns`]. Needs the [`Store`] and
/// the [`Env`].
pub struct LogFeature;

impl Feature for LogFeature {
    fn name(&self) -> &'static str {
        "log"
    }

    fn register(&self, app: &mut Registry) {
        let store = app.needs::<Store>();
        let env = app.needs::<Env>();
        let settings = app.wants::<dyn SettingsReader>();
        let log = Log::from_needs(store, env, Arc::new(Tables), settings);
        // The setting that `steps.rs` honours.
        app.slot::<EnvironmentCapabilities>()
            .announce(&["deleteOldToolCalls"]);
        app.provides::<dyn EventSink>(Arc::new(log.clone()));
        app.provides::<dyn Outbox>(Arc::new(log.clone()));
        app.provides::<dyn DeletedContent>(Arc::new(log.clone()));
        // The log alone removes what it wrote.
        app.effect("thread-content.purge", Arc::new(purge::Purge(log.clone())));
        let runs = Arc::new(LogRuns::default());
        app.provides::<LogRuns>(Arc::clone(&runs));
        let begins = log.clone();
        app.on_start(Phase::Configure, move |_| {
            let (log, runs) = (begins.clone(), Arc::clone(&runs));
            async move {
                // Without it each client goes by its number alone, as before (`LogRuns::holds`).
                if let Err(error) = log_runs::begin(&log, &runs).await {
                    tracing::warn!(%error, "this run of the server could not be written down");
                }
                Ok(())
            }
        });
        app.on_start(Phase::Background, move |stop| {
            let log = log.clone();
            tokio::spawn(async move { log.maintain(stop).await });
            async { Ok(()) }
        });
    }
}
