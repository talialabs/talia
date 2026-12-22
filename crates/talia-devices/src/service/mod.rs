//! The state of all devices and what changes it (`DeviceService.ts`): the hosts
//! list their devices, clients open and close them per thread, and every change
//! is one snapshot to whoever watches.

pub mod agent;
pub mod operations;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use async_trait::async_trait;
use futures_util::stream::{self, StreamExt as _};
use serde_json::{Value, json};
use talia_prims::{Clock, DateTimeUtc};
use tokio::sync::mpsc;

use crate::env::HostEnv;
use crate::error::{DeviceError, OperationReason, defect};
use crate::host::{
    AgentBinding, DeviceHost, HostError, Listing, OnPhase, Phase, Ready, node_unavailable,
};
use crate::model::{
    Device, HostKind, HostStatus, HostStatuses, LOCAL_HOST_ID, Platform, Session, State, Status,
};
use crate::settings::{Flags, Settings};
use crate::toolchain::{self, Tool};

pub const HUB_BASE_PATH: &str = "/api/device-hub";

/// A host that is ready, with its id.
#[derive(Clone)]
pub struct ReadyHost {
    pub host_id: String,
    pub ready: Ready,
}

/// Where the newer agent-device launchers live (`AgentDeviceLaunchers`).
#[async_trait]
pub trait Launchers: Send + Sync {
    /// Writes what `--config` names for a host's daemon, or for the daemon of
    /// one of its devices, and returns its path.
    async fn configure(
        &self,
        host_id: &str,
        device_id: Option<&str>,
        daemon: &AgentBinding,
    ) -> Result<String, DeviceError>;
    async fn bind(&self, session: &str, target_args: &[String]) -> Result<String, DeviceError>;
    /// Removes every launcher whose session is not in `live`.
    async fn prune(&self, live: &HashSet<String>);
    /// Ends the agent-device session behind a launcher.
    async fn release(&self, launcher: &str);
}

/// Installs a tool of this machine.
#[async_trait]
pub trait ToolInstaller: Send + Sync {
    async fn install(&self, tool: Tool) -> Result<(), DeviceError>;
}

/// Installs with this server's `npm` into its own folder.
pub struct LocalInstaller {
    pub env: HostEnv,
    pub base_dir: std::path::PathBuf,
}

#[async_trait]
impl ToolInstaller for LocalInstaller {
    async fn install(&self, tool: Tool) -> Result<(), DeviceError> {
        toolchain::ensure(&self.env, &self.base_dir, tool)
            .await
            .map(|_| ())
            .map_err(|error| DeviceError::Operation {
                operation: "update device tool".to_owned(),
                reason: if error.npm_not_found {
                    OperationReason::PackageManagerMissing
                } else {
                    OperationReason::CommandFailed
                },
                // npm's stderr can carry registry credentials.
                exit_code: error.exit_code,
                cause: defect("DeviceToolchainInstallError", &error.message()),
            })
    }
}

pub struct Deps {
    pub settings: Arc<dyn Settings>,
    pub clock: Arc<dyn Clock>,
    pub hosts: Vec<Arc<dyn DeviceHost>>,
    pub installer: Option<Arc<dyn ToolInstaller>>,
    pub launchers: Option<Arc<dyn Launchers>>,
}

#[derive(Clone, Debug)]
#[allow(dead_code, reason = "the agents' tools tell why a listing failed")]
struct ListingFailure {
    detail: String,
    android_incomplete: bool,
}

/// The bookkeeping of the listings, which decides which one a client may see.
#[derive(Default)]
struct Book {
    /// The cause of an incomplete listing, restored once a host is ready.
    discovery_details: HashMap<String, String>,
    /// The last failed or incomplete listing per host, apart from readiness.
    failed_listings: HashMap<String, ListingFailure>,
    listing_revisions: HashMap<String, u64>,
    listing_starts: u64,
    published_listing_starts: HashMap<String, u64>,
}

struct Store {
    state: State,
    watchers: Vec<mpsc::UnboundedSender<Value>>,
}

#[derive(Default)]
pub(crate) struct Bound {
    /// Launchers bound since startup, by agent-device session.
    pub(crate) launchers: HashMap<String, String>,
    /// Launchers on a session the host leases to every thread; the host ends it.
    pub(crate) host_sessions: HashSet<String>,
}

