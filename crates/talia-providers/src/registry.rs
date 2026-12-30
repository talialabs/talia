//! The snapshots of every configured instance and the checks that renew them
//! (upstream's `ProviderRegistry.ts`).

mod overdue;
mod periodic;

pub use overdue::{Network, network};
pub use periodic::interval as health_interval;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Deref;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};

use futures_util::StreamExt;
use futures_util::future::{BoxFuture, join_all};
use serde_json::Value;
use talia_app::{LimitSources, LoginPath, Rescan, Want};
use talia_claude::compatibility;
use talia_contracts::{ProviderInstanceConfig, SecretReference, ServerProvidersItem};
use talia_kernel::{
    BackgroundWork, ProviderStatus, SecretReader, Sessions, SettingsReader, WorktreeRestore,
    unreadable_instance,
};
use talia_maintenance::{Maintenance, Program, installed_version};
use talia_prims::{Clock, collate};
use talia_provider::Secret;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use crate::adapters::{Drivers, Settings};
use crate::cache;
use crate::claude;
use crate::config::{self, CLAUDE, Instance};
use crate::folders::Folders;
use crate::host::Host;
use crate::usage::{Limits, Published, Window};
use crate::{disabled, merge, secrets};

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

/// The drivers whose agent looks into the checkout by itself. The app takes an
/// entry without `investigatesCheckout` for one of them, so every entry says.
const INVESTIGATES_CHECKOUT: [&str; 2] = ["codex", CLAUDE];

/// Who answers for an instance.
enum Answers {
    Status(Arc<dyn ProviderStatus>),
    /// Why the entry in the settings does not read.
    Unreadable(String),
    /// Nobody runs this driver here.
    Nobody,
    /// The entry names secrets: who answers is built once they are read.
    Named(Mutex<Option<Hydrated>>),
}

/// Who answers for an instance that names secrets, once they are read.
struct Hydrated {
    /// The settings entry with the secrets put in.
    entry: ProviderInstanceConfig,
    status: Arc<dyn ProviderStatus>,
}

struct Slot {
    instance: Instance,
    answers: Arc<Answers>,
    /// Whether a timer runs its periodic check.
    timed: AtomicBool,
    found: Arc<Found>,
}

impl Deref for Slot {
    type Target = Found;

    fn deref(&self) -> &Found {
        &self.found
    }
}

/// What has been found out about an instance. A change of its name, colour or
/// usage access alone keeps it.
struct Found {
    snapshot: Mutex<Value>,
    /// Locked before `snapshot` when both are.
    usage: Mutex<Published>,
    /// Held while the limits alone are read, to be shared as a check is.
    reading: tokio::sync::Mutex<()>,
    readings: AtomicU64,
    /// Held while a check runs, so that requests made meanwhile share it.
    checking: tokio::sync::Mutex<()>,
    checks: AtomicU64,
    /// The access to its usage has changed: it is checked without waiting.
    due: AtomicBool,
    /// A failed periodic check was not shown; the next one comes soon.
    recheck: AtomicBool,
    /// The readings of the limits since a reset that brought nothing newer.
    tries: Mutex<overdue::Tries>,
    folders: Mutex<Folders>,
    /// The scans by folder. Each is held while it runs and counts how often it
    /// has, so that requests made meanwhile share it.
    scans: Mutex<HashMap<String, Arc<tokio::sync::Mutex<u64>>>>,
    /// When a folder that was read again last offered something else
    /// (`workspaceRescannedAt`).
    rescanned: Mutex<Option<String>>,
}

/// Why a folder is read.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Why {
    /// Somebody wants to know what it offers.
    Asked,
    /// They want the machine asked again too.
    Fresh,
    /// Something was written into it.
    Rescan,
}

impl Slot {
    fn status(&self) -> Option<Arc<dyn ProviderStatus>> {
        match &*self.answers {
            Answers::Status(status) => Some(Arc::clone(status)),
            Answers::Named(held) => lock(held).as_ref().map(|held| Arc::clone(&held.status)),
            Answers::Unreadable(_) | Answers::Nobody => None,
        }
    }

    /// The secrets to read for this instance, none when it is off.
    fn secrets(&self) -> Vec<SecretReference> {
        match *self.answers {
            Answers::Named(_) => secrets::references(&self.instance),
            _ => Vec::new(),
        }
    }

    /// Whether the limits can be read alone.
    fn is_readable(&self) -> bool {
        if self.status().is_none() {
            return false;
        }
        let snapshot = lock(&self.snapshot);
        snapshot["enabled"] == true
            && snapshot["installed"] == true
            && snapshot["auth"]["status"] != "unauthenticated"
    }

