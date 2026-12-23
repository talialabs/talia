//! The usage limit sources a person adds in settings
//! (`usage/UsageLimitSources.ts`): CLIProxyAPI hubs and addresses that answer
//! with quota themselves. Each is read at start, when the settings of the
//! sources change and every `providerHealthRefreshInterval` while somebody
//! watches, and is streamed to the clients that ask.
//!
//! A source's key is a secret. It reaches this crate in the settings the
//! secret store has filled in, or is read from the secret provider they name,
//! goes to the source's own address as a bearer token (`fetch.rs`) and nowhere
//! else: no snapshot, error, answer or log holds it.

mod fetch;
mod hub;
mod own;
mod reset;

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt as _;
use futures_util::future::join_all;
use futures_util::stream::{self, BoxStream};
use serde_json::{Map, Value, json};
use talia_app::{
    ClientSession, ConfigCompactor, ConfigPart, ConfigParts, EnvironmentCapabilities, Feature,
    LimitSources, Need, Phase, Registry, RpcError, Want,
};
use talia_contracts::{
    ProviderDriverKind, ServerSettings, UsageLimitSourceConfig, UsageLimitSourceConfigKind,
    UsageLimitSourceConfigManagementKey,
};
use talia_kernel::{Env, HubResets, SecretReader, SettingsReader, read_secret};
use talia_prims::{DateTimeUtc, js};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use url::Url;

/// A read of a hub makes a call for every account, so the timer makes one less
/// often.
const HUB_AUTOMATIC_READ: i64 = 5 * 60_000;
/// How long a look waits while the interval is off.
const IDLE_WAIT: Duration = Duration::from_secs(60);
/// How long the end of a turn waits for its hub to be read again.
const RESET_READ: Duration = Duration::from_secs(5);
const MISSING: &str = "The usage limit source is missing or disabled.";

struct Sources {
    env: Need<Env>,
    settings: Need<dyn SettingsReader>,
    /// Reads a key that a secret provider holds.
    secrets: Want<dyn SecretReader>,
    http: fetch::Http,
    /// What the sources said when they were last read.
    latest: watch::Sender<Arc<Vec<Value>>>,
    /// The drivers they read limits of.
    drivers: watch::Sender<BTreeSet<String>>,
    /// Held while reading, so that a slow read of old settings cannot bring
    /// back what a newer one removed.
    turn: Arc<tokio::sync::Mutex<()>>,
}

/// The right to read, or to redeem, which one has at a time.
type Turn = tokio::sync::OwnedMutexGuard<()>;

/// The sources as the other features have them.
struct Shared(Arc<Sources>);

/// Reads the sources and gives the other features what they need of them.
pub struct LimitSourcesFeature;

impl Feature for LimitSourcesFeature {
    fn name(&self) -> &'static str {
        "limit-sources"
    }

    fn register(&self, app: &mut Registry) {
        app.slot::<EnvironmentCapabilities>()
            .announce(&["usageLimitSources"]);
        let sources = Arc::new(Sources {
            env: app.needs::<Env>(),
            settings: app.needs::<dyn SettingsReader>(),
            secrets: app.wants::<dyn SecretReader>(),
            http: fetch::Http::default(),
            latest: watch::Sender::default(),
            drivers: watch::Sender::default(),
            turn: Arc::default(),
        });
        let shared = Arc::new(Shared(Arc::clone(&sources)));
        app.provides::<dyn LimitSources>(Arc::clone(&shared) as _);
        app.provides::<dyn HubResets>(Arc::clone(&shared) as _);
        app.slot::<ConfigParts>().0.push(shared);
        app.on_start(Phase::Background, move |stop: CancellationToken| {
            let sources = Arc::clone(&sources);
            async move {
                tokio::spawn(sources.run(stop));
                Ok(())
            }
        });
    }
}

/// The key as written in the settings, or `None` for one a secret provider
/// holds.
fn literal_key(config: &UsageLimitSourceConfig) -> Option<&str> {
    match &config.management_key {
        UsageLimitSourceConfigManagementKey::TrimmedString(key) => Some(key.as_ref()),
        UsageLimitSourceConfigManagementKey::SecretReference(_) => None,
    }
}

fn missing_key(config: &UsageLimitSourceConfig) -> &'static str {
    match literal_key(config) {
        Some(_) => "No management key configured.",
        None => "Could not read the management key from its secret provider.",
    }
}