pub struct DeviceService {
    /// Itself, for work that must finish when its caller is dropped.
    me: Weak<Self>,
    settings: Arc<dyn Settings>,
    clock: Arc<dyn Clock>,
    installer: Option<Arc<dyn ToolInstaller>>,
    launchers: Option<Arc<dyn Launchers>>,
    hosts: Mutex<Vec<Arc<dyn DeviceHost>>>,
    store: Mutex<Store>,
    book: Mutex<Book>,
    /// Upstream's `lifecycleLock`: opening, closing and settings.
    lifecycle: tokio::sync::Mutex<()>,
    applied: Mutex<Flags>,
    bound: tokio::sync::Mutex<Bound>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The sessions opened by an id, by the booted device's id or by the id they
/// were first opened with.
pub(crate) fn sessions_opened_by(sessions: &[Arc<Session>], device_id: &str) -> Vec<Arc<Session>> {
    let exact: Vec<_> = sessions
        .iter()
        .filter(|session| session.device_id == device_id)
        .cloned()
        .collect();
    if !exact.is_empty() {
        return exact;
    }
    let aliased: Vec<_> = sessions
        .iter()
        .filter(|session| session.opened_as.as_deref() == Some(device_id))
        .cloned()
        .collect();
    aliased
        .iter()
        .filter(|session| {
            aliased.iter().all(|other| {
                other.host_id != session.host_id || other.device_id == session.device_id
            })
        })
        .cloned()
        .collect()
}

impl DeviceService {
    pub async fn new(deps: Deps) -> Arc<Self> {
        let flags = deps.settings.flags();
        let mut summaries = Vec::new();
        for host in &deps.hosts {
            summaries.push(host.summary().await);
        }
        let state = State {
            supports_tool_update: deps.installer.is_some(),
            host_status: if flags.enabled {
                Status::Idle
            } else {
                Status::Disabled
            },
            host_status_detail: None,
            host_statuses: HostStatuses::default(),
            devices: Vec::new(),
            sessions: Vec::new(),
            booting_devices: None,
            onboarding_completed: flags.onboarding_completed,
            agent_access_enabled: flags.agent_access_enabled,
            hub_base_path: HUB_BASE_PATH,
            revision: 0,
            hosts: summaries,
        };
        let service = Arc::new_cyclic(|me| Self {
            me: me.clone(),
            settings: deps.settings,
            clock: deps.clock,
            installer: deps.installer,
            launchers: deps.launchers,
            hosts: Mutex::new(deps.hosts),
            store: Mutex::new(Store {
                state,
                watchers: Vec::new(),
            }),
            book: Mutex::new(Book::default()),
            lifecycle: tokio::sync::Mutex::new(()),
            applied: Mutex::new(flags),
            bound: tokio::sync::Mutex::new(Bound::default()),
        });
        // Sessions live in memory, so this removes what a previous run left.
        service.prune_launchers().await;
        service
    }

    fn now(&self) -> String {
        DateTimeUtc::now(self.clock.as_ref()).format_iso()
    }

    /// The state now.
    pub fn state(&self) -> State {
        lock(&self.store).state.clone()
    }

    /// The state now and every later one.
    pub fn subscribe(&self) -> (Value, mpsc::UnboundedReceiver<Value>) {
        let mut store = lock(&self.store);
        let (sender, receiver) = mpsc::unbounded_channel();
        store.watchers.push(sender);
        (store.state.wire(), receiver)
    }

    /// Changes the state, telling the watchers. True when sessions ended.
    fn change(&self, update: impl FnOnce(&mut State)) -> (State, bool) {
        let mut store = lock(&self.store);
        let mut next = store.state.clone();
        update(&mut next);
        next.revision += 1;
        let retired = store
            .state
            .sessions
            .iter()
            .any(|session| !next.sessions.iter().any(|kept| Arc::ptr_eq(kept, session)));
        store.watchers.retain(|watcher| !watcher.is_closed());
        if !store.watchers.is_empty() {
            let wire = next.wire();
            for watcher in &store.watchers {
                let _ = watcher.send(wire.clone());
            }
        }
        store.state = next.clone();
        (next, retired)
    }