    fn shown(&self) -> Value {
        let mut snapshot = lock(&self.snapshot).clone();
        let added = snapshot.as_object_mut().is_some_and(|snapshot| {
            let folders = lock(&self.folders).add_to(snapshot);
            let rescanned = lock(&self.rescanned).clone();
            if let Some(at) = &rescanned {
                snapshot.insert("workspaceRescannedAt".to_owned(), at.clone().into());
            }
            folders || rescanned.is_some()
        });
        if added { encoded(snapshot) } else { snapshot }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Lets `status` add what it has to an entry. Whether that changed it.
fn restated(status: &dyn ProviderStatus, snapshot: &mut Value) -> bool {
    let mut next = snapshot.clone();
    status.restate(&mut next);
    let changed = next != *snapshot;
    if changed {
        *snapshot = encoded(next);
    }
    changed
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

fn read_limits(limits: Value) -> Option<Limits> {
    serde_json::from_value(limits)
        .inspect_err(|error| tracing::warn!(%error, "an account's limits do not read"))
        .ok()
}

fn limits_of(snapshot: &Value) -> Option<Limits> {
    let limits = snapshot.get("usageLimits")?;
    read_limits(limits.clone())
}

/// Whether two readings name different accounts, or workspaces of one.
fn is_another_account(before: &Value, after: &Value) -> bool {
    ["email", "workspaceId"].iter().any(|key| {
        let text = |auth: &Value| auth[key].as_str().map(str::to_lowercase);
        matches!((text(before), text(after)), (Some(before), Some(after)) if before != after)
    })
}

/// What a reading of the limits alone says about the account
/// (`applyUsageLimitsProbe`): the plan of today, and who it is when that changed
/// or was not known.
fn renew_account(auth: &mut Value, read: &Value) {
    let switched = is_another_account(auth, read);
    let Some(auth) = auth.as_object_mut() else {
        return;
    };
    for key in ["email", "workspaceId", "label"] {
        if switched {
            auth.shift_remove(key);
        }
        if let Some(value) = read.get(key)
            && (key == "label" || !auth.contains_key(key))
        {
            auth.insert(key.to_owned(), value.clone());
        }
    }
}

/// The snapshot with the limits it shows now.
fn with_limits(mut snapshot: Value, limits: Option<&Limits>) -> Value {
    let Some(map) = snapshot.as_object_mut() else {
        return snapshot;
    };
    match limits.map(serde_json::to_value) {
        Some(Ok(limits)) => {
            map.insert("usageLimits".to_owned(), limits);
        }
        _ => {
            map.shift_remove("usageLimits");
        }
    }
    encoded(snapshot)
}

/// An instance with where its limits come from.
pub struct Usage {
    pub snapshot: Value,
    /// [`Published::readings`]
    pub readings: Vec<(Limits, bool)>,
    /// [`ProviderStatus::workspace_usage`] of the whole reading.
    pub workspace: Option<Value>,
    /// `isAwaitingFirstCheck`
    pub awaiting_first_check: bool,
}

pub struct Providers {
    host: Host,
    settings: Settings,
    drivers: Drivers,
    clock: Box<dyn Fn() -> Arc<dyn Clock> + Send + Sync>,
    slots: Mutex<Vec<Arc<Slot>>>,
    secrets: Want<dyn SecretReader>,
    /// Whose sessions are released when a secret changes, once set.
    sessions: OnceLock<Want<dyn Sessions>>,
    /// Shared with the catalog of adapters, once set.
    carried: OnceLock<secrets::Carried>,
    /// The secret providers' settings as last seen, see [`secrets::vaults`].
    vaults: Mutex<Value>,
    /// Counts the changes to the list.
    changes: watch::Sender<u64>,
    /// The same for who follows the resets, who is no client that reads the list.
    stirred: watch::Sender<u64>,
    /// Where the machine is on the network, once set.
    network: OnceLock<Network>,
    me: Weak<Self>,
    /// Asks about newer releases, once set.
    maintenance: OnceLock<Arc<Maintenance>>,
    /// The usage limit sources of the settings, once set.
    limit_sources: OnceLock<Arc<dyn LimitSources>>,
    login_path: OnceLock<Arc<dyn LoginPath>>,
    /// Each instance's `updateState`.
    updates: Mutex<HashMap<String, Value>>,
    /// The instances whose update state is about a chosen version.
    chosen: Mutex<HashSet<String>>,
    /// When the manifest of the last check of everything was written.
    probed: Mutex<Option<String>>,
    /// When the manifest was written that rated the list clients were last
    /// told of. Only [`Self::changed`] sets it: a reader tells nobody.
    rated: Mutex<Option<String>>,
    /// Where each instance's last entry is kept, once set.
    kept: OnceLock<PathBuf>,
    /// Knows the worktrees that are gone.
    worktrees: OnceLock<Arc<dyn WorktreeRestore>>,
    /// Says when periodic work is asked for, once set.
    policy: OnceLock<Arc<dyn BackgroundWork>>,
}

impl Providers {
    /// `clock` is asked each time, as the server's is only there once every
    /// feature has registered.
    pub fn new(
        host: Host,
        settings: Settings,
        drivers: Drivers,
        clock: impl Fn() -> Arc<dyn Clock> + Send + Sync + 'static,
        secrets: Want<dyn SecretReader>,
    ) -> Arc<Self> {
        let vaults = Mutex::new(secrets::vaults(&settings()));
        let probed = host.models.manifest().updated_at.clone();
        Arc::new_cyclic(|me| Self {
            secrets,
            vaults,
            rated: Mutex::new(probed.clone()),
            probed: Mutex::new(probed),
            host,
            settings,
            drivers,
            clock: Box::new(clock),
            slots: Mutex::new(Vec::new()),
            changes: watch::Sender::new(0),
            stirred: watch::Sender::new(0),
            network: OnceLock::new(),
            me: me.clone(),
            maintenance: OnceLock::new(),
            limit_sources: OnceLock::new(),
            login_path: OnceLock::new(),
            updates: Mutex::default(),
            chosen: Mutex::default(),
            sessions: OnceLock::new(),
            carried: OnceLock::new(),
            kept: OnceLock::new(),
            worktrees: OnceLock::new(),
            policy: OnceLock::new(),
        })
    }

    /// Scans the project's folder for a worktree that is gone.
    pub fn know_worktrees(&self, worktrees: Arc<dyn WorktreeRestore>) {
        let _ = self.worktrees.set(worktrees);
    }

    /// Has the periodic checks run when `policy` says a client asks for them.
    /// Without one they run while somebody reads the list.
    pub fn follow_policy(&self, policy: Arc<dyn BackgroundWork>) {
        let _ = self.policy.set(policy);
    }

    /// Keeps each instance's entry in `folder`, and starts from what is there.
    /// Set before anybody reads the list.
    pub fn keep_in(&self, folder: PathBuf) {
        let _ = self.kept.set(folder);
    }

    /// Writes what the instance shows. The caller holds `slot.checking` or
    /// `slot.reading`.
    ///
    /// An instance that names secrets is not kept: what its agent said may
    /// repeat one. Upstream writes its file too, but shows nothing from it at a
    /// start, where such an instance says that its secrets are being read.
    async fn keep(&self, slot: &Slot) {
        let Some(folder) = self.kept.get().cloned() else {
            return;
        };
        if !matches!(*slot.answers, Answers::Status(_)) {
            return;
        }
        let instance = slot.instance.id.clone();
        let entry = lock(&slot.snapshot).clone();
        let write = move || cache::write(&folder, instance.as_str(), &entry);
        let _ = tokio::task::spawn_blocking(write).await;
    }

    /// What an instance shows at the start of the server: what it showed last,
    /// until it has been checked.
    fn at_start(&self, instance: &Instance, answers: &Answers) -> Value {
        let fresh = self.unchecked(instance, answers);
        let cached = self
            .kept
            .get()
            .filter(|_| matches!(answers, Answers::Status(_)));
        match cached.and_then(|folder| cache::read(folder, instance.id.as_str())) {
            Some(cached) => encoded(cache::hydrated(&cached, fresh)),
            None => fresh,
        }
    }

    /// Has checked snapshots say whether a newer release is out, and offer the
    /// update.
    pub fn look_for_releases(&self, maintenance: Arc<Maintenance>) {
        let _ = self.maintenance.set(maintenance);
    }

    /// Has the sessions look at what they were started with when a secret may
    /// read otherwise.
    pub fn releases_sessions(&self, sessions: Want<dyn Sessions>) {
        let _ = self.sessions.set(sessions);
    }

    /// Has a checked secret reach the adapters of an instance whose other
    /// secrets cannot be read.
    pub fn carries(&self, carried: secrets::Carried) {
        let _ = self.carried.set(carried);
    }

    fn carried(&self) -> &secrets::Carried {
        self.carried.get_or_init(secrets::Carried::default)
    }

    /// `carryCheckedSecret`: a working instance takes the value that was just
    /// read, also while another of its secrets cannot be. The caller holds
    /// `slot.checking`.
    fn carry(&self, slot: &Slot, reference: &SecretReference, value: &Secret) {
        let Answers::Named(held) = &*slot.answers else {
            return;
        };
        let mut held = lock(held);
        let Some(current) = held.as_ref() else {
            return;
        };
        let Some(carried) = secrets::carried(&slot.instance, &current.entry, reference, value)
        else {
            return;
        };
        if carried.entry == current.entry {
            return;
        }
        if let Answers::Status(status) = self.answers(&carried) {
            self.carried().keep(&slot.instance, carried.entry.clone());
            *held = Some(Hydrated {
                entry: carried.entry,
                status,
            });
        }
    }

    /// A secret that reads otherwise than when an agent was started is a change
    /// no settings save says: once an instance that names secrets has read
    /// them, the sessions compare what they were started with.
    async fn retire_rotated(&self, slot: &Slot) {
        if matches!(*slot.answers, Answers::Named(_))
            && let Some(sessions) = self.sessions.get().and_then(Want::get)
        {
            sessions.release_reconfigured().await;
        }
    }

    /// Has a refresh read the login shell's `PATH` first, so a program
    /// installed since the start is found (`refreshHostPath`).
    pub fn use_login_path(&self, login: Arc<dyn LoginPath>) {
        let _ = self.login_path.set(login);
    }

    async fn reread_path(&self) {
        if let Some(login) = self.login_path.get() {
            login.reread(Rescan::Providers).await;
        }
    }

    /// Has `server.refreshProviders` read the usage limit sources too, and the
    /// usage limits command offered for what they read.
    pub fn use_limit_sources(&self, sources: Arc<dyn LimitSources>) {
        let _ = self.limit_sources.set(sources);
    }

    pub(crate) fn limit_sources(&self) -> Option<&Arc<dyn LimitSources>> {
        self.limit_sources.get()
    }

    /// Changes to the drivers the sources read limits of. Without sources
    /// there are none, and no change.
    pub(crate) fn source_drivers(&self) -> watch::Receiver<BTreeSet<String>> {
        self.limit_sources().map_or_else(
            || watch::Sender::default().subscribe(),
            |sources| sources.drivers(),
        )
    }

    /// The instance's program as `talia-maintenance` takes it.
    fn updatable(&self, slot: &Slot, version: Option<String>) -> Option<Program> {
        let running = slot.status().and_then(|status| status.program());
        crate::maintain::program(&self.host, &slot.instance, version, running)
    }

    pub(crate) fn maintenance(&self) -> Option<Arc<Maintenance>> {
        self.maintenance.get().cloned()
    }

    pub(crate) fn clock(&self) -> Arc<dyn Clock> {
        (self.clock)()
    }

    fn slot(&self, instance: &str) -> Option<Arc<Slot>> {
        self.slots()
            .into_iter()
            .find(|slot| slot.instance.id.as_str() == instance)
    }

    /// The server's temporary folder, where the servers of a machine tell each
    /// other about updates.
    pub(crate) fn temporary(&self) -> std::path::PathBuf {
        talia_maintenance::temporary(&self.host.env)
    }

    pub(crate) fn program(&self, instance: &str) -> Option<Program> {
        let slot = self.slot(instance)?;
        let version = installed_version(&lock(&slot.snapshot)).map(str::to_owned);
        self.updatable(&slot, version)
    }

    pub(crate) fn configured(&self) -> Vec<String> {
        let slots = self.slots();
        let ids = slots
            .iter()
            .map(|slot| slot.instance.id.as_str().to_owned());
        ids.collect()
    }

    pub(crate) fn enabled(&self) -> Vec<String> {
        let slots = self.slots();
        let on = slots.iter().filter(|slot| slot.instance.enabled());
        on.map(|slot| slot.instance.id.as_str().to_owned())
            .collect()
    }

    pub(crate) fn show_update(&self, instances: &[String], state: Option<&Value>) {
        {
            let mut updates = lock(&self.updates);
            let mut chosen = lock(&self.chosen);
            for instance in instances {
                chosen.remove(instance);
                match state {
                    Some(state) => updates.insert(instance.clone(), state.clone()),
                    None => updates.remove(instance),
                };
            }
        }
        self.changed();
    }

    /// The state just shown on these is of a chosen version's update.
    pub(crate) fn keep_update(&self, instances: &[String]) {
        lock(&self.chosen).extend(instances.iter().cloned());
    }

    /// What a failed or fruitless update said is old news once the program is
    /// the latest after all. Being the latest says nothing about a chosen
    /// version that was not installed.
    fn retire_update(&self, instance: &str, advisory: &Value) {
        if advisory["status"] != "current" {
            return;
        }
        let over = |state: &Value| state["status"] == "unchanged" || state["status"] == "failed";
        let mut updates = lock(&self.updates);
        if updates.get(instance).is_some_and(over) && !lock(&self.chosen).contains(instance) {
            updates.remove(instance);
        }
    }

    /// How the model manifest rates `version`.
    pub(crate) fn compatibility(&self, driver: &str, version: Option<&str>) -> Option<Value> {
        self.host.models.compatibility(driver, version)
    }

    /// Writes the advisory of the instance's snapshot, without keeping a check
    /// waiting for a registry.
    fn advise(&self, slot: &Arc<Slot>) {
        let Some((maintenance, me)) = self.maintenance().zip(self.me.upgrade()) else {
            return;
        };
        let (program, look) = {
            let snapshot = lock(&slot.snapshot);
            // Upstream says it only of an instance that is on.
            if snapshot["enabled"] != true {
                return;
            }
            let version = installed_version(&snapshot).map(str::to_owned);
            let program = self.updatable(slot, version);
            let installed = snapshot["installed"] == true;
            (
                program,
                installed && (self.settings)().enable_provider_update_checks,
            )
        };
        let Some(program) = program else {
            return;
        };
        let slot = Arc::clone(slot);
        tokio::spawn(async move {
            let now = crate::iso(me.now());
            let advisory = maintenance.advise(&program, look, &now).await;
            {
                let mut snapshot = lock(&slot.snapshot);
                // A later check has found another version.
                if installed_version(&snapshot) != program.version.as_deref() {
                    return;
                }
                let mut next = snapshot.clone();
                next["versionAdvisory"] = advisory.clone();
                *snapshot = encoded(next);
            }
            me.retire_update(slot.instance.id.as_str(), &advisory);
            me.changed();
        });
    }

    fn now(&self) -> i64 {
        (self.clock)().now_millis()
    }

    fn answers(&self, instance: &Instance) -> Answers {
        let status = if instance.driver() == CLAUDE {
            let status = claude::Status::new(self.host.clone(), instance.clone());
            status.map(|status| Some(Arc::new(status) as Arc<dyn ProviderStatus>))
        } else {
            let drivers = (self.drivers)();
            let factory = drivers
                .0
                .iter()
                .find(|factory| factory.driver() == instance.driver());
            let Some(factory) = factory else {
                return Answers::Nobody;
            };
            serde_json::to_value(&instance.entry)
                .map_err(|error| error.to_string())
                .and_then(|mut entry| {
                    entry["enabled"] = instance.enabled().into();
                    let status = factory.status(&instance.id, &entry);
                    status.map_err(|error| error.to_string())
                })
        };
        match status {
            Ok(Some(status)) => Answers::Status(status),
            Ok(None) => Answers::Nobody,
            Err(problem) => Answers::Unreadable(problem),
        }
    }

    /// What an instance shows until it has been checked.
    fn unchecked(&self, instance: &Instance, answers: &Answers) -> Value {
        let now = self.now();
        encoded(match answers {
            Answers::Status(status) => self.complete(instance, status.pending(now), now),
            Answers::Unreadable(problem) => {
                let id = instance.id.as_str();
                let reason = format!("Invalid config for instance '{id}': {problem}");
                disabled::unavailable(instance, &reason, now)
            }
            Answers::Nobody => disabled::snapshot(&self.host, instance, now),
            Answers::Named(_) => disabled::unavailable(instance, "Reading secrets…", now),
        })
    }

    /// What an instance shows as soon as its settings have changed, as
    /// upstream's does: what it showed before under the new instance's first
    /// entry (`mergeProviderSnapshot`), so that the models listed before stay
    /// listed until the check is done. Which of them stay, [`merge`] says.
    fn succeeding(&self, before: &Slot, instance: &Instance, answers: &Answers) -> Value {
        match answers {
            Answers::Status(_) => {
                let pending = self.unchecked(instance, answers);
                encoded(merge::snapshots(&lock(&before.snapshot), pending))
            }
            // Upstream reads the secrets of the new instance before it tells
            // of it, see `hydrated`.
            Answers::Named(_) => lock(&before.snapshot).clone(),
            // An entry that says why nothing runs takes the old one's place.
            Answers::Unreadable(_) | Answers::Nobody => self.unchecked(instance, answers),
        }
    }

    /// Adds what every instance has to what its status said.
    fn complete(&self, instance: &Instance, mut snapshot: Value, now: i64) -> Value {
        snapshot["instanceId"] = instance.id.as_str().into();
        snapshot["driver"] = instance.driver().into();
        snapshot["checkedAt"] = crate::iso(now).into();
        // Here for all, whatever a driver's status says (`withLivePresentation`).
        let investigates = INVESTIGATES_CHECKOUT.contains(&instance.driver());
        snapshot["investigatesCheckout"] = investigates.into();
        if let Some(name) = instance.display_name() {
            snapshot["displayName"] = name.into();
        }
        if let Some(color) = instance.accent_color() {
            snapshot["accentColor"] = color.into();
        }
        snapshot
    }

    /// The same agent under another name, colour or usage access. Upstream goes
    /// on with the running instance, so its entry stays as it is but for those
    /// (`withLivePresentation`), and after another usage access it is read at
    /// once.
    fn relabelled(&self, before: &Slot, instance: Instance) -> Arc<Slot> {
        let mut answers = Arc::clone(&before.answers);
        if before.instance.entry.usage_access != instance.entry.usage_access {
            // A driver takes the access from the entry it was built from; one
            // with secrets is built anew by its next check.
            if matches!(*answers, Answers::Status(_)) {
                answers = Arc::new(self.answers(&instance));
            }
            before.due.store(true, Ordering::Release);
        }
        let named = self.unchecked(&instance, &answers);
        {
            let mut snapshot = lock(&before.snapshot);
            let mut next = snapshot.clone();
            if let Some(next) = next.as_object_mut() {
                for key in ["displayName", "accentColor"] {
                    match named.get(key) {
                        Some(value) => next.insert(key.to_owned(), value.clone()),
                        None => next.shift_remove(key),
                    };
                }
            }
            *snapshot = encoded(next);
        }
        Arc::new(Slot {
            instance,
            answers,
            timed: AtomicBool::new(false),
            found: Arc::clone(&before.found),
        })
    }

    /// The instance as the settings have it now, which a check that began
    /// before a change of its name has to say.
    fn latest(&self, slot: &Slot) -> Instance {
        let slots = lock(&self.slots);
        let now = slots
            .iter()
            .find(|now| Arc::ptr_eq(&now.found, &slot.found));
        now.map_or_else(|| slot.instance.clone(), |now| now.instance.clone())
    }

    /// Brings the slots in line with the settings and returns them.
    fn slots(&self) -> Vec<Arc<Slot>> {
        let instances = config::instances(&(self.settings)());
        let mut slots = lock(&self.slots);
        // Only the start of the server reads what was kept.
        let starting = slots.is_empty();
        let mut next: Vec<Arc<Slot>> = instances
            .into_iter()
            .map(|instance| {
                if let Some(kept) = slots.iter().find(|slot| slot.instance == instance) {
                    return Arc::clone(kept);
                }
                let before = slots.iter().find(|slot| slot.instance.id == instance.id);
                if let Some(before) = before.filter(|slot| slot.instance.runs_as(&instance)) {
                    return self.relabelled(before, instance);
                }
                let answers = if secrets::references(&instance).is_empty() {
                    self.answers(&instance)
                } else if instance.enabled() {
                    Answers::Named(Mutex::default())
                } else {
                    self.answers(&secrets::without(&instance))
                };
                let snapshot = match before {
                    Some(before) => self.succeeding(before, &instance, &answers),
                    None if starting => self.at_start(&instance, &answers),
                    None => self.unchecked(&instance, &answers),
                };
                // Said of the instance, not of one run of it.
                let rescanned = before
                    .filter(|_| matches!(answers, Answers::Status(_) | Answers::Named(_)))
                    .and_then(|before| lock(&before.rescanned).clone());
                Arc::new(Slot {
                    instance,
                    answers: Arc::new(answers),
                    timed: AtomicBool::new(false),
                    found: Arc::new(Found {
                        snapshot: Mutex::new(snapshot),
                        checking: tokio::sync::Mutex::new(()),
                        checks: AtomicU64::new(0),
                        due: AtomicBool::new(false),
                        recheck: AtomicBool::new(false),
                        tries: Mutex::default(),
                        usage: Mutex::default(),
                        reading: tokio::sync::Mutex::new(()),
                        readings: AtomicU64::new(0),
                        folders: Mutex::default(),
                        scans: Mutex::default(),
                        rescanned: Mutex::new(rescanned),
                    }),
                })
            })
            .collect();
        next.sort_by(|a, b| order(&a.instance, &a.snapshot, &b.instance, &b.snapshot));
        slots.clone_from(&next);
        next
    }

    /// The list as it is now, each version rated by the manifest of the moment
    /// (`classifyCompatibility`).
    pub fn current(&self) -> Vec<Value> {
        let slots = self.slots();
        let updates = lock(&self.updates).clone();
        let shown = |slot: &Arc<Slot>| {
            let mut snapshot = slot.shown();
            if let Some(state) = updates.get(slot.instance.id.as_str()) {
                snapshot["updateState"] = state.clone();
            }
            self.host.models.rate(&mut snapshot);
            encoded(snapshot)
        };
        slots.iter().map(shown).collect()
    }

    /// `refreshCompatibility`: downloads the manifest beside a check, and
    /// rates the list again when it is another one.
    fn rate_again(&self) {
        let Some(me) = self.me.upgrade() else { return };
        tokio::spawn(async move {
            let written = me.host.models.refresh().await.updated_at.clone();
            if *lock(&me.rated) != written {
                me.changed();
            }
        });
    }

    /// Why no session of `instance` is opened: the manifest rates its program
    /// broken (`refuseBroken`).
    pub async fn refusal(&self, instance: &str) -> Option<String> {
        self.broken(instance)?;
        // The last check may predate an update, so look again before refusing.
        self.refresh(Some(instance)).await;
        self.broken(instance)
    }

    fn broken(&self, instance: &str) -> Option<String> {
        let list = self.current();
        let snapshot = list.iter().find(|it| it["instanceId"] == instance)?;
        let name = snapshot["displayName"].as_str();
        compatibility::broken_detail(
            name.or_else(|| snapshot["driver"].as_str())?,
            snapshot["version"].as_str()?,
            &snapshot["compatibilityAdvisory"],
        )
    }

    /// The same list with where its limits come from.
    pub fn usage(&self) -> Vec<Usage> {
        let of = |slot: &Arc<Slot>| {
            // Held over both, so that the readings are of the limits shown.
            let usage = lock(&slot.usage);
            let awaits = matches!(*slot.answers, Answers::Status(_) | Answers::Named(_))
                && slot.checks.load(Ordering::Acquire) == 0;
            let readings = usage.readings(slot.instance.driver());
            let whole = readings.iter().find(|(_, partial)| !partial);
            let whole = whole.and_then(|(limits, _)| serde_json::to_value(limits).ok());
            let workspace = whole
                .zip(slot.status())
                .and_then(|(whole, status)| status.workspace_usage(&whole));
            Usage {
                snapshot: slot.shown(),
                readings,
                workspace,
                awaiting_first_check: awaits,
            }
        };
        self.slots().iter().map(of).collect()
    }

    /// Tells the revision of the list each time it changes.
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }

    fn changed(&self) {
        *lock(&self.rated) = self.host.models.manifest().updated_at.clone();
        self.changes.send_modify(|revision| *revision += 1);
        self.stirred.send_modify(|revision| *revision += 1);
    }

    /// `defer`: see [`check_now`](Self::check_now).
    async fn check(&self, slot: &Arc<Slot>, defer: bool) {
        let seen = slot.checks.load(Ordering::Acquire);
        let _checking = slot.checking.lock().await;
        // A check ran while this one waited: its answer serves both.
        if slot.checks.load(Ordering::Acquire) != seen {
            return;
        }
        self.check_now(slot, defer).await;
    }

    /// Reads the secrets of an instance that names some, and builds who answers
    /// for it with them. `None` leaves the snapshot saying why.
    async fn hydrated(
        &self,
        slot: &Slot,
        held: &Mutex<Option<Hydrated>>,
    ) -> Option<Arc<dyn ProviderStatus>> {
        let reader = self.secrets.get().map(Arc::as_ref);
        let snapshot = match secrets::hydrate(reader, &slot.instance).await {
            Ok(instance) => {
                // All are read, by whoever asks: nothing is left to carry.
                self.carried().forget(&slot.instance.id);
                // Under another name it is not told of anew.
                let mut relabelled = false;
                if let Some(held) = lock(held).as_ref() {
                    if held.entry == instance.entry {
                        return Some(Arc::clone(&held.status));
                    }
                    relabelled = config::same_runtime(&held.entry, &instance.entry);
                }
                if let Answers::Status(status) = self.answers(&instance) {
                    // A new instance is told of before its first check.
                    let answers = Answers::Status(Arc::clone(&status));
                    let pending = self.unchecked(&slot.instance, &answers);
                    if !relabelled {
                        let mut shown = lock(&slot.snapshot);
                        *shown = encoded(merge::snapshots(&shown, pending));
                    }
                    *lock(held) = Some(Hydrated {
                        entry: instance.entry,
                        status: Arc::clone(&status),
                    });
                    self.changed();
                    return Some(status);
                }
                *lock(held) = None;
                // Said of the entry without its secrets, so that no message
                // quotes one.
                let bare = self.answers(&secrets::without(&slot.instance));
                self.unchecked(&slot.instance, &bare)
            }
            Err(unreadable) => {
                // A reading that failed leaves a working instance with what it
                // holds.
                if let Some(held) = lock(held).as_ref() {
                    return Some(Arc::clone(&held.status));
                }
                let reason = unreadable_instance(&unreadable);
                encoded(disabled::unavailable(&slot.instance, &reason, self.now()))
            }
        };
        *lock(&slot.snapshot) = snapshot;
        None
    }

    /// Reads what these instances name in one go, so that a vault unlocks once.
    async fn read_together(&self, slots: &[&Arc<Slot>]) {
        let named: Vec<SecretReference> = slots.iter().flat_map(|slot| slot.secrets()).collect();
        if let Some(reader) = self.secrets.get()
            && !named.is_empty()
        {
            reader.read(&named, false).await;
        }
    }

    /// Checks these. The ones that name secrets are read together first; the
    /// others do not wait for a vault. `anew` shares no check of the former.
    async fn check_each(&self, slots: Vec<&Arc<Slot>>, anew: bool) {
        let (named, plain): (Vec<_>, Vec<_>) = slots
            .into_iter()
            .partition(|slot| !slot.secrets().is_empty());
        let named = async {
            self.read_together(&named).await;
            join_all(named.iter().map(|slot| async move {
                if anew {
                    let _checking = slot.checking.lock().await;
                    self.check_now(slot, false).await;
                } else {
                    self.check(slot, false).await;
                }
            }))
            .await;
        };
        tokio::join!(
            join_all(plain.into_iter().map(|slot| self.check(slot, false))),
            named
        );
    }

    /// Asks the agent. The caller holds `slot.checking`. With `defer`, a
    /// failure over a ready entry is not shown: it may well pass, and the
    /// timer looks again soon.
    async fn check_now(&self, slot: &Arc<Slot>, defer: bool) {
        let status = match &*slot.answers {
            Answers::Named(held) => self.hydrated(slot, held).await,
            _ => slot.status(),
        };
        self.retire_rotated(slot).await;
        let cause = self.overdue(slot);
        if let Some(status) = status {
            if let Some(changes) = status.outside_changes() {
                self.follow(slot.instance.id.to_string(), changes);
            }
            let now = self.now();
            let reports = lock(&slot.usage).reports();
            let over_ready = defer && {
                let shown = lock(&slot.snapshot);
                shown["enabled"] == true && shown["status"] == "ready"
            };
            let checked = if over_ready {
                status.check_deferring(now).await
            } else {
                status.check(now).await
            };
            if over_ready
                && checked["status"] == "error"
                && checked["auth"]["status"] != "unauthenticated"
            {
                // Not counted: who waits for a check gets one of their own.
                slot.recheck.store(true, Ordering::Release);
                self.tried(slot, cause, false);
                return;
            }
            let probed = limits_of(&checked);
            let checked = encoded(self.complete(&self.latest(slot), checked, now));
            let next = merge::snapshots(&lock(&slot.snapshot), checked);
            let mut usage = lock(&slot.usage);
            let mut snapshot = lock(&slot.snapshot);
            let switched = is_another_account(&snapshot["auth"], &next["auth"]);
            if switched {
                usage.replace(probed);
            } else if probed.is_some() || usage.reports() == reports {
                usage.checked(probed);
            }
            let mut next = with_limits(next, usage.limits());
            // Limits that stay after a failed reading keep their workspace too.
            let before = &snapshot["auth"];
            if !switched
                && usage.limits().is_some()
                && next["auth"]["status"] == "authenticated"
                && next["auth"]["type"] == before["type"]
                && next["auth"]["workspaceId"].is_null()
                && before["workspaceId"].is_string()
            {
                next["auth"]["workspaceId"] = before["workspaceId"].clone();
            }
            // What was found about newer releases stands until it is asked
            // again, so that an update does not blink out of the settings.
            if self.maintenance.get().is_some()
                && installed_version(&next) == installed_version(&snapshot)
                && !snapshot["versionAdvisory"]["latestVersion"].is_null()
            {
                next["versionAdvisory"] = snapshot["versionAdvisory"].clone();
            }
            if next["models"] != snapshot["models"] {
                lock(&slot.folders).expire();
            }
            // What happened while the agent was asked counts over its answer.
            restated(&*status, &mut next);
            *snapshot = next;
        } else if !matches!(*slot.answers, Answers::Named(_)) {
            *lock(&slot.snapshot) = self.unchecked(&self.latest(slot), &slot.answers);
        }
        self.keep(slot).await;
        self.tried(slot, cause, false);
        slot.checks.fetch_add(1, Ordering::Release);
        self.changed();
        if slot.status().is_some() {
            self.rate_again();
            self.advise(slot);
        }
    }

    /// Has the driver of `instance` do what follows an update of its program,
    /// before the check that verifies it.
    pub(crate) async fn after_update(&self, instance: &str) {
        let slots = self.slots();
        let slot = slots
            .iter()
            .find(|slot| slot.instance.id.as_str() == instance);
        let Some(slot) = slot else {
            return;
        };
        let status = match &*slot.answers {
            Answers::Named(held) => self.hydrated(slot, held).await,
            _ => slot.status(),
        };
        if let Some(status) = status {
            status.after_update().await;
        }
    }

    /// Publishes what `instance` has to add to its entry, without a check.
    pub fn restate(&self, instance: &str) {
        let slots = self.slots();
        let slot = slots
            .iter()
            .find(|slot| slot.instance.id.as_str() == instance);
        let Some(slot) = slot else {
            return;
        };
        let Some(status) = slot.status() else {
            return;
        };
        let changed = {
            let mut snapshot = lock(&slot.snapshot);
            let models = snapshot["models"].clone();
            let changed = restated(&*status, &mut snapshot);
            // Folders were compared with the older list (`mergeProviderSnapshot`).
            if changed && snapshot["models"] != models {
                lock(&slot.folders).expire();
            }
            changed
        };
        if changed {
            self.changed();
        }
    }

    /// Checks one instance, or all at once, and returns the list. An unknown
    /// instance leaves it as it is.
    pub async fn refresh(&self, instance: Option<&str>) -> Vec<Value> {
        self.reread_path().await;
        self.check_wanted(instance, false).await
    }

    /// [`Providers::refresh`] after its secrets were forgotten: a check of one
    /// that names secrets is not shared, as the one that runs may hold the old.
    pub(crate) async fn refresh_reloaded(&self, instance: Option<&str>) -> Vec<Value> {
        self.reread_path().await;
        self.check_wanted(instance, true).await
    }

    async fn check_wanted(&self, instance: Option<&str>, reloaded: bool) -> Vec<Value> {
        let slots = self.slots();
        let written = self.host.models.manifest().updated_at.clone();
        let wanted: Vec<_> = slots
            .iter()
            .filter(|slot| instance.is_none_or(|id| slot.instance.id.as_str() == id))
            .collect();
        self.check_each(wanted, reloaded).await;
        if instance.is_none() {
            *lock(&self.probed) = written;
        }
        self.current()
    }

    /// Forgets what was read of the secrets `instance` names, or of every
    /// secret, so that the next check asks the providers again (`reloadSecrets`).
    pub async fn forget_secrets(&self, instance: Option<&str>) {
        let Some(reader) = self.secrets.get() else {
            return;
        };
        let Some(instance) = instance else {
            reader.invalidate(None).await;
            return;
        };
        let slots = self.slots();
        let named = slots
            .iter()
            .find(|slot| slot.instance.id.as_str() == instance)
            .map(|slot| slot.secrets())
            .unwrap_or_default();
        reader.invalidate(Some(&named)).await;
    }

    /// Checks the instances that name `reference`, which was just read
    /// (`applySecretAndRefresh`). Never shares a check that runs already.
    pub async fn secret_checked(&self, reference: &SecretReference, value: &Secret) {
        let slots = self.slots();
        let named = slots
            .iter()
            .filter(|slot| slot.secrets().contains(reference));
        join_all(named.map(|slot| async {
            let _checking = slot.checking.lock().await;
            self.carry(slot, reference, value);
            self.check_now(slot, false).await;
        }))
        .await;
    }

    /// Says that turns may wait for the first check of each instance.
    pub fn expect_probes(&self) {
        self.host.models.expect_probes();
    }

    /// Reads the model manifest again however old it is, for somebody who asks
    /// for the models anew (`invalidateModelCaches`).
    pub async fn reload_models(&self) {
        self.host.models.force_refresh().await;
    }

    /// `refreshModels`: an instance that learns its models in a session of its
    /// own is asked again, then checked. `Ok(true)` when any was asked; `Err`
    /// names the instance that could not and says why.
    pub async fn refresh_models(&self, instance: Option<&str>) -> Result<bool, (String, String)> {
        let mut asked = false;
        for slot in self.slots() {
            if instance.is_some_and(|instance| instance != slot.instance.id.as_str()) {
                continue;
            }
            let usable = {
                let shown = lock(&slot.snapshot);
                shown["enabled"] == true && shown["installed"] == true
            };
            let Some(status) = slot.status() else {
                continue;
            };
            if !usable {
                continue;
            }
            let Some(answer) = status.refresh_models().await else {
                continue;
            };
            asked = true;
            // What a failure found out is shown too. Not a check that runs
            // already: it may have read what was known before.
            {
                let _checking = slot.checking.lock().await;
                self.check_now(&slot, false).await;
            }
            answer.map_err(|why| (slot.instance.id.as_str().to_owned(), why))?;
        }
        Ok(asked)
    }

    /// For somebody who looks at the model list (`refreshModelCatalog`): the
    /// manifest is downloaded if it is five minutes old, and when the models on
    /// show are of another one, everything is checked again.
    pub async fn refresh_model_catalog(&self) {
        let written = self.host.models.refresh_on_demand().await;
        let written = written.updated_at.clone();
        if *lock(&self.probed) == written {
            return;
        }
        let slots = self.slots();
        // Not a check that runs already: it may have read the older one.
        join_all(slots.iter().map(|slot| async {
            let _checking = slot.checking.lock().await;
            self.check_now(slot, false).await;
        }))
        .await;
        *lock(&self.probed) = written;
    }

    /// Checks an instance after a sign-in or sign-out. Never shares a check that
    /// runs already: it may have asked who is signed in before that changed.
    pub async fn account_changed(&self, instance: &str) {
        let slots = self.slots();
        let slot = slots
            .iter()
            .find(|slot| slot.instance.id.as_str() == instance);
        if let Some(slot) = slot {
            let _checking = slot.checking.lock().await;
            self.check_now(slot, false).await;
        }
    }

    /// Checks `instance` at each of its `changes`, until whoever tells of them
    /// is gone.
    fn follow(&self, instance: String, mut changes: mpsc::Receiver<()>) {
        let me = self.me.clone();
        // Boxed, as a check is what leads here.
        let follow: BoxFuture<'static, ()> = Box::pin(async move {
            while changes.recv().await.is_some() {
                let Some(providers) = me.upgrade() else {
                    break;
                };
                providers.account_changed(&instance).await;
            }
        });
        tokio::spawn(follow);
    }

