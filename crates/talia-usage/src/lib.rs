//! The Usage page (`usage/UsageService.ts`): what the accounts of Claude used,
//! read from the transcripts Claude Code keeps, by day or hour and by model,
//! with what it would cost on the API. An account is only read once the user
//! allowed it.

mod prices;
mod rates;
mod records;
mod scan;
mod summary;

use std::collections::{BTreeMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use base64::Engine as _;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use talia_app::{
    EnvironmentCapabilities, Feature, Need, Registry, RpcError, RpcRequest, ServerOptions, Want,
};
use talia_claude::settings as claude;
use talia_contracts::{
    NonBlankString, ProviderDriverKind, ProviderInstanceId, ProviderUsageAccess, ServerSettings,
    TrimmedNonEmptyString, lit,
};
use talia_contracts_rpc::{
    UsageAccessRequest, UsageProviderKind, UsageReadError, UsageReadErrorReason, UsageResolution,
    UsageSource, UsageSourceFingerprint, UsageSourceStatus, UsageSummaryInput,
};
use talia_kernel::{Env, SettingsReader};
use talia_prims::{DateTimeUtc, Zone};
use tokio::sync::OnceCell;

pub use prices::PriceSource;
use prices::{Age, Prices};
use rates::Table;
use scan::Library;
use summary::{Rules, Sum, Window};

const VERSION: u64 = 6;
const DRIVER: &str = "claudeAgent";
const DAY: i64 = 24 * 60 * 60 * 1000;
/// A transcript can have been written just before the first day began
/// somewhere.
const SLACK: i64 = DAY + DAY / 2;

/// Where the server runs.
pub struct Machine {
    /// The user's home, where `~` points.
    pub home: PathBuf,
    /// The variables an agent inherits.
    pub env: BTreeMap<OsString, OsString>,
    pub hostname: String,
}

impl Machine {
    fn real() -> Self {
        let hostname = std::fs::read_to_string("/proc/sys/kernel/hostname")
            .or_else(|_| std::fs::read_to_string("/etc/hostname"))
            .unwrap_or_default();
        Self {
            home: std::env::var_os("HOME").unwrap_or_default().into(),
            env: std::env::vars_os().collect(),
            hostname: match hostname.trim() {
                "" => "localhost".to_owned(),
                name => name.to_owned(),
            },
        }
    }
}

/// An account whose transcripts could be read.
struct Account {
    id: String,
    folder: PathBuf,
    access: Option<ProviderUsageAccess>,
}

pub struct Usage {
    env: Need<Env>,
    options: Need<ServerOptions>,
    settings: Want<dyn SettingsReader>,
    machine: Machine,
    source: Arc<dyn PriceSource>,
    prices: OnceCell<Arc<Prices>>,
    host_id: OnceCell<TrimmedNonEmptyString>,
    library: Arc<Mutex<Library>>,
}

fn die(error: impl std::fmt::Display) -> RpcError {
    RpcError::Die(error.to_string())
}

fn refused(detail: String) -> RpcError {
    let failure = TrimmedNonEmptyString::new(detail).map(|detail| UsageReadError {
        tag: lit::UsageReadError,
        reason: UsageReadErrorReason::InvalidWindow,
        detail,
        cause: None,
    });
    match failure.map(serde_json::to_value) {
        Ok(Ok(failure)) => RpcError::Fail(failure),
        _ => die("the refusal cannot be written"),
    }
}

/// The hours or days asked for, and when the first of them starts.
fn window(input: &UsageSummaryInput) -> Result<(Window, i64), RpcError> {
    let (since, until) = (input.since_day.as_str(), input.until_day.as_str());
    if since > until {
        return Err(refused(format!(
            "sinceDay '{since}' is after untilDay '{until}'"
        )));
    }
    let mut hours = None;
    if input.resolution.flatten() == Some(UsageResolution::Hour) {
        let instant = |text: &Option<Option<TrimmedNonEmptyString>>| {
            let text = text.as_ref()?.as_ref()?;
            DateTimeUtc::parse(text.as_str()).map(DateTimeUtc::millis)
        };
        let bounds = instant(&input.since_time).zip(instant(&input.until_time));
        let Some((from, to)) = bounds else {
            return Err(refused(
                "Hourly usage requires valid sinceTime and untilTime instants".to_owned(),
            ));
        };
        if to <= from || to - from > DAY {
            return Err(refused(
                "Hourly usage window must be greater than zero and at most 24 hours".to_owned(),
            ));
        }
        hours = Some((from, to));
    }
    let Some(start) = DateTimeUtc::parse(&format!("{since}T00:00:00Z")) else {
        return Err(refused(format!("sinceDay '{since}' is not a valid date")));
    };
    let window = Window {
        zone: Zone::named(input.time_zone.as_str()).unwrap_or_else(Zone::utc),
        since_day: since.to_owned(),
        until_day: until.to_owned(),
        hours,
    };
    Ok((window, hours.map_or(start.millis(), |(from, _)| from)))
}

/// The real path of a folder, or of the one it would be in.
fn resolved(folder: &Path) -> PathBuf {
    std::fs::canonicalize(folder).unwrap_or_else(|_| {
        let parent = folder.parent().and_then(|p| std::fs::canonicalize(p).ok());
        match (parent, folder.file_name()) {
            (Some(parent), Some(name)) => parent.join(name),
            _ => folder.to_owned(),
        }
    })
}

/// Which directory it is, wherever it is mounted.
fn volume(folder: &Path) -> String {
    use std::os::unix::fs::MetadataExt as _;
    std::fs::metadata(folder).map_or_else(
        |_| String::new(),
        |metadata| format!("{}:{}", metadata.dev(), metadata.ino()),
    )
}

/// Everything a reading needs, off the runtime.
struct Reading {
    window: Window,
    since: i64,
    rules: Rules,
    folders: Vec<PathBuf>,
    host_id: TrimmedNonEmptyString,
}

struct Read {
    folder: PathBuf,
    volume: String,
    found: scan::Folder,
}

impl Reading {
    fn read(&self, library: &mut Library) -> Vec<Read> {
        let mut seen = HashSet::new();
        self.folders
            .iter()
            .map(|folder| resolved(folder))
            .filter(|folder| seen.insert(folder.clone()))
            .map(|folder| Read {
                volume: volume(&folder),
                found: library.folder(&folder, self.since),
                folder,
            })
            .collect()
    }

    /// Whether the list may be too old to know a model that was used.
    fn lacks(&self, read: &[Read], table: &Table) -> bool {
        let mut asked = HashSet::new();
        read.iter()
            .flat_map(|read| read.found.files.iter().flat_map(|file| file.iter()))
            .any(|record| {
                let model = &*record.model;
                asked.insert(model.to_owned()) && {
                    let model = self.rules.aliases.get(model).map_or(model, String::as_str);
                    !self.rules.overrides.contains_key(model.trim()) && table.lacks(model)
                }
            })
    }

    fn sum(&self, read: &[Read], table: &Table) -> Option<(Vec<Value>, Vec<UsageSource>)> {
        let mut sum = Sum::new(&self.window, &self.rules, table);
        let mut sources = Vec::new();
        for Read {
            folder,
            volume,
            found,
        } in read
        {
            let path = folder.to_string_lossy();
            let mut scanned = 0;
            let mut sessions = HashSet::new();
            for file in &found.files {
                // A copy outside the window still tells which message it is.
                let mut any = false;
                for record in file.iter() {
                    any |= record.key.is_some() || self.window.holds(record.at);
                    if sum.add(record, &path) && !record.session.is_empty() {
                        sessions.insert(Arc::clone(&record.session));
                    }
                }
                scanned += u64::from(any);
            }
            let message = match (found.missing, found.unread) {
                (true, _) => Some("No transcript directory on this environment.".to_owned()),
                (false, 0) => None,
                (false, unread) => Some(format!(
                    "{unread} transcript path(s) could not be read; usage may be incomplete."
                )),
            };
            sources.push(UsageSource {
                fingerprint: UsageSourceFingerprint {
                    host_id: self.host_id.clone(),
                    provider: UsageProviderKind::Claude,
                    resolved_home_path: NonBlankString::new(path).ok()?,
                    volume_id: volume.clone(),
                    physical_source_id: None,
                },
                status: match (found.missing, found.unread) {
                    (true, _) if scanned == 0 => UsageSourceStatus::Missing,
                    (true, _) | (false, 0) => UsageSourceStatus::Ok,
                    _ => UsageSourceStatus::Partial,
                },
                scanned_files: scanned,
                skipped_files: 0,
                malformed_records: 0,
                distinct_sessions: sessions.len() as u64,
                message: message.and_then(|text| TrimmedNonEmptyString::new(text).ok()),
                refreshing: None,
            });
        }
        Some((sum.finish(), sources))
    }
}

/// `computeUsageSummaryRevision`.
fn revision(input: &UsageSummaryInput, buckets: &[Value]) -> Result<String, RpcError> {
    let payload = json!([
        VERSION,
        input.time_zone,
        input.since_day,
        input.until_day,
        input.resolution.flatten().unwrap_or(UsageResolution::Day),
        input.since_time.as_ref().and_then(Option::as_ref),
        input.until_time.as_ref().and_then(Option::as_ref),
        input.model_filter.as_ref().and_then(Option::as_ref),
        buckets,
    ]);
    let text = talia_json::to_string(&payload).map_err(die)?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(text)))
}