    /// [`change`](Self::change), pruning the launchers of ended sessions.
    pub(crate) async fn publish(&self, update: impl FnOnce(&mut State)) -> State {
        let (state, retired) = self.change(update);
        if retired && let Some(service) = self.me.upgrade() {
            // A task of its own: a call that is cancelled must not leave a
            // launcher behind with its session unreleased.
            let pruned = tokio::spawn(async move { service.prune_launchers().await });
            if let Err(error) = pruned.await {
                tracing::warn!(%error, "could not prune the agent-device launchers");
            }
        }
        state
    }

    /// A retired session's agent-device session ends before its launcher goes,
    /// and a reopen of the same device waits for the lock.
    async fn prune_launchers(&self) {
        let Some(launchers) = self.launchers.clone() else {
            return;
        };
        let mut bound = self.bound.lock().await;
        let live: HashSet<String> = self
            .state()
            .sessions
            .iter()
            .map(|s| crate::agent_target::session_name(&s.thread_id, &s.host_id, &s.device_id))
            .collect();
        let retired: Vec<(String, String)> = bound
            .launchers
            .iter()
            .filter(|(session, _)| !live.contains(*session))
            .map(|(session, launcher)| (session.clone(), launcher.clone()))
            .collect();
        for (session, _) in &retired {
            bound.launchers.remove(session);
        }
        let ending: Vec<String> = retired
            .into_iter()
            .filter(|(session, _)| !bound.host_sessions.remove(session))
            .map(|(_, launcher)| launcher)
            .collect();
        futures_util::future::join_all(ending.iter().map(|launcher| launchers.release(launcher)))
            .await;
        launchers.prune(&live).await;
    }

    fn hosts(&self) -> Vec<Arc<dyn DeviceHost>> {
        lock(&self.hosts).clone()
    }

    fn host(&self, id: &str) -> Option<Arc<dyn DeviceHost>> {
        lock(&self.hosts)
            .iter()
            .find(|host| host.id() == id)
            .cloned()
    }

    /// Whether `host` is still the host of its id.
    fn still_current(&self, host: &Arc<dyn DeviceHost>) -> bool {
        self.host(host.id())
            .is_some_and(|current| Arc::ptr_eq(&current, host))
    }

    pub(crate) fn resolve_host(
        &self,
        host_id: Option<&str>,
    ) -> Result<Arc<dyn DeviceHost>, DeviceError> {
        let id = host_id.unwrap_or(LOCAL_HOST_ID);
        self.host(id)
            .ok_or_else(|| DeviceError::unavailable(id, "Unknown host."))
    }

    async fn summaries(&self) -> Vec<crate::model::HostSummary> {
        let mut summaries = Vec::new();
        for host in self.hosts() {
            summaries.push(host.summary().await);
        }
        summaries
    }

    async fn record_listing_failure(
        &self,
        host: &Arc<dyn DeviceHost>,
        detail: &str,
        started_at: u64,
    ) {
        let _lifecycle = self.lifecycle.lock().await;
        let mut book = lock(&self.book);
        if self.settings.flags().enabled
            && self.still_current(host)
            && book.listing_revisions.get(host.id()).copied().unwrap_or(0) == started_at
        {
            book.failed_listings.insert(
                host.id().to_owned(),
                ListingFailure {
                    detail: detail.to_owned(),
                    android_incomplete: true,
                },
            );
        }
    }

    /// Writes a host's status, keeping what its last listing found.
    pub(crate) fn set_host_status(&self, host_id: &str, mut status: HostStatus) {
        if self.host(host_id).is_none() {
            return;
        }
        let discovery = lock(&self.book).discovery_details.get(host_id).cloned();
        // Without a session change nothing is retired.
        let _ = self.change(|state| {
            let previous = state.host_statuses.get(host_id).cloned();
            let computed = status.detail.clone().flatten().or_else(|| {
                let incomplete = previous.as_ref().is_some_and(|previous| {
                    previous.incomplete_platforms.is_some()
                        || previous.android_discovery_incomplete == Some(true)
                });
                (status.status == Status::Ready && incomplete)
                    .then(|| discovery.clone())
                    .flatten()
            });
            if host_id == LOCAL_HOST_ID {
                state.host_status = status.status;
                state.host_status_detail = Some(computed.clone());
            }
            if let Some(previous) = previous {
                if previous.android_discovery_incomplete == Some(true)
                    && status.android_discovery_incomplete.is_none()
                {
                    status.android_discovery_incomplete = Some(true);
                }
                if status.incomplete_platforms.is_none() {
                    status.incomplete_platforms = previous.incomplete_platforms;
                }
            }
            if let Some(detail) = computed.filter(|detail| !detail.is_empty()) {
                status.detail = Some(Some(detail));
            }
            state.host_statuses.set(host_id, status);
        });
    }