    /// Finds out what `instance` offers in a folder, unless that is known
    /// (`refreshWorkspaceSnapshot`), and returns the list. `fresh` asks again,
    /// the machine too, and has the other instances forget the folder.
    pub async fn refresh_folder(&self, instance: &str, cwd: &str, fresh: bool) -> Vec<Value> {
        let slots = self.slots();
        if fresh {
            for slot in &slots {
                if slot.instance.id.as_str() != instance {
                    lock(&slot.folders).forget(cwd);
                }
            }
            self.changed();
        }
        let slot = slots
            .iter()
            .find(|slot| slot.instance.id.as_str() == instance);
        if let Some(slot) = slot
            && slot.instance.enabled()
        {
            let why = if fresh { Why::Fresh } else { Why::Asked };
            self.scan(slot, cwd, why).await;
        }
        self.current()
    }

    /// Reads `cwd` again for every instance that has read it or is reading it
    /// (`rescanWorkspace`). Where that changes what one offers, its entry says
    /// when, so that a client that kept the old answer asks again.
    pub async fn rescan_workspace(&self, cwd: &str) {
        for slot in self.slots() {
            self.reread(&slot, cwd).await;
        }
    }

    /// [`Self::rescan_workspace`] for the one instance that says its folder
    /// changed (`workspaceRescans`).
    pub async fn rescan_instance_workspace(&self, instance: &str, cwd: &str) {
        let mut slots = self.slots().into_iter();
        if let Some(slot) = slots.find(|slot| slot.instance.id == instance) {
            self.reread(&slot, cwd).await;
        }
    }