/// The configured name, or else the host.
fn label(id: &str, config: &UsageLimitSourceConfig, url: Option<&Url>) -> String {
    if let Some(Some(label)) = &config.label {
        return label.as_ref().to_owned();
    }
    let host = url.and_then(|url| {
        let host = url.host_str().filter(|host| !host.is_empty())?;
        Some(match url.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_owned(),
        })
    });
    let fallback = Some(js::trim(id)).filter(|id| !id.is_empty());
    host.unwrap_or_else(|| fallback.unwrap_or("Usage limit source").to_owned())
}

/// A hub's address without its management page, which tells apart hubs of one
/// origin.
fn base_of(path: &str) -> &str {
    let trimmed = path.trim_end_matches('/');
    let page = "/management.html";
    match trimmed.len().checked_sub(page.len()) {
        Some(at)
            if trimmed
                .get(at..)
                .is_some_and(|end| end.eq_ignore_ascii_case(page)) =>
        {
            &trimmed[..at]
        }
        _ => trimmed,
    }
}

/// What the settings say that a read depends on.
fn watched(settings: &ServerSettings) -> Value {
    let sources = &settings.usage_limit_sources;
    let by_reference = sources
        .values()
        .any(|config| config.enabled && literal_key(config).is_none());
    json!([sources, by_reference.then_some(&settings.secret_providers),])
}

fn interval(settings: &ServerSettings) -> Duration {
    let millis = settings.provider_health_refresh_interval.get();
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a duration in milliseconds"
    )]
    let millis = millis.max(0.0) as u64;
    Duration::from_millis(millis)
}

/// A refused read of one account keeps its last good reading; one with none to
/// keep stays listed as unreadable.
fn keep_last_good(previous: &[Value], next: &mut [Value]) {
    for source in next {
        // Auth file names are used again, so only the same hub and login may
        // lend a reading.
        let Some(before) = previous.iter().find(|before| {
            before["id"] == source["id"] && before.get("endpoint") == source.get("endpoint")
        }) else {
            continue;
        };
        let accounts = source["accounts"].as_array_mut().into_iter().flatten();
        for account in accounts {
            if account["usageLimits"]["unavailable"]["reason"] != "probeFailed" {
                continue;
            }
            let known = |key| account.get(key).is_some();
            if !known("email") && !known("workspaceId") {
                continue;
            }
            let last = before["accounts"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|last| {
                    ["id", "driver", "email", "workspaceId"]
                        .iter()
                        .all(|&key| last.get(key) == account.get(key))
                        && last["usageLimits"].get("credentialFingerprint").is_none()
                });
            let Some(last) = last.filter(|last| last["usageLimits"].get("unavailable").is_none())
            else {
                continue;
            };
            let mut lent = last.clone();
            // Only the reading is lent: a model list that was not read stays
            // unknown, which upstream writes as `null`.
            let models = account.get("models").cloned().unwrap_or(Value::Null);
            if let Some(lent) = lent.as_object_mut() {
                lent.insert("models".to_owned(), models);
            }
            *account = lent;
        }
    }
}

/// The drivers of the accounts read, and `*` once a hub that could not be read
/// may route any.
fn drivers(sources: &[Value]) -> BTreeSet<String> {
    let mut drivers = BTreeSet::new();
    for source in sources {
        let accounts = source["accounts"].as_array().map_or(&[][..], Vec::as_slice);
        if source["kind"] == "cliproxy" && source.get("error").is_some() && accounts.is_empty() {
            drivers.insert("*".to_owned());
        }
        let named = accounts
            .iter()
            .filter_map(|account| account["driver"].as_str());
        drivers.extend(named.map(str::to_owned));
    }
    drivers
}

fn fail(detail: &str) -> RpcError {
    RpcError::Fail(json!({ "_tag": "UsageLimitSourceError", "detail": detail }))
}

impl Sources {
    /// Waits for those before. A caller that leaves while it waits here has
    /// asked for nothing.
    async fn turn(&self) -> Turn {
        Arc::clone(&self.turn).lock_owned().await
    }