impl Usage {
    fn new(app: &mut Registry, machine: Machine, source: Arc<dyn PriceSource>) -> Arc<Self> {
        Arc::new(Self {
            env: app.needs(),
            options: app.needs(),
            settings: app.wants(),
            machine,
            source,
            prices: OnceCell::new(),
            host_id: OnceCell::new(),
            library: Arc::default(),
        })
    }

    async fn prices(&self) -> &Arc<Prices> {
        let make = || async {
            let file = self.options.get().state_dir.join("usage-model-rates.json");
            let clock = Arc::clone(&self.env.get().clock);
            Arc::new(Prices::new(Arc::clone(&self.source), clock, file))
        };
        self.prices.get_or_init(make).await
    }

    /// The name this machine's folders go by, the same for every server that
    /// shares the data folder.
    async fn host_id(&self) -> Result<TrimmedNonEmptyString, RpcError> {
        let make = || async {
            let given = self.machine.env.get(std::ffi::OsStr::new("T3CODE_HOST_ID"));
            let given = given.map(|id| id.to_string_lossy().trim().to_owned());
            let file = self.options.get().base_dir.join("usage-host-id");
            let hostname = self.machine.hostname.clone();
            let id = match given.filter(|id| !id.is_empty()) {
                Some(id) => id,
                None => tokio::task::spawn_blocking(move || {
                    if let Ok(mut new) = std::fs::File::create_new(&file) {
                        let written =
                            std::io::Write::write_all(&mut new, format!("{hostname}\n").as_bytes());
                        if let Err(error) = written {
                            tracing::warn!(%error, "the usage host id is not saved");
                        }
                    }
                    let saved = std::fs::read_to_string(&file).unwrap_or_default();
                    match saved.trim() {
                        "" => hostname,
                        id => id.to_owned(),
                    }
                })
                .await
                .unwrap_or_default(),
            };
            TrimmedNonEmptyString::new(id).map_err(die)
        };
        self.host_id.get_or_try_init(make).await.cloned()
    }