    /// Only a folder that was asked about: a rescan adds none.
    async fn reread(&self, slot: &Arc<Slot>, cwd: &str) {
        let read = lock(&slot.folders).offers(cwd).is_some();
        let reading = lock(&slot.scans).contains_key(cwd);
        if slot.instance.enabled() && (read || reading) {
            self.scan(slot, cwd, Why::Rescan).await;
        }
    }

    async fn scan(&self, slot: &Arc<Slot>, cwd: &str, why: Why) {
        let Some(status) = slot.status() else {
            return;
        };
        let directory = match self.worktrees.get() {
            Some(known) => known.scan_directory(cwd).await,
            None => cwd.to_owned(),
        };
        let fallback = Some(directory.as_str()).filter(|directory| *directory != cwd);
        let scan = Arc::clone(lock(&slot.scans).entry(cwd.to_owned()).or_default());
        // What clients saw before a running read, which may publish the change.
        let held = lock(&slot.folders).offers(cwd);
        {
            let mut scans = match scan.try_lock() {
                Ok(scans) => scans,
                Err(_) => {
                    let scans = scan.lock().await;
                    // The one that ran meanwhile serves this request too, if
                    // it came to an end, unless it read another folder in this
                    // one's place.
                    let other = lock(&slot.folders).read_instead(cwd, fallback);
                    if why == Why::Asked && *scans > 0 && !other {
                        return;
                    }
                    scans
                }
            };
            let now = self.now();
            if why == Why::Asked && lock(&slot.folders).is_current(cwd, fallback, now) {
                return;
            }
            if why == Why::Fresh {
                self.check(slot, false).await;
            }
            let held = held.or_else(|| lock(&slot.folders).offers(cwd));
            let machine = lock(&slot.snapshot).clone();
            if let Some(found) = status.folder(&directory, &machine).await {
                let mut folders = lock(&slot.folders);
                folders.insert(cwd, fallback, found, now);
                if why == Why::Rescan && folders.offers(cwd) != held {
                    *lock(&slot.rescanned) = Some(crate::iso(now));
                }
            }
            *scans += 1;
        }
        // Whoever waits holds the scan itself; the map need not keep it.
        lock(&slot.scans).remove(cwd);
        self.changed();
    }