    fn hub<'a>(&'a self, url: &'a str, key: &'a str) -> hub::Hub<'a> {
        hub::Hub {
            http: &self.http,
            clock: self.env.get().clock.as_ref(),
            url,
            key,
        }
    }

    /// The key a source is read with: the one written in the settings, or the
    /// one its secret provider holds. `None` for one that cannot be read or
    /// reads empty.
    async fn key(&self, config: &UsageLimitSourceConfig) -> Option<String> {
        let reference = match &config.management_key {
            UsageLimitSourceConfigManagementKey::TrimmedString(key) => {
                return Some(key.as_ref().to_owned());
            }
            UsageLimitSourceConfigManagementKey::SecretReference(reference) => reference,
        };
        let reader = self.secrets.get().map(|reader| reader.as_ref());
        let secret = read_secret(reader, reference).await.ok()?;
        Some(secret.reveal().to_owned())
    }

    /// `UsageLimitSourceSnapshot`: the source as it reads now.
    async fn read(&self, id: &str, config: &UsageLimitSourceConfig) -> Value {
        let clock = self.env.get().clock.as_ref();
        let checked_at = DateTimeUtc::from_millis(clock.now_millis());
        let url = Url::parse(config.url.as_ref()).ok();
        let web = url
            .as_ref()
            .filter(|url| matches!(url.scheme(), "http" | "https"));
        let is_hub = config.kind == UsageLimitSourceConfigKind::Cliproxy;

        let mut snapshot = Map::new();
        let mut put = |name: &str, value: Value| snapshot.insert(name.to_owned(), value);
        put("id", id.into());
        put("kind", if is_hub { "cliproxy" } else { "http" }.into());
        put("label", label(id, config, url.as_ref()).into());
        if let Some(url) = web {
            let origin = url.origin().ascii_serialization();
            if is_hub {
                let endpoint = format!("{origin}{}", base_of(url.path()));
                put("origin", origin.into());
                put("endpoint", endpoint.into());
            } else if url.query().is_none_or(str::is_empty) && literal_key(config) == Some("") {
                // A token or a query can scope the data, and neither may reach
                // clients, so only a bare address names a source.
                put("endpoint", format!("{origin}{}", url.path()).into());
            }
        }
        put("checkedAt", checked_at.map(DateTimeUtc::format_iso).into());
        put("accounts", json!([]));

        let key = self.key(config).await;
        let key = key.as_deref();
        if is_hub {
            let Some(key) = key.filter(|key| !key.is_empty()) else {
                put("error", missing_key(config).into());
                return Value::Object(snapshot);
            };
            match self.hub(config.url.as_ref(), key).read().await {
                Ok(read) => {
                    put("accounts", read.accounts.into());
                    if !read.unread_providers.is_empty() {
                        put("unreadProviders", read.unread_providers.into());
                    }
                }
                Err(error) => {
                    tracing::debug!(source = id, %error, "usage limit source read failed");
                    put("error", error.into());
                }
            }
        } else {
            let plain = web.filter(|url| url.username().is_empty() && url.password().is_none());
            let read = match (plain, key) {
                (None, _) => Err("Invalid HTTP quota source URL."),
                (_, None) => Err("Could not resolve the quota source token."),
                (Some(url), Some(key)) => own::read(&self.http, clock, url, key)
                    .await
                    .ok_or("Could not read the HTTP quota source."),
            };
            match read {
                Ok(accounts) => put("quotaAccounts", accounts),
                Err(error) => put("error", error.into()),
            };
        }
        Value::Object(snapshot)
    }

    fn publish(&self, next: Vec<Value>) {
        let covered = drivers(&next);
        self.drivers.send_if_modified(|drivers| {
            let changed = *drivers != covered;
            if changed {
                *drivers = covered;
            }
            changed
        });
        self.latest.send_if_modified(|latest| {
            let changed = **latest != next;
            if changed {
                *latest = Arc::new(next);
            }
            changed
        });
    }

    /// Reads every source that is on. `automatic` is a read the timer asked
    /// for, which leaves a hub read a short while ago as it is.
    async fn refresh(&self, automatic: bool, _turn: Turn) {
        let settings = self.settings.get().current();
        let previous = Arc::clone(&self.latest.borrow());
        let now = self.env.get().clock.now_millis();
        let reads = settings
            .usage_limit_sources
            .iter()
            .filter(|(_, config)| config.enabled)
            .map(|(id, config)| {
                let id: &str = id.as_ref();
                let hub = config.kind == UsageLimitSourceConfigKind::Cliproxy;
                let recent = previous.iter().find(|source| {
                    let read = source["checkedAt"].as_str().and_then(DateTimeUtc::parse);
                    automatic
                        && hub
                        && source["id"] == id
                        && read.is_some_and(|read| now - read.millis() < HUB_AUTOMATIC_READ)
                });
                async move {
                    match recent {
                        Some(recent) => recent.clone(),
                        None => self.read(id, config).await,
                    }
                }
            });
        let mut next = join_all(reads).await;
        keep_last_good(&previous, &mut next);
        self.publish(next);
    }

    /// Reads at start, then as the settings and the interval say, until the
    /// server stops.
    async fn run(self: Arc<Self>, stop: CancellationToken) {
        let reader = Arc::clone(self.settings.get());
        let clock = Arc::clone(&self.env.get().clock);
        let mut changes = reader.changes();
        let mut known = watched(&reader.current());
        let mut every = interval(&reader.current());
        let wait = |every: Duration| clock.sleep(if every.is_zero() { IDLE_WAIT } else { every });
        let looks = async {
            self.refresh(false, self.turn().await).await;
            let mut due = wait(every);
            loop {
                tokio::select! {
                    Some(()) = changes.next() => {
                        let settings = reader.current();
                        if interval(&settings) != every {
                            every = interval(&settings);
                            due = wait(every);
                        }
                        let now = watched(&settings);
                        if now != known {
                            known = now;
                            self.refresh(false, self.turn().await).await;
                        }
                    }
                    () = &mut due => {
                        // Upstream asks its background policy; here somebody
                        // has to be watching.
                        if !every.is_zero() && self.latest.receiver_count() > 0 {
                            self.refresh(true, self.turn().await).await;
                        }
                        due = wait(every);
                    }
                }
            }
        };
        stop.run_until_cancelled(looks).await;
    }

    /// Redeems a banked reset of a hub's account, then reads the hub again.
    /// Has the turn, so that a read under way does not overwrite what the
    /// redemption changes.
    async fn consume(
        &self,
        id: &str,
        account: &str,
        credit: &str,
        _turn: Turn,
    ) -> Result<Value, RpcError> {
        let settings = self.settings.get().current();
        let config = settings
            .usage_limit_sources
            .iter()
            .find(|(source, _)| {
                let source: &str = source.as_ref();
                source == id
            })
            .map(|(_, config)| config)
            .filter(|config| config.enabled && config.kind == UsageLimitSourceConfigKind::Cliproxy)
            .ok_or_else(|| fail(MISSING))?;
        let key = self.key(config).await.filter(|key| !key.is_empty());
        let key = key.ok_or_else(|| fail(missing_key(config)))?;
        let hub = self.hub(config.url.as_ref(), &key);
        let result = hub.consume(account, credit).await;
        let result = result.map_err(|detail| fail(&detail))?;
        // Without the last good reading: the one before is out of date.
        let fresh = self.read(id, config).await;
        let mut next = Vec::clone(&self.latest.borrow());
        for source in &mut next {
            if source["id"] == id {
                source.clone_from(&fresh);
            }
        }
        self.publish(next);
        Ok(result)
    }
}