    fn on_phase(self: &Arc<Self>, host_id: &str) -> OnPhase {
        let service = Arc::downgrade(self);
        let host_id = host_id.to_owned();
        Arc::new(move |phase, detail| {
            if let Some(service) = service.upgrade() {
                service.set_host_status(
                    &host_id,
                    HostStatus {
                        status: match phase {
                            Phase::Installing => Status::Installing,
                            Phase::Starting => Status::Starting,
                        },
                        detail: Some(detail),
                        android_discovery_incomplete: None,
                        incomplete_platforms: None,
                    },
                );
            }
        })
    }

    fn status(status: Status, detail: Option<Option<String>>) -> HostStatus {
        HostStatus {
            status,
            detail,
            android_discovery_incomplete: None,
            incomplete_platforms: None,
        }
    }

    fn host_failed(&self, host: &Arc<dyn DeviceHost>, error: &HostError) -> DeviceError {
        self.set_host_status(
            host.id(),
            Self::status(Status::Failed, Some(Some(error.detail()))),
        );
        let reason = match error {
            HostError::NodeUnavailable => node_unavailable("Local device support"),
            HostError::Timeout { timeout_ms, .. } => {
                format!("Agent tools did not start within {timeout_ms} ms.")
            }
            HostError::AgentStart { .. } => error.message(),
            HostError::Step {
                step, actionable, ..
            } => actionable
                .clone()
                .unwrap_or_else(|| format!("Device support failed during {step}.")),
        };
        DeviceError::HostUnavailable {
            host_id: host.id().to_owned(),
            host_label: Some(host.label().to_owned()),
            reason,
            cause: Some(error.as_defect()),
        }
    }

    fn changed_host(host: &Arc<dyn DeviceHost>) -> DeviceError {
        DeviceError::labelled(
            host.id(),
            host.label(),
            "Host configuration changed. Retry the operation.",
        )
    }

    /// Gets a host's hub running, installing what it needs.
    pub async fn readiness(
        self: &Arc<Self>,
        host_id: Option<&str>,
    ) -> Result<ReadyHost, DeviceError> {
        let _lifecycle = self.lifecycle.lock().await;
        let host = self.resolve_host(host_id)?;
        if !self.apply_settings().await.enabled {
            return Err(DeviceError::labelled(
                host.id(),
                host.label(),
                "Device support is off. Enable it in the Device panel before installing or starting device tools.",
            ));
        }
        let ready = host
            .ensure_ready(self.on_phase(host.id()))
            .await
            .map_err(|error| self.host_failed(&host, &error))?;
        if !self.still_current(&host) {
            return Err(Self::changed_host(&host));
        }
        let status = self.state().host_statuses.get(host.id()).map(|s| s.status);
        if status != Some(Status::Ready) {
            self.set_host_status(host.id(), Self::status(Status::Ready, None));
        }
        Ok(ReadyHost {
            host_id: host.id().to_owned(),
            ready,
        })
    }

    async fn supports_devices(host: &Arc<dyn DeviceHost>) -> bool {
        let summary = host.summary().await;
        summary.kind != HostKind::Local
            || summary.platforms.iter().any(|platform| platform.available)
    }

    /// `None` when devices are off or this machine cannot run any.
    pub async fn readiness_if_supported(
        self: &Arc<Self>,
        host_id: Option<&str>,
    ) -> Result<Option<ReadyHost>, DeviceError> {
        if !self.settings.flags().enabled {
            return Ok(None);
        }
        let host = self.resolve_host(host_id)?;
        if !Self::supports_devices(&host).await {
            return Ok(None);
        }
        self.readiness(Some(host.id())).await.map(Some)
    }

