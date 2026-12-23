use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use talia_app::{EnvironmentCapabilities, Feature, Phase, Registry, assemble};
use talia_kernel::*;
use talia_model::*;
use talia_provider::{AdapterEvents, OpenSession, SessionRuntime};
use talia_recovery::RecoveryFeature;
use tokio_util::sync::CancellationToken;

use crate::snapshot::cases;
use crate::world::World;

/// Notes how many commits there were when the sessions stopped.
struct Stops(Arc<World>, Mutex<Option<usize>>);

#[async_trait]
impl Sessions for Stops {
    async fn open(&self, _: OpenSession) -> Result<Arc<dyn SessionRuntime>, SessionError> {
        unreachable!()
    }
    async fn get(&self, _: &ProviderSessionId) -> Option<Arc<dyn SessionRuntime>> {
        None
    }
    async fn release(
        &self,
        _: &ProviderSessionId,
        _: ReleaseReason,
        _: Option<String>,
    ) -> Result<(), SessionError> {
        unreachable!()
    }
    async fn detach(
        &self,
        _: &ProviderSessionId,
        _: &ThreadId,
        _: Option<String>,
    ) -> Result<(), SessionError> {
        unreachable!()
    }
    async fn hold_for_turn(&self, _: &ProviderSessionId, _: &ProviderThreadId, _: u64) -> TurnHold {
        TurnHold(None)
    }
    async fn turn_events(
        &self,
        _: &ProviderSessionId,
        _: &[ProviderThreadId],
    ) -> Result<AdapterEvents, SessionError> {
        unreachable!()
    }
    async fn shutdown(&self) {
        *self.1.lock().expect("a lock") = Some(self.0.state().writes.len());
    }
}

/// Nothing is carried on here.
pub struct Silent;

#[async_trait]
impl Dispatcher for Silent {
    async fn dispatch(&self, _: Command, _: DispatchOptions) -> Result<Dispatched, DispatchError> {
        unreachable!()
    }
    async fn lock_thread(&self, _: &ThreadId) -> ThreadGuard {
        unreachable!()
    }
}

struct Fakes(Arc<World>, Arc<Stops>);

impl Feature for Fakes {
    fn name(&self) -> &'static str {
        "fakes"
    }
    fn register(&self, app: &mut Registry) {
        app.provides::<Env>(Arc::new(self.0.env.clone()));
        app.provides::<dyn Reads>(self.0.clone());
        app.provides::<dyn EventSink>(self.0.clone());
        app.provides::<dyn Outbox>(self.0.clone());
        app.provides::<dyn SettingsReader>(self.0.clone());
        app.provides::<dyn Dispatcher>(Arc::new(Silent));
        app.provides::<dyn Sessions>(self.1.clone());
    }
}

#[tokio::test]
async fn recovers_in_its_phase_and_stops_in_order() {
    let (_, case) = {
        let mut cases = cases().into_iter();
        cases
            .find(|(name, _)| name == "orderly-running")
            .expect("the case")
    };
    let world = Arc::new(World::of(&case, &case["shutdown"]["before"]));
    let stops = Arc::new(Stops(world.clone(), Mutex::default()));
    let app = assemble(&[&RecoveryFeature, &Fakes(world.clone(), stops.clone())]).expect("fits");
    let phases: Vec<Phase> = app.start.iter().map(|hook| hook.0).collect();
    assert_eq!(phases, [Phase::Recover]);

    assert_eq!(app.stop.len(), 1);
    (app.stop[0].1)().await.expect("stops");
    // The runs to continue are noted before the sessions stop, the work ends after.
    assert_eq!(*stops.1.lock().expect("a lock"), Some(1));
    let runs = |status| {
        let state = world.state();
        let runs = state.threads.values().flat_map(|records| &records.runs);
        runs.filter(|run| run.status == status).count()
    };
    assert_eq!(runs(RunStatus::Running), 0);
    assert_eq!(runs(RunStatus::Cancelled), 1);

    world.take_writes();
    (app.start[0].2)(CancellationToken::new())
        .await
        .expect("starts");
    assert_eq!(world.take_writes(), []);
}

/// A client offers `continueThreadsAfterServerUpdate` only to a server that
/// says it obeys it.
#[test]
fn the_feature_announces_that_threads_go_on_after_a_restart() {
    let mut app = Registry::new();
    app.add(&RecoveryFeature);
    let announced = &app.slot::<EnvironmentCapabilities>().0;
    assert_eq!(
        announced.get("threadRestartContinuation"),
        Some(&true.into())
    );
}