    /// The accounts of Claude that are on (`usageInstances`).
    fn accounts(&self, settings: Option<&ServerSettings>) -> Vec<Account> {
        let given = settings.map(|settings| &settings.provider_instances);
        let mut found: Vec<(String, Value, Option<ProviderUsageAccess>)> = given
            .into_iter()
            .flatten()
            .filter(|(_, instance)| {
                instance.driver.as_str() == DRIVER
                    && talia_rules::resolve_provider_instance_enabled(
                        DRIVER,
                        instance.enabled,
                        instance.config.as_ref(),
                    )
            })
            .filter_map(|(id, instance)| {
                let entry = serde_json::to_value(instance).ok()?;
                Some((id.as_str().to_owned(), entry, instance.usage_access))
            })
            .collect();
        if !given.is_some_and(|given| given.keys().any(|id| id.as_str() == DRIVER)) {
            found.push((DRIVER.to_owned(), Value::Null, None));
        }
        found
            .into_iter()
            .filter_map(|(id, entry, access)| {
                let (mut settings, variables) = claude::parse_instance(&entry).ok()?;
                // Only where the account lives is of interest, not its files.
                settings.enabled = false;
                let places = claude::Places {
                    home: self.machine.home.clone(),
                    managed: PathBuf::from("/etc/claude-code"),
                };
                let instance =
                    claude::Instance::new(settings, &variables, &self.machine.env, places);
                Some(Account {
                    id,
                    folder: instance.config_dir.join("projects"),
                    access,
                })
            })
            .collect()
    }

    fn requests(accounts: &[Account]) -> Vec<UsageAccessRequest> {
        accounts
            .iter()
            .filter(|account| account.access.is_none())
            .filter_map(|account| {
                Some(UsageAccessRequest {
                    instance_id: ProviderInstanceId::new(account.id.as_str()).ok()?,
                    driver: ProviderDriverKind::new(DRIVER).ok()?,
                    provider: UsageProviderKind::Claude,
                    paths: TrimmedNonEmptyString::new(account.folder.to_string_lossy())
                        .into_iter()
                        .collect(),
                })
            })
            .collect()
    }