    /// As [`readiness_if_supported`](Self::readiness_if_supported), with the
    /// agent daemon; `None` too when agents have no access.
    pub async fn agent_readiness_if_supported(
        self: &Arc<Self>,
        host_id: Option<&str>,
    ) -> Result<Option<(ReadyHost, Option<crate::host::AgentEndpoint>)>, DeviceError> {
        let _lifecycle = self.lifecycle.lock().await;
        let flags = self.apply_settings().await;
        if !flags.enabled || !flags.agent_access_enabled {
            return Ok(None);
        }
        let host = self.resolve_host(host_id)?;
        if !Self::supports_devices(&host).await {
            return Ok(None);
        }
        let ready = host
            .ensure_agent_ready(self.on_phase(host.id()))
            .await
            .map_err(|error| self.host_failed(&host, &error))?;
        let summaries = self.summaries().await;
        self.publish(|state| state.hosts = summaries).await;
        self.set_host_status(host.id(), Self::status(Status::Ready, None));
        Ok(Some((
            ReadyHost {
                host_id: host.id().to_owned(),
                ready: ready.ready,
            },
            ready.agent,
        )))
    }

    pub async fn current_readiness(&self, host_id: Option<&str>) -> Option<ReadyHost> {
        let host = self.resolve_host(host_id).ok()?;
        let ready = host.current().await?;
        Some(ReadyHost {
            host_id: host.id().to_owned(),
            ready,
        })
    }

    /// The hub of a ready host, if it has not exited meanwhile.
    pub(crate) async fn live_hub(&self, host_id: Option<&str>) -> Option<ReadyHost> {
        let ready = self.current_readiness(host_id).await?;
        let host = self.host(&ready.host_id)?;
        host.hub_running().then_some(ready)
    }

    /// Lists a ready host's devices and publishes them.
    pub(crate) async fn refresh(&self, ready: &ReadyHost) -> Result<State, DeviceError> {
        let host = self.host(&ready.host_id);
        // A session opened while the listing ran is on a device it could not
        // have seen; only earlier sessions can be pruned by it.
        let before = self.state().sessions;
        let (started_at, listing_start) = {
            let mut book = lock(&self.book);
            let started_at = book
                .listing_revisions
                .get(&ready.host_id)
                .copied()
                .unwrap_or(0);
            book.listing_starts += 1;
            (started_at, book.listing_starts)
        };
        let listing = match ready.ready.devices.list().await {
            Ok(listing) => listing,
            Err(error) => {
                if let Some(host) = &host {
                    self.record_listing_failure(host, &error.message(), started_at)
                        .await;
                }
                return Err(error);
            }
        };
        let summaries = self.summaries().await;
        let _lifecycle = self.lifecycle.lock().await;
        let Some(host) = host.filter(|host| self.still_current(host)) else {
            return Ok(self.state());
        };
        if !self.settings.flags().enabled {
            return Ok(self.state());
        }
        let Listing {
            devices,
            detail,
            android_discovery_incomplete,
            incomplete_platforms,
        } = listing;
        {
            let id = host.id().to_owned();
            let mut book = lock(&self.book);
            if listing_start < book.published_listing_starts.get(&id).copied().unwrap_or(0) {
                drop(book);
                return Ok(self.state());
            }
            book.published_listing_starts
                .insert(id.clone(), listing_start);
            *book.listing_revisions.entry(id.clone()).or_insert(0) += 1;
            if !incomplete_platforms.is_empty() || android_discovery_incomplete {
                book.failed_listings.insert(
                    id.clone(),
                    ListingFailure {
                        detail: detail
                            .clone()
                            .unwrap_or_else(|| "Device listing was incomplete.".to_owned()),
                        android_incomplete: incomplete_platforms.contains(&Platform::Android)
                            || android_discovery_incomplete,
                    },
                );
                match &detail {
                    Some(detail) => book.discovery_details.insert(id, detail.clone()),
                    None => book.discovery_details.remove(&id),
                };
            } else {
                book.failed_listings.remove(&id);
                book.discovery_details.remove(&id);
            }
        }
        let ends = ready.ready.devices.ends_devices();
        let host_id = ready.host_id.clone();
        Ok(self
            .publish(|state| {
                state.hosts = summaries;
                if host_id == LOCAL_HOST_ID {
                    state.host_status_detail = Some(detail.clone());
                }
                state.devices.retain(|device| {
                    device.host_id != host_id || incomplete_platforms.contains(&device.platform)
                });
                state.devices.extend(
                    devices
                        .iter()
                        .filter(|device| !incomplete_platforms.contains(&device.platform))
                        .map(|device| Device {
                            host_id: host_id.clone(),
                            id: device.id.clone(),
                            platform: device.platform,
                            name: device.name.clone(),
                            version: device.version.clone(),
                            booted: device.booted,
                            physical: device.physical,
                        }),
                );
                // A host that ends devices itself leaves sessions on devices it
                // no longer lists with nothing to stream.
                if ends {
                    state.sessions.retain(|session| {
                        session.host_id != host_id
                            || !before.iter().any(|old| Arc::ptr_eq(old, session))
                            || devices.iter().any(|device| device.id == session.device_id)
                    });
                }
                state.host_statuses.set(
                    &host_id,
                    HostStatus {
                        status: Status::Ready,
                        detail: detail.filter(|d| !d.is_empty()).map(Some),
                        android_discovery_incomplete: android_discovery_incomplete.then_some(true),
                        incomplete_platforms: (!incomplete_platforms.is_empty())
                            .then(|| incomplete_platforms.clone()),
                    },
                );
            })
            .await)
    }