#[async_trait]
impl LimitSources for Shared {
    async fn refresh(&self) {
        let turn = self.0.turn().await;
        let sources = Arc::clone(&self.0);
        // On its own: a caller that leaves does not stop a read halfway.
        let _ = tokio::spawn(async move { sources.refresh(false, turn).await }).await;
    }

    fn drivers(&self) -> watch::Receiver<BTreeSet<String>> {
        self.0.drivers.subscribe()
    }

    async fn consume_reset_credit(&self, payload: Value) -> Result<Value, RpcError> {
        let text = |key: &str| {
            let text = payload[key].as_str().map(js::trim);
            let text = text.filter(|text| !text.is_empty());
            text.map(str::to_owned)
                .ok_or_else(|| RpcError::Die(format!("Expected a non empty {key}.")))
        };
        let (id, account, credit) = (text("sourceId")?, text("accountId")?, text("creditId")?);
        let turn = self.0.turn().await;
        let sources = Arc::clone(&self.0);
        // On its own: it costs credit, and the sources have to hear of it.
        let done = tokio::spawn(async move { sources.consume(&id, &account, &credit, turn).await });
        done.await
            .map_err(|_| RpcError::Die("The reset ended unexpectedly.".to_owned()))?
    }
}

#[async_trait]
impl HubResets for Shared {
    async fn reset_at(
        &self,
        driver: &ProviderDriverKind,
        endpoint: &str,
        model: Option<&str>,
    ) -> Option<String> {
        // Only the hub at the instance's endpoint serves its turns.
        let there = || -> Vec<Value> {
            let latest = Arc::clone(&self.0.latest.borrow());
            { latest.iter() }
                .filter(|source| source["origin"] == endpoint)
                .cloned()
                .collect()
        };
        if there().is_empty() {
            return None;
        }
        // The pool usually ran out after the last read, which still shows room.
        let clock = Arc::clone(&self.0.env.get().clock);
        talia_prims::timeout(clock.as_ref(), RESET_READ, LimitSources::refresh(self)).await;
        reset::pool_reset_at(&there(), driver.as_str(), model, clock.now_millis())
    }
}