    async fn read_limits(&self, slot: &Slot, fresh: bool) {
        let Some(status) = slot.status().filter(|_| slot.is_readable()) else {
            return;
        };
        let seen = slot.readings.load(Ordering::Acquire);
        let _reading = slot.reading.lock().await;
        if slot.readings.load(Ordering::Acquire) != seen {
            return;
        }
        let cause = self.overdue(slot);
        let limits = match fresh {
            true => status.limits(self.now()).await,
            false => status.recent_limits(self.now()).await,
        };
        let Some(mut limits) = limits else {
            self.tried(slot, cause, fresh);
            return;
        };
        let account = limits
            .as_object_mut()
            .and_then(|limits| limits.shift_remove("auth"));
        let Some(limits) = read_limits(limits) else {
            self.tried(slot, cause, false);
            return;
        };
        {
            let mut usage = lock(&slot.usage);
            usage.checked(Some(limits));
            let mut snapshot = lock(&slot.snapshot);
            let mut next = with_limits(snapshot.clone(), usage.limits());
            if let Some(account) = &account {
                renew_account(&mut next["auth"], account);
            }
            *snapshot = next;
        }
        self.keep(slot).await;
        self.tried(slot, cause, false);
        slot.readings.fetch_add(1, Ordering::Release);
        self.changed();
    }