    /// Reads the switches again and applies what changed. Call with the
    /// lifecycle lock held.
    async fn apply_settings(&self) -> Flags {
        let next = self.settings.flags();
        let previous = *lock(&self.applied);
        if previous == next {
            return next;
        }
        if previous.enabled == next.enabled {
            if previous.agent_access_enabled && !next.agent_access_enabled {
                for host in self.hosts() {
                    host.stop_agent().await;
                }
            }
            self.publish(|state| {
                state.agent_access_enabled = next.agent_access_enabled;
                state.onboarding_completed = next.onboarding_completed;
            })
            .await;
        } else {
            if !next.enabled {
                for host in self.hosts() {
                    host.stop().await;
                }
                let mut book = lock(&self.book);
                book.failed_listings.clear();
                book.discovery_details.clear();
            }
            self.publish(|state| {
                state.host_status = if next.enabled {
                    Status::Idle
                } else {
                    Status::Disabled
                };
                state.host_status_detail = Some(None);
                state.host_statuses = HostStatuses::default();
                if next.enabled {
                    // Upstream writes the key again with what was there.
                    state.booting_devices = Some(state.booting_devices.clone().flatten());
                } else {
                    state.devices.clear();
                    state.sessions.clear();
                    state.booting_devices = Some(Some(Vec::new()));
                }
                state.agent_access_enabled = next.agent_access_enabled;
                state.onboarding_completed = next.onboarding_completed;
            })
            .await;
        }
        *lock(&self.applied) = next;
        next
    }

    pub async fn sync_settings(&self) -> Flags {
        let _lifecycle = self.lifecycle.lock().await;
        self.apply_settings().await
    }

    /// `device.list`: asks every host for its devices.
    pub async fn list(self: &Arc<Self>) -> State {
        if !self.sync_settings().await.enabled {
            return self.state();
        }
        stream::iter(self.hosts())
            .for_each_concurrent(4, |host| async move {
                let started_at = lock(&self.book)
                    .listing_revisions
                    .get(host.id())
                    .copied()
                    .unwrap_or(0);
                let listed = async {
                    if let Some(ready) = self.readiness_if_supported(Some(host.id())).await? {
                        self.refresh(&ready).await?;
                    }
                    Ok::<_, DeviceError>(())
                }
                .await;
                if let Err(error) = listed {
                    let unavailable = match &error {
                        DeviceError::HostUnavailable { reason, .. } => Some(reason.clone()),
                        _ => None,
                    };
                    let detail = unavailable.clone().unwrap_or_else(|| error.message());
                    if unavailable.is_some() {
                        self.record_listing_failure(&host, &detail, started_at)
                            .await;
                    }
                    self.set_host_status(
                        host.id(),
                        Self::status(Status::Failed, Some(Some(detail))),
                    );
                }
            })
            .await;
        self.state()
    }

