//! The snapshots of every configured instance and the checks that renew them
//! (upstream's `ProviderRegistry.ts`).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use futures_util::StreamExt;
use futures_util::future::join_all;
use serde_json::Value;
use talia_contracts::ServerProvidersItem;
use talia_kernel::SettingsReader;
use talia_prims::{Clock, collate};
use tokio::sync::watch;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use crate::adapters::Settings;
use crate::claude::{self, ClaudeConfig};
use crate::config::{self, CLAUDE, Instance};
use crate::host::Host;
use crate::{disabled, merge};

/// The order upstream lists drivers in; the others follow by name.
const DRIVER_ORDER: [&str; 7] = [
    "codex",
    CLAUDE,
    "cursor",
    "opencode",
    "antigravity",
    "fx",
    "kiro",
];

struct Slot {
    instance: Instance,
    snapshot: Mutex<Value>,
    /// Held while a check runs, so that requests made meanwhile share it.
    checking: tokio::sync::Mutex<()>,
    checks: AtomicU64,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Writes a snapshot as the contract does, keys in its order.
fn encoded(snapshot: Value) -> Value {
    let item = serde_json::from_value::<ServerProvidersItem>(snapshot.clone());
    match item.and_then(serde_json::to_value) {
        Ok(value) => value,
        Err(error) => {
            tracing::error!(%error, "a provider snapshot does not fit the contract");
            snapshot
        }
    }
}

pub struct Providers {
    host: Host,
    settings: Settings,
    clock: Box<dyn Fn() -> Arc<dyn Clock> + Send + Sync>,
    slots: Mutex<Vec<Arc<Slot>>>,
    /// Counts the changes to the list.
    changes: watch::Sender<u64>,
}

impl Providers {
    /// `clock` is asked each time, as the server's is only there once every
    /// feature has registered.
    pub fn new(
        host: Host,
        settings: Settings,
        clock: impl Fn() -> Arc<dyn Clock> + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            host,
            settings,
            clock: Box::new(clock),
            slots: Mutex::new(Vec::new()),
            changes: watch::Sender::new(0),
        })
    }

    fn now(&self) -> i64 {
        (self.clock)().now_millis()
    }

    /// What an instance shows until it has been checked.
    fn unchecked(&self, instance: &Instance) -> Value {
        let now = self.now();
        encoded(if instance.driver() != CLAUDE {
            disabled::snapshot(&self.host, instance, now)
        } else {
            match ClaudeConfig::read(instance) {
                Ok(config) => claude::pending(&self.host, instance, &config, now),
                Err(problem) => {
                    let id = instance.id.as_str();
                    let reason = format!("Invalid config for instance '{id}': {problem}");
                    disabled::unavailable(instance, &reason, now)
                }
            }
        })
    }

    /// Brings the slots in line with the settings and returns them.
    fn slots(&self) -> Vec<Arc<Slot>> {
        let instances = config::instances(&(self.settings)());
        let mut slots = lock(&self.slots);
        let mut next: Vec<Arc<Slot>> = instances
            .into_iter()
            .map(|instance| {
                if let Some(kept) = slots.iter().find(|slot| slot.instance == instance) {
                    return Arc::clone(kept);
                }
                Arc::new(Slot {
                    snapshot: Mutex::new(self.unchecked(&instance)),
                    instance,
                    checking: tokio::sync::Mutex::new(()),
                    checks: AtomicU64::new(0),
                })
            })
            .collect();
        next.sort_by(|a, b| order(&a.instance, &a.snapshot, &b.instance, &b.snapshot));
        slots.clone_from(&next);
        next
    }

    /// The list as it is now.
    pub fn current(&self) -> Vec<Value> {
        self.slots()
            .iter()
            .map(|slot| lock(&slot.snapshot).clone())
            .collect()
    }

    /// Tells the revision of the list each time it changes.
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }

    fn changed(&self) {
        self.changes.send_modify(|revision| *revision += 1);
    }

    async fn check(&self, slot: &Slot) {
        let seen = slot.checks.load(Ordering::Acquire);
        let _checking = slot.checking.lock().await;
        // A check ran while this one waited: its answer serves both.
        if slot.checks.load(Ordering::Acquire) != seen {
            return;
        }
        let instance = &slot.instance;
        let claude = (instance.driver() == CLAUDE)
            .then(|| ClaudeConfig::read(instance).ok())
            .flatten();
        let next = match claude {
            Some(config) => {
                let now = self.now();
                let checked = encoded(claude::check(&self.host, instance, &config, now).await);
                merge::claude(&lock(&slot.snapshot), checked)
            }
            None => self.unchecked(instance),
        };
        *lock(&slot.snapshot) = next;
        slot.checks.fetch_add(1, Ordering::Release);
        self.changed();
    }

    /// Checks one instance, or all at once, and returns the list. An unknown
    /// instance leaves it as it is.
    pub async fn refresh(&self, instance: Option<&str>) -> Vec<Value> {
        let slots = self.slots();
        let wanted = slots
            .iter()
            .filter(|slot| instance.is_none_or(|id| slot.instance.id.as_str() == id));
        join_all(wanted.map(|slot| self.check(slot))).await;
        self.current()
    }

    /// Checks every instance, then the ones the settings alter, and all of
    /// them again from time to time while a client watches the list.
    pub async fn run(
        self: Arc<Self>,
        reader: Option<Arc<dyn SettingsReader>>,
        stop: CancellationToken,
    ) {
        let mut settings = match reader {
            Some(reader) => reader.changes(),
            None => Box::pin(futures_util::stream::pending()),
        };
        // Dropped with the loop, which ends the checks still running.
        let mut checks = JoinSet::new();
        let providers = Arc::clone(&self);
        checks.spawn(async move {
            providers.refresh(None).await;
        });
        loop {
            let every = (self.settings)().provider_health_refresh_interval;
            let every = Duration::from_millis(every.get().max(0.0) as u64);
            tokio::select! {
                () = stop.cancelled() => break,
                Some(()) = settings.next() => {
                    let providers = Arc::clone(&self);
                    checks.spawn(async move { providers.settings_changed().await });
                }
                () = tokio::time::sleep(every), if !every.is_zero() => {
                    if self.changes.receiver_count() > 0 {
                        let providers = Arc::clone(&self);
                        checks.spawn(async move {
                            providers.refresh(None).await;
                        });
                    }
                }
                Some(_) = checks.join_next() => {}
            }
        }
    }

    /// Checks the instances the settings have added or altered.
    pub async fn settings_changed(&self) {
        let slots = self.slots();
        self.changed();
        // Whoever read the list since the change has made their slots, so what
        // is new is what has not been checked.
        let fresh = slots
            .iter()
            .filter(|slot| slot.checks.load(Ordering::Acquire) == 0);
        join_all(fresh.map(|slot| self.check(slot))).await;
    }
}

fn order(
    a: &Instance,
    a_snapshot: &Mutex<Value>,
    b: &Instance,
    b_snapshot: &Mutex<Value>,
) -> std::cmp::Ordering {
    let rank = |instance: &Instance| {
        DRIVER_ORDER
            .iter()
            .position(|driver| *driver == instance.driver())
            .unwrap_or(DRIVER_ORDER.len())
    };
    let name = |snapshot: &Mutex<Value>| {
        lock(snapshot)["displayName"]
            .as_str()
            .unwrap_or("")
            .to_owned()
    };
    rank(a)
        .cmp(&rank(b))
        .then_with(|| {
            if rank(a) == DRIVER_ORDER.len() {
                collate::locale_compare(a.driver(), b.driver())
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .then_with(|| collate::locale_compare(&name(a_snapshot), &name(b_snapshot)))
        .then_with(|| collate::locale_compare(a.id.as_str(), b.id.as_str()))
}