    /// Reads the limits again (`refreshUsageLimits`), of one instance or of all.
    /// `fresh`: a person asked.
    pub async fn refresh_limits(&self, instance: Option<&str>, fresh: bool) {
        let slots = self.slots();
        let wanted = slots
            .iter()
            .filter(|slot| instance.is_none_or(|id| slot.instance.id.as_str() == id));
        join_all(wanted.map(|slot| self.read_limits(slot, fresh))).await;
    }

    /// Lays what a turn of `instance` reported over its limits.
    pub fn report_rate_limit(&self, instance: &str, info: &Value) {
        let slots = self.slots();
        let Some(slot) = slots
            .iter()
            .find(|slot| slot.instance.id.as_str() == instance)
        else {
            return;
        };
        let Some(status) = slot.status() else {
            return;
        };
        let windows = status.reported(info).map(serde_json::from_value);
        let windows: Vec<Window> = match windows {
            Some(Ok(windows)) => windows,
            Some(Err(error)) => {
                tracing::warn!(%error, instance, "a turn reported limits that do not read");
                return;
            }
            None => return,
        };
        {
            let mut usage = lock(&slot.usage);
            if !usage.report(&windows, &crate::iso(self.now())) {
                return;
            }
            let mut snapshot = lock(&slot.snapshot);
            *snapshot = with_limits(snapshot.clone(), usage.limits());
        }
        self.changed();
    }