    /// Reads each host's tools again without installing or starting anything.
    pub async fn inspect(&self) -> State {
        stream::iter(self.hosts())
            .for_each_concurrent(4, |host| async move {
                let result = host.inspect().await;
                if !self.still_current(&host) {
                    return;
                }
                let id = host.id().to_owned();
                self.publish(|state| {
                    for value in &mut state.hosts {
                        if value.id != id {
                            continue;
                        }
                        match &result {
                            Ok(summary) => *value = summary.clone(),
                            Err(_) => {
                                value.tool_inspection_error = Some(
                                    "Cannot check versions. Reconnect the host and check again. Installed tools have not been changed."
                                        .to_owned(),
                                );
                            }
                        }
                    }
                })
                .await;
            })
            .await;
        self.state()
    }

    /// Tries one host again, its agent tools included.
    pub async fn retry_host(self: &Arc<Self>, host_id: &str) -> Result<State, DeviceError> {
        let host = self.resolve_host(Some(host_id))?;
        if !self.settings.flags().enabled {
            return Ok(self.state());
        }
        let mut agent_failed = false;
        let started_at = lock(&self.book)
            .listing_revisions
            .get(host_id)
            .copied()
            .unwrap_or(0);
        let retried = async {
            let agent = self.agent_readiness_if_supported(Some(host_id)).await;
            agent_failed = agent.is_err();
            let ready = match agent? {
                Some((ready, _)) => Some(ready),
                None => self.readiness_if_supported(Some(host_id)).await?,
            };
            if let Some(ready) = ready {
                self.refresh(&ready).await?;
            }
            Ok::<_, DeviceError>(())
        }
        .await;
        if let Err(error) = retried {
            let unavailable = match &error {
                DeviceError::HostUnavailable { reason, .. } => Some(reason.clone()),
                _ => None,
            };
            let detail = unavailable.clone().unwrap_or_else(|| error.message());
            if !agent_failed && unavailable.is_some() {
                self.record_listing_failure(&host, &detail, started_at)
                    .await;
            }
            self.set_host_status(host_id, Self::status(Status::Failed, Some(Some(detail))));
        }
        Ok(self.state())
    }

    pub async fn update_tool(&self, tool: Tool) -> Result<State, DeviceError> {
        let _lifecycle = self.lifecycle.lock().await;
        let Some(installer) = &self.installer else {
            return Err(DeviceError::operation(
                "update device tool",
                OperationReason::RequestFailed,
                defect(
                    "Error",
                    "Tool installation is unavailable in this device service.",
                ),
            ));
        };
        installer.install(tool).await?;
        Ok(self.inspect().await)
    }

    /// `device.configure`.
    pub async fn configure(
        self: &Arc<Self>,
        enabled: Option<bool>,
        agent_access: Option<bool>,
        onboarding: Option<bool>,
    ) -> Result<State, DeviceError> {
        let next = {
            let _lifecycle = self.lifecycle.lock().await;
            let mut patch = json!({});
            if let Some(value) = enabled {
                patch["enableDeviceSupport"] = json!(value);
            }
            if let Some(value) = agent_access {
                patch["enableAgentDeviceAccess"] = json!(value);
            }
            if let Some(value) = onboarding {
                patch["deviceOnboardingCompleted"] = json!(value);
            }
            self.settings.update(patch).await.map_err(|error| {
                DeviceError::operation(
                    "configure",
                    OperationReason::SettingsFailed,
                    defect("ServerSettingsError", &error),
                )
            })?;
            self.apply_settings().await
        };
        if next.enabled && next.agent_access_enabled && agent_access == Some(true) {
            self.agent_readiness_if_supported(None).await?;
        }
        Ok(self.list().await)
    }

    /// Stops what this server started on this machine.
    pub async fn stop_local_helpers(&self) {
        let _lifecycle = self.lifecycle.lock().await;
        if let Some(host) = self.host(LOCAL_HOST_ID) {
            host.stop().await;
        }
    }
}
