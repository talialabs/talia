//! The models Claude instances offer, shared by their sessions and by whoever
//! checks their CLIs: the manifest this build ships or a newer downloaded one
//! (the service in `provider/ModelManifest.ts`), and the ids each instance's
//! CLI names for them (`ClaudeCodeModelRoutes.ts`).

use std::collections::HashMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use serde_json::{Map, Value, json};
use talia_prims::{Clock, SystemClock, timeout};
use tokio::sync::watch;

use crate::catalog::{Catalog, Listed};
use crate::compatibility;
use crate::manifest::{self, Manifest};
use crate::online::{self, ManifestSource, Nobody, Online};
use crate::provider_catalog::ProviderCatalog;
use crate::settings;

const TTL: i64 = 60 * 60 * 1000;
/// For somebody who looks at the model list.
const ON_DEMAND_TTL: i64 = 5 * 60 * 1000;
/// The least time after a try, so that a machine without a network does not
/// wait at every check.
const RETRY: i64 = 5 * 60 * 1000;
const FETCH_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a turn waits for the first check of its instance's CLI.
const FIRST_PROBE: Duration = Duration::from_secs(120);

/// What the service needs from the server, asked for when first used.
pub struct Place {
    /// Where the downloaded manifest is kept.
    pub cache: Option<PathBuf>,
    pub clock: Arc<dyn Clock>,
    /// `enableProviderUpdateChecks`: off, nothing is downloaded.
    pub checks: Box<dyn Fn() -> bool + Send + Sync>,
}

struct State {
    manifest: Arc<Manifest>,
    fetched_at: Option<i64>,
    tried_at: Option<i64>,
}

struct Book {
    place: Place,
    state: Mutex<State>,
}

type MakePlace = Box<dyn Fn() -> Place + Send + Sync>;

pub struct ClaudeModels {
    source: Arc<dyn ManifestSource>,
    place: MakePlace,
    book: OnceLock<Book>,
    /// One download at a time.
    fetching: tokio::sync::Mutex<()>,
    routes: Mutex<HashMap<String, Arc<Routes>>>,
    /// Somebody checks the CLIs, so turns wait for the first check.
    probed: AtomicBool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The manifest of the last run, unless this build's is newer.
fn load(cache: &Path) -> Option<(Manifest, i64)> {
    let size = std::fs::metadata(cache).ok()?.len();
    if size > online::MAX_BYTES as u64 {
        return None;
    }
    let value: Value = serde_json::from_slice(&std::fs::read(cache).ok()?).ok()?;
    let fetched_at = value["fetchedAtMs"].as_f64()? as i64;
    let manifest = manifest::decode(&value["manifest"])?;
    (manifest.updated_at_ms >= manifest::bundled().updated_at_ms).then_some((manifest, fetched_at))
}

fn save(cache: &Path, fetched_at: i64, manifest: &Value) -> std::io::Result<()> {
    let folder = cache.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(folder)?;
    let text = talia_json::stringify(&json!({"fetchedAtMs": fetched_at, "manifest": manifest}));
    let mut file = tempfile::NamedTempFile::new_in(folder)?;
    file.write_all(text.as_bytes())?;
    file.persist(cache).map_err(|error| error.error)?;
    Ok(())
}

impl ClaudeModels {
    pub fn new(
        source: Arc<dyn ManifestSource>,
        place: impl Fn() -> Place + Send + Sync + 'static,
    ) -> Self {
        Self {
            source,
            place: Box::new(place),
            book: OnceLock::new(),
            fetching: tokio::sync::Mutex::default(),
            routes: Mutex::default(),
            probed: AtomicBool::new(false),
        }
    }

    /// The server's: upstream's address, or what the environment says instead.
    pub fn downloading(place: impl Fn() -> Place + Send + Sync + 'static) -> Self {
        let source: Arc<dyn ManifestSource> = match std::env::var(online::OVERRIDE) {
            Ok(url) if url.is_empty() => Arc::new(Nobody),
            Ok(url) => Arc::new(Online::new(url)),
            Err(_) => Arc::new(Online::new(online::URL)),
        };
        Self::new(source, place)
    }

    /// Only what this build ships: for a user that is given no other.
    pub fn bundled() -> Self {
        Self::new(Arc::new(Nobody), || Place {
            cache: None,
            clock: Arc::new(SystemClock::new()),
            checks: Box::new(|| false),
        })
    }

    fn book(&self) -> &Book {
        self.book.get_or_init(|| {
            let place = (self.place)();
            let saved = place.cache.as_deref().and_then(load);
            let (manifest, fetched_at) = match saved {
                Some((manifest, fetched_at)) => (Arc::new(manifest), Some(fetched_at)),
                None => (Arc::clone(manifest::bundled()), None),
            };
            Book {
                place,
                state: Mutex::new(State {
                    manifest,
                    fetched_at,
                    tried_at: None,
                }),
            }
        })
    }

    /// The manifest as it is. Never waits for the network.
    pub fn manifest(&self) -> Arc<Manifest> {
        Arc::clone(&lock(&self.book().state).manifest)
    }

    /// What [`Self::manifest`] says of the models that `driver` lists itself.
    /// `None` when it says nothing of them.
    pub fn provider_catalog(&self, driver: &str) -> Option<ProviderCatalog> {
        let now = self.book().place.clock.now_millis();
        self.manifest()
            .drivers
            .get(driver)
            .map(|models| models.at(now))
    }

    /// `providerCompatibility`: what [`Self::manifest`], or this build's where
    /// it says nothing, says of a version of `driver`'s program.
    pub fn compatibility(&self, driver: &str, version: Option<&str>) -> Option<Value> {
        compatibility::resolve(&self.manifest().policies, driver, version)
            .or_else(|| compatibility::resolve(&manifest::bundled().policies, driver, version))
    }