    /// Checks every instance, then the ones the settings alter, and each again
    /// from time to time while a client watches the list.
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
            providers.check_wanted(None, false).await;
        });
        let every = watch::Sender::new(periodic::interval(&(self.settings)()));
        let mut timers = JoinSet::new();
        loop {
            self.time(&mut timers, &every);
            tokio::select! {
                () = stop.cancelled() => break,
                Some(()) = settings.next() => {
                    let next = periodic::interval(&(self.settings)());
                    every.send_if_modified(|every| std::mem::replace(every, next) != next);
                    let providers = Arc::clone(&self);
                    checks.spawn(async move { providers.settings_changed().await });
                }
                Some(_) = checks.join_next() => {}
                Some(_) = timers.join_next() => {}
            }
        }
    }

    /// Checks the instances the settings have added or altered.
    pub async fn settings_changed(&self) {
        let slots = self.slots();
        self.changed();
        // Whoever read the list since the change has made their slots, so what
        // is new is what has not been checked.
        let fresh: Vec<_> = slots
            .iter()
            .filter(|slot| {
                let due = slot.due.swap(false, Ordering::AcqRel);
                due || slot.checks.load(Ordering::Acquire) == 0
            })
            .collect();
        self.check_each(fresh, false).await;
        self.vaults_changed().await;
    }

    /// A secret provider that was corrected is what can make an unreadable
    /// secret readable, so all are read again.
    async fn vaults_changed(&self) {
        let vaults = secrets::vaults(&(self.settings)());
        if std::mem::replace(&mut *lock(&self.vaults), vaults.clone()) == vaults {
            return;
        }
        let slots = self.slots();
        let named: Vec<_> = slots
            .iter()
            .filter(|slot| !slot.secrets().is_empty())
            .collect();
        if let Some(reader) = self.secrets.get() {
            let all: Vec<_> = named.iter().flat_map(|slot| slot.secrets()).collect();
            reader.invalidate(Some(&all)).await;
        }
        self.read_together(&named).await;
        join_all(named.into_iter().map(|slot| async {
            let _checking = slot.checking.lock().await;
            self.check_now(slot, false).await;
        }))
        .await;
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

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// `ProviderRegistry.test.ts`: "a $status update result is retired".
    #[test]
    fn an_update_that_failed_is_forgotten_once_the_program_is_current() {
        let providers = Providers::new(
            crate::Host::current("/nowhere".into()),
            Arc::new(|| Arc::new(crate::config::default_settings())),
            Arc::new(|| talia_kernel::DriverList(Vec::new())),
            || Arc::new(talia_prims::ManualClock::at(0)) as Arc<dyn Clock>,
            Want::absent(),
        );
        let shown = || {
            let list = providers.current();
            let claude = list.iter().find(|one| one["instanceId"] == "claudeAgent");
            claude.expect("listed")["updateState"]["status"].clone()
        };
        for (status, advisory, kept) in [
            ("unchanged", "current", false),
            ("failed", "current", false),
            ("unchanged", "behind_latest", true),
            ("running", "current", true),
        ] {
            let state = json!({"status": status, "startedAt": null, "finishedAt": null,
                "message": null, "output": null});
            providers.show_update(&["claudeAgent".to_owned()], Some(&state));
            providers.retire_update("claudeAgent", &json!({"status": advisory}));
            assert_eq!(shown() == status, kept, "{status} {advisory}");
        }
        // One about a chosen version stays, until the next update says more.
        let state = json!({"status": "failed", "startedAt": null, "finishedAt": null,
            "message": null, "output": null});
        let claude = ["claudeAgent".to_owned()];
        providers.show_update(&claude, Some(&state));
        providers.keep_update(&claude);
        providers.retire_update("claudeAgent", &json!({"status": "current"}));
        assert_eq!(shown(), "failed");
        providers.show_update(&claude, Some(&state));
        providers.retire_update("claudeAgent", &json!({"status": "current"}));
        assert_eq!(shown(), Value::Null);
    }
}
