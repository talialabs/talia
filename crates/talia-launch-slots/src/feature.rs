use std::sync::Arc;

use futures_util::stream::BoxStream;
use talia_app::{Feature, Need, Phase, Registry, Want};
use talia_kernel::{DelegateLaunches, Env, ProviderSnapshots, SignInGate};
use talia_prims::Clock;

use crate::service::{Around, Instances, Launches};
use crate::usage::Instance;

/// Provides [`DelegateLaunches`] and runs its dispatcher.
pub struct LaunchSlotsFeature;

#[derive(Clone)]
struct Server {
    env: Need<Env>,
    providers: Want<dyn ProviderSnapshots>,
    sign_ins: Want<dyn SignInGate>,
}

impl Instances for Server {
    fn current(&self) -> Vec<Instance> {
        let Some(providers) = self.providers.get() else {
            return Vec::new();
        };
        let of = |usage| {
            let usage: &talia_kernel::InstanceUsage = usage;
            let sign_ins = self.sign_ins.get();
            let credentials =
                sign_ins.and_then(|gate| gate.credentials(&usage.snapshot.instance_id));
            Instance::of(usage, credentials)
        };
        providers.usage().iter().map(of).collect()
    }

    fn changes(&self) -> BoxStream<'static, ()> {
        match self.providers.get() {
            Some(providers) => providers.changes(),
            None => Box::pin(futures_util::stream::pending()),
        }
    }
}

impl Around for Server {
    fn clock(&self) -> Arc<dyn Clock> {
        Arc::clone(&self.env.get().clock)
    }
    fn instances(&self) -> Arc<dyn Instances> {
        Arc::new(self.clone())
    }
}

impl Feature for LaunchSlotsFeature {
    fn name(&self) -> &'static str {
        "launch-slots"
    }

    fn register(&self, app: &mut Registry) {
        let server = Server {
            env: app.needs::<Env>(),
            providers: app.wants::<dyn ProviderSnapshots>(),
            sign_ins: app.wants::<dyn SignInGate>(),
        };
        let launches = Arc::new(Launches::new(server));
        app.provides::<dyn DelegateLaunches>(launches.clone());
        app.on_start(Phase::Recover, move |stop| {
            let run = launches.run(stop);
            async move {
                tokio::spawn(run);
                Ok(())
            }
        });
    }
}
