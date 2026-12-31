//! What other devices can reach: the direct addresses of the server and the
//! SSH targets of its machine.

pub mod direct;
mod host;
pub mod interfaces;
pub mod machine;
pub mod remote_open;

use std::collections::HashSet;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde_json::Value;
use talia_prims::Clock;
use talia_prims::clock::timeout;
use tokio::sync::{OnceCell, watch};

pub use self::interfaces::Interface;
use self::machine::Machine;

/// How long the config waits for a probe before it answers without it.
const CONFIG_TIMEOUT: Duration = Duration::from_secs(5);
const TARGETS_TTL: Duration = Duration::from_secs(60);
const REFRESH_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Default)]
struct Targets {
    value: Option<Vec<Value>>,
    expires: Duration,
    /// The scan under way; its sender is dropped when it ends.
    running: Option<watch::Receiver<()>>,
}

pub(crate) struct Discovery {
    machine: Arc<dyn Machine>,
    /// Listening on every address without being asked for one: a cloud
    /// machine's private network is then not offered.
    private_network_only: bool,
    cloud: OnceCell<bool>,
    targets: Arc<Mutex<Targets>>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Discovery {
    pub(crate) fn new(machine: Arc<dyn Machine>, private_network_only: bool) -> Self {
        Self {
            machine,
            private_network_only,
            cloud: OnceCell::new(),
            targets: Arc::default(),
        }
    }

    /// Whether a cloud machine's private network is to be left out. Looked up
    /// once.
    pub(crate) async fn on_cloud_vm(&self) -> bool {
        self.private_network_only
            && *self
                .cloud
                .get_or_init(|| async {
                    let cloud = self.machine.in_a_cloud().await;
                    tracing::info!(cloud, "looked for a cloud machine's metadata service");
                    cloud
                })
                .await
    }

    /// The direct addresses of a server that listens on `host` and `port`.
    pub(crate) async fn endpoints(
        &self,
        clock: &dyn Clock,
        host: Option<String>,
        port: u16,
    ) -> Vec<Value> {
        let found = self.look(clock, host, port).await;
        found.unwrap_or_default()
    }

    /// The same. None: the machine did not say in time.
    async fn look(&self, clock: &dyn Clock, host: Option<String>, port: u16) -> Option<Vec<Value>> {
        let on_cloud_vm = self.on_cloud_vm().await;
        let machine = self.machine.clone();
        let found = tokio::task::spawn_blocking(move || {
            let interfaces = machine.interfaces();
            let linux = machine.linux();
            let isolated = if linux && host.as_deref().is_some_and(host::is_wildcard) {
                let names: Vec<&str> = interfaces.iter().map(|i| i.name.as_str()).collect();
                direct::isolated_bridges(machine.sysfs_net(), &names)
            } else {
                HashSet::new()
            };
            direct::bound_endpoints(&direct::Bound {
                host: host.as_deref(),
                port,
                linux,
                interfaces: &interfaces,
                on_cloud_vm,
                isolated_bridges: &isolated,
            })
        });
        let found = timeout(clock, CONFIG_TIMEOUT, found).await;
        found.and_then(Result::ok)
    }

    /// Starts a scan unless one is under way, and hands out its end.
    fn scan(&self, targets: &mut Targets, clock: &Arc<dyn Clock>) -> watch::Receiver<()> {
        if let Some(running) = &targets.running {
            return running.clone();
        }
        let (done, running) = watch::channel(());
        targets.running = Some(running.clone());
        let (machine, state, clock) = (self.machine.clone(), self.targets.clone(), clock.clone());
        // Only a refresh is bounded: the probes of the first scan bound it.
        let refresh = targets.value.is_some();
        tokio::spawn(async move {
            let scan = remote_open::discover(machine.as_ref());
            let found = if refresh {
                timeout(clock.as_ref(), REFRESH_TIMEOUT, scan).await
            } else {
                Some(scan.await)
            };
            let mut targets = lock(&state);
            targets.running = None;
            if let Some(found) = found {
                targets.value = Some(found);
                targets.expires = clock.monotonic() + TARGETS_TTL;
            }
            drop(done);
        });
        running
    }

    /// What is known now, without waiting; an old value is refreshed behind it.
    pub(crate) fn known_targets(&self, clock: &Arc<dyn Clock>) -> Option<Vec<Value>> {
        let mut targets = lock(&self.targets);
        if targets.value.is_none() || targets.expires <= clock.monotonic() {
            self.scan(&mut targets, clock);
        }
        targets.value.clone()
    }

    /// An old value answers while it is refreshed; only the first scan is
    /// waited for, and not for longer than the config waits.
    pub(crate) async fn targets(&self, clock: &Arc<dyn Clock>) -> Vec<Value> {
        match self.known_targets(clock) {
            Some(known) => known,
            None => timeout(clock.as_ref(), CONFIG_TIMEOUT, self.settled_targets(clock))
                .await
                .unwrap_or_default(),
        }
    }

    /// Waits for the scan an old value asks for.
    pub(crate) async fn settled_targets(&self, clock: &Arc<dyn Clock>) -> Vec<Value> {
        let running = {
            let mut targets = lock(&self.targets);
            match &targets.value {
                Some(value) if targets.expires > clock.monotonic() => return value.clone(),
                _ => self.scan(&mut targets, clock),
            }
        };
        let mut running = running;
        // Nothing is sent: it ends when the sender is dropped.
        let _ = running.changed().await;
        lock(&self.targets).value.clone().unwrap_or_default()
    }
}

/// The local networks and the tailnet this machine is in, for a server that listens on this machine
/// alone and opens its port there beside that (`PrivateNetworkListener` in upstream's `server.ts`,
/// newer than the pin).
pub struct HomeNetwork(Discovery);

impl HomeNetwork {
    #[must_use]
    pub fn new(machine: Arc<dyn Machine>) -> Self {
        // A cloud machine's private network is left out: its neighbours are strangers.
        Self(Discovery::new(machine, true))
    }

    /// Its addresses there now, as `directEndpoints` has them, for a listener on `port`. None: it
    /// is not known now.
    pub async fn endpoints(&self, clock: &dyn Clock, port: u16) -> Option<Vec<Value>> {
        let everywhere = Some("0.0.0.0".to_owned());
        self.0.look(clock, everywhere, port).await
    }
}