impl ConfigPart for Shared {
    /// The sources are not part of a snapshot: they arrive as events.
    fn current(&self, _: &ClientSession, _: &Value) -> Map<String, Value> {
        Map::new()
    }

    /// What is known now, then each change, for a client that asks.
    fn events(&self, _: &ClientSession, input: &Value) -> BoxStream<'static, Value> {
        if input["usageLimitSources"] != true {
            return stream::empty().boxed();
        }
        let mut changes = self.0.latest.subscribe();
        changes.mark_changed();
        let seen: Option<Arc<Vec<Value>>> = None;
        let events = stream::unfold((changes, seen), |(mut changes, seen)| async move {
            loop {
                changes.changed().await.ok()?;
                let sources = Arc::clone(&changes.borrow_and_update());
                if seen.as_ref() != Some(&sources) {
                    let event = json!({
                        "version": 1,
                        "type": "usageLimitSourcesUpdated",
                        "payload": { "sources": *sources },
                    });
                    return Some((event, (changes, Some(sources))));
                }
            }
        });
        events.boxed()
    }

    fn compactor(&self, _: &ClientSession, input: &Value) -> Option<Box<dyn ConfigCompactor>> {
        (input["checkStampDeltas"] == true)
            .then(|| Box::new(Stamps::default()) as Box<dyn ConfigCompactor>)
    }
}

/// For a client that asked for `checkStampDeltas`: a read that found nothing
/// new sends only when it was made.
#[derive(Default)]
struct Stamps(Option<Value>);

/// Whether two lists of sources differ in `checkedAt` alone.
fn same_but_checked(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Array(left), Value::Array(right)) => {
            left.len() == right.len() && left.iter().zip(right).all(|(l, r)| same_but_checked(l, r))
        }
        (Value::Object(left), Value::Object(right)) => {
            let others = |object: &Map<String, Value>| {
                object.keys().filter(|key| *key != "checkedAt").count()
            };
            others(left) == others(right)
                && left
                    .iter()
                    .filter(|(key, _)| *key != "checkedAt")
                    .all(|(key, l)| right.get(key).is_some_and(|r| same_but_checked(l, r)))
        }
        _ => left == right,
    }
}

/// `usageLimitSourceCheckStamps`, of lists that differ in `checkedAt` alone.
fn stamps(previous: &Value, next: &Value) -> Vec<Value> {
    let list = |value: &Value| value.as_array().cloned().unwrap_or_default();
    let (previous, next) = (list(previous), list(next));
    let pairs = previous.iter().zip(&next);
    pairs
        .filter_map(|(before, after)| {
            let accounts: Vec<Value> = list(&before["accounts"])
                .iter()
                .zip(&list(&after["accounts"]))
                .enumerate()
                .filter_map(|(index, (before, after))| {
                    let at = &after["usageLimits"]["checkedAt"];
                    (before["usageLimits"]["checkedAt"] != *at)
                        .then(|| json!({ "index": index, "id": after["id"], "checkedAt": at }))
                })
                .collect();
            let mut stamp = json!({ "id": after["id"] });
            let read_again = before["checkedAt"] != after["checkedAt"];
            if read_again {
                stamp["checkedAt"] = after["checkedAt"].clone();
            }
            if !accounts.is_empty() {
                stamp["accounts"] = accounts.into();
            } else if !read_again {
                return None;
            }
            Some(stamp)
        })
        .collect()
}

impl ConfigCompactor for Stamps {
    fn snapshot(&mut self, _: &mut Map<String, Value>) -> bool {
        false
    }

    fn event(&mut self, event: Value) -> Value {
        if event["type"] != "usageLimitSourcesUpdated" {
            return event;
        }
        let sources = event["payload"]["sources"].clone();
        match self.0.replace(sources.clone()) {
            Some(held) if same_but_checked(&held, &sources) => json!({
                "version": 1,
                "type": "checkStampsUpdated",
                "payload": { "usageLimitSources": stamps(&held, &sources) },
            }),
            _ => event,
        }
    }
}