    /// `server.getUsageSummary`.
    async fn summary(&self, request: RpcRequest) -> Result<Value, RpcError> {
        let mut input: UsageSummaryInput = serde_json::from_value(request.payload).map_err(die)?;
        input.model_filter = summary::canonical(input.model_filter.take().flatten()).map(Some);
        let (window, start) = window(&input)?;
        let started = self.env.get().clock.now_millis();
        let settings = self.settings.get().map(|settings| settings.current());
        let accounts = self.accounts(settings.as_deref());
        let folders: Vec<PathBuf> = accounts
            .iter()
            .filter(|account| account.access == Some(ProviderUsageAccess::Allowed))
            .map(|account| account.folder.clone())
            .collect();
        let rules = Rules {
            overrides: settings
                .as_deref()
                .map_or_else(Default::default, |settings| {
                    let prices = settings.usage_price_overrides.iter();
                    Table::overrides(prices.map(|(model, price)| (model.as_str(), price)))
                }),
            aliases: settings
                .as_deref()
                .map_or_else(Default::default, |settings| {
                    let aliases = settings.usage_model_aliases.iter();
                    Rules::aliases(aliases.map(|(model, name)| (model.as_str(), name.as_str())))
                }),
            filter: input.model_filter.clone().flatten(),
        };
        let reading = Arc::new(Reading {
            window,
            since: start - SLACK,
            rules,
            host_id: self.host_id().await?,
            folders,
        });

        let prices = self.prices().await;
        // Nobody allowed anything yet: there is nothing to price.
        let wanted = !reading.folders.is_empty();
        let read = {
            let (reading, library) = (Arc::clone(&reading), Arc::clone(&self.library));
            tokio::task::spawn_blocking(move || {
                let mut library = library.lock().unwrap_or_else(PoisonError::into_inner);
                reading.read(&mut library)
            })
        };
        let listed = async {
            match wanted {
                true => prices.ensure(Age::Day).await,
                false => prices.load().await,
            }
        };
        let (read, ()) = tokio::join!(read, listed);
        let read = read.map_err(die)?;
        if wanted && reading.lacks(&read, &prices.table()) {
            prices.ensure(Age::New).await;
        }
        let (table, pricing) = (prices.table(), prices.describe());
        let summed = tokio::task::spawn_blocking(move || reading.sum(&read, &table));
        let (buckets, sources) = summed
            .await
            .map_err(die)?
            .ok_or_else(|| die("a transcript folder has no name"))?;

        let revision = revision(&input, &buckets)?;
        let same = input.if_revision.as_ref().and_then(Option::as_ref);
        let same = same.is_some_and(|known| known.as_str() == revision);
        let now = self.env.get().clock.now_millis();
        let mut answer = json!({
            "contractVersion": VERSION,
            "readAt": DateTimeUtc::from_millis(now).map(DateTimeUtc::format_iso),
            "timeZone": input.time_zone,
            "sinceDay": input.since_day,
            "untilDay": input.until_day,
            "buckets": if same { Vec::new() } else { buckets },
            "sources": sources,
            "pricing": pricing,
            "scanDurationMs": (now - started).max(0),
        });
        if let Some(Some(filter)) = &input.model_filter {
            answer["modelFilter"] = json!(filter);
        }
        answer["accessRequests"] = json!(Self::requests(&accounts));
        answer["revision"] = json!(revision);
        if same {
            answer["notModified"] = json!(true);
        }
        Ok(answer)
    }

    /// `server.refreshUsageRates`.
    async fn refresh(&self) -> Result<Value, RpcError> {
        let prices = self.prices().await;
        prices.ensure(Age::New).await;
        serde_json::to_value(prices.describe()).map_err(die)
    }
}

/// `server.getUsageSummary` and `server.refreshUsageRates`.
pub struct UsageFeature {
    parts: Mutex<Option<(Machine, Arc<dyn PriceSource>)>>,
}

impl Default for UsageFeature {
    fn default() -> Self {
        Self::new(Machine::real(), Arc::new(prices::Online::default()))
    }
}

impl UsageFeature {
    pub fn new(machine: Machine, source: Arc<dyn PriceSource>) -> Self {
        Self {
            parts: Mutex::new(Some((machine, source))),
        }
    }
}

impl Feature for UsageFeature {
    fn name(&self) -> &'static str {
        "usage"
    }

    fn register(&self, app: &mut Registry) {
        app.slot::<EnvironmentCapabilities>()
            .announce(&["usagePriceOverrides", "usageModelAliases"]);
        let parts = self
            .parts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let Some((machine, source)) = parts else {
            return;
        };
        let usage = Usage::new(app, machine, source);
        let service = Arc::clone(&usage);
        app.unary("server.getUsageSummary", move |request| {
            let usage = Arc::clone(&service);
            async move { usage.summary(request).await }
        });
        app.unary("server.refreshUsageRates", move |_| {
            let usage = Arc::clone(&usage);
            async move { usage.refresh().await }
        });
    }
}