    /// `applyProviderCompatibility`: writes the rating into a snapshot.
    pub fn rate(&self, snapshot: &mut Value) {
        compatibility::apply(snapshot, |driver, version| {
            self.compatibility(driver, version)
        });
    }

    /// Claude's models in [`Self::manifest`].
    pub fn catalog(&self) -> Catalog {
        Catalog::of(self.manifest().listed())
    }

    /// Downloads the manifest if the one at hand is an hour old.
    pub async fn refresh(&self) -> Arc<Manifest> {
        self.refreshed(false, TTL).await
    }

    /// For somebody who looks at the model list: five minutes are old.
    pub async fn refresh_on_demand(&self) -> Arc<Manifest> {
        self.refreshed(false, ON_DEMAND_TTL).await
    }

    /// After an update or when asked to read everything again.
    pub async fn force_refresh(&self) -> Arc<Manifest> {
        self.refreshed(true, TTL).await
    }

    async fn refreshed(&self, force: bool, ttl: i64) -> Arc<Manifest> {
        let _one = self.fetching.lock().await;
        let book = self.book();
        let now = book.place.clock.now_millis();
        {
            let state = lock(&book.state);
            // A time in the future is over, after a clock that was set back.
            let within = |since: Option<i64>, window| {
                since.is_some_and(|since| now >= since && now - since < window)
            };
            let fresh = within(state.fetched_at, ttl) || within(state.tried_at, RETRY);
            if !force && fresh {
                return Arc::clone(&state.manifest);
            }
        }
        if !(book.place.checks)() {
            return self.manifest();
        }
        lock(&book.state).tried_at = Some(now);
        let clock = book.place.clock.as_ref();
        let body = timeout(clock, FETCH_TIMEOUT, self.source.fetch()).await;
        let value = body.flatten().and_then(|body| {
            // `Response.json` drops a byte order mark.
            let body = body.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&body);
            serde_json::from_slice::<Value>(body).ok()
        });
        let fetched = value.and_then(|value| Some((manifest::decode(&value)?, value)));
        let Some((fetched, value)) = fetched else {
            return self.manifest();
        };
        {
            let mut state = lock(&book.state);
            // An older one is a stale copy at the download's end.
            if fetched.updated_at_ms < state.manifest.updated_at_ms {
                return Arc::clone(&state.manifest);
            }
            state.manifest = Arc::new(fetched);
            state.fetched_at = Some(now);
        }
        if let Some(cache) = book.place.cache.clone() {
            let saved = tokio::task::spawn_blocking(move || save(&cache, now, &value)).await;
            if let Ok(Err(error)) = saved {
                tracing::warn!(%error, "the model manifest was not kept");
            }
        }
        self.manifest()
    }

    /// The routes of an instance.
    pub fn routes(&self, instance: &str) -> Arc<Routes> {
        let mut routes = lock(&self.routes);
        Arc::clone(routes.entry(instance.to_owned()).or_default())
    }

    /// Says that every instance's CLI is checked, so that a turn may wait for
    /// the first check.
    pub fn expect_probes(&self) {
        self.probed.store(true, Ordering::Release);
    }

    /// Waits until the first check of `instance` has ended, two minutes at the
    /// most.
    pub async fn first_probe(&self, instance: &str) {
        if !self.probed.load(Ordering::Acquire) {
            return;
        }
        let routes = self.routes(instance);
        let mut settled = routes.settled.subscribe();
        let clock = Arc::clone(&self.book().place.clock);
        let ended = settled.wait_for(|settled| *settled);
        let _ = timeout(clock.as_ref(), FIRST_PROBE, ended).await;
        // One that took so long counts as ended, so that nothing waits again.
        routes.settle();
    }
}

impl std::fmt::Debug for ClaudeModels {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ClaudeModels")
    }
}

impl Manifest {
    /// Claude's models: its own, or this build's if it says nothing of them.
    pub fn listed(&self) -> &[Listed] {
        match &self.claude {
            Some(own) => own,
            None => crate::catalog::listed(),
        }
    }
}

/// What the CLI of an instance listed, and under which model settings.
struct Reported {
    models: Vec<Value>,
    /// `None` when the settings could not be told, and no routes apply.
    key: Option<String>,
}

/// `makeClaudeCodeModelRoutes`.
#[derive(Default)]
pub struct Routes {
    reported: Mutex<Option<Reported>>,
    settled: watch::Sender<bool>,
}

impl Routes {
    /// Takes the model list of a check that went through. `key` are the model
    /// settings it ran under ([`settings::model_settings_key`]).
    pub fn record(&self, models: Vec<Value>, key: Option<String>) {
        *lock(&self.reported) = Some(Reported { models, key });
    }

    /// The first check has ended, however it went.
    pub fn settle(&self) {
        self.settled.send_replace(true);
    }

    /// `base` with the CLI's ids, where `key` gives the model settings of the
    /// check: project settings can point an alias at another model. `None` when
    /// `base` stands.
    pub fn apply(
        &self,
        base: &Catalog,
        launch: Option<&Map<String, Value>>,
        key: impl FnOnce() -> Option<String>,
    ) -> Option<Catalog> {
        // Launch arguments that name a model have the last word.
        if launch.is_some_and(settings::names_a_model) {
            return None;
        }
        let (routed, probed) = {
            let reported = lock(&self.reported);
            let reported = reported.as_ref()?;
            (base.with_routes(&reported.models)?, reported.key.clone()?)
        };
        (key()? == probed).then_some(routed)
    }
}
