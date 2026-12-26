use std::sync::{Arc, OnceLock};

use talia_app::{EnvironmentCapabilities, Feature, Phase, Registry, ServerOptions};
use talia_auth::{SessionCheck, SessionOwners};
use talia_connect::PushSignatures;
use talia_kernel::{Cause, Env, EventFilter, OrchestrationRegistry as _, Reactor, ThreadShells};
use talia_model::StoredEvent;
use talia_prims::{Random, SystemRandom};
use talia_store::Store;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use crate::book::Book;
use crate::desk::Desk;
use crate::push::Pushes;
use crate::routes::{self, Door};
use crate::services::PushServices;
use crate::signer::Signer;
use crate::watch::Watch;

/// Calls the phones that a page turned notices on for.
pub struct NoticesFeature {
    random: Arc<dyn Random>,
    services: PushServices,
    /// The worker, and each notice until it was taken or given up.
    tasks: TaskTracker,
}

impl Default for NoticesFeature {
    fn default() -> Self {
        Self {
            random: Arc::new(SystemRandom),
            services: PushServices::default(),
            tasks: TaskTracker::new(),
        }
    }
}

impl NoticesFeature {
    /// For tests: a stand-in for the push services, and chance that repeats.
    #[must_use]
    pub fn new(random: Arc<dyn Random>, services: PushServices) -> Self {
        Self {
            random,
            services,
            tasks: TaskTracker::new(),
        }
    }

    /// For tests, which see by it when nothing goes on any more.
    #[must_use]
    pub fn tasks(&self) -> TaskTracker {
        self.tasks.clone()
    }
}

/// What the routes and the events work with, once the server has started.
#[derive(Clone, Default)]
pub(crate) struct Shared(Arc<OnceLock<Arc<Watch>>>);

impl Shared {
    pub(crate) fn get(&self) -> Option<Arc<Desk>> {
        self.0.get().map(|watch| Arc::clone(&watch.desk))
    }
}

/// What happens before the start is found by the first look.
#[async_trait::async_trait]
impl Reactor for Shared {
    fn name(&self) -> &'static str {
        "phone-notices"
    }

    fn filter(&self) -> EventFilter {
        EventFilter::WithTurnItems
    }

    fn wants(&self, event: &StoredEvent) -> bool {
        self.0.get().is_some_and(|watch| watch.wants(event))
    }

    async fn handle(&self, event: &StoredEvent) -> Result<(), Cause> {
        if let Some(watch) = self.0.get() {
            watch.hears(event);
        }
        Ok(())
    }
}

impl Feature for NoticesFeature {
    fn name(&self) -> &'static str {
        "notices"
    }

    fn register(&self, app: &mut Registry) {
        app.slot::<EnvironmentCapabilities>()
            .announce(&["phoneNotices"]);
        let shared = Shared::default();
        let owners = app.needs::<dyn SessionOwners>();
        let door = Door {
            auth: app.needs::<dyn SessionCheck>(),
            owners: owners.clone(),
            shared: shared.clone(),
        };
        routes::register(app, &door);
        app.reactor(Arc::new(shared.clone()));

        let options = app.needs::<ServerOptions>();
        let env = app.needs::<Env>();
        let signatures = app.needs::<dyn PushSignatures>();
        let shells = app.wants::<dyn ThreadShells>();
        let store = app.needs::<Store>();
        let (random, services) = (Arc::clone(&self.random), self.services.clone());
        let (sending, stopping) = (self.tasks.clone(), CancellationToken::new());
        let (tasks, stop) = (sending.clone(), stopping.clone());
        app.on_start(Phase::Background, move |_| {
            let clock = Arc::clone(&env.get().clock);
            let state_dir = options.get().state_dir.clone();
            let (random, services) = (Arc::clone(&random), services.clone());
            let (owners, signatures) = (Arc::clone(owners.get()), Arc::clone(signatures.get()));
            let (shells, store) = (shells.clone(), store.clone());
            let (sending, stopping) = (sending.clone(), stopping.clone());
            let shared = shared.clone();
            async move {
                let book = Book::open(&state_dir).await;
                // Without it the server is as good as ever, but calls nobody.
                let pushes = Pushes::new(Arc::clone(&clock));
                let pushes = pushes.inspect_err(|error| {
                    tracing::error!(%error, "no notices on phones");
                });
                let desk = Desk {
                    book: Arc::new(book),
                    services,
                    random,
                    signer: Signer::new(signatures, Arc::clone(&clock)),
                    clock,
                    owners,
                    pushes: pushes.ok(),
                    looking: Default::default(),
                    tested: Default::default(),
                    newest: Default::default(),
                    sending: sending.clone(),
                    stopping: stopping.clone(),
                    begun: Default::default(),
                };
                let watch = Arc::new(Watch::new(Arc::new(desk), shells, store));
                let worker = Arc::clone(&watch);
                let _ = shared.0.set(watch);
                sending.spawn(async move { stopping.run_until_cancelled(worker.work()).await });
                Ok(())
            }
        });
        app.on_stop(move || {
            stop.cancel();
            tasks.close();
            let tasks = tasks.clone();
            async move {
                tasks.wait().await;
                Ok(())
            }
        });
    }
}
