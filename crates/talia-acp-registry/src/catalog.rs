//! The registry's index as this server knows it: fetched when it is asked
//! about and older than a few minutes, and kept on disk for a day the network
//! is gone (`AcpRegistrySupport.ts`).

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use talia_claude_cli::Env;
use talia_claude_cli::executable::find_on_path;
use talia_contracts_rpc::AcpRegistryOperationErrorReason as Reason;
use talia_prims::{Clock, timeout};

use crate::fetch::{Body, Fetch};
use crate::index::{self, Distribution, Index, Unreadable};
use crate::refusal::Refusal;

/// The public registry.
pub const REGISTRY: &str = "https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json";
const MAX_BYTES: usize = 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(30);
/// How old an index a search is answered from, in milliseconds.
const SEARCH_MAX_AGE: i64 = 5 * 60 * 1000;
/// How old an index may be before the check of an installed agent asks for a
/// newer one, and how long it leaves a registry alone that did not answer.
const CHECK_MAX_AGE: i64 = 15 * 60 * 1000;
const FAILURE_PAUSE: i64 = 60 * 1000;
/// Older clients leave the limit out and take at most this many.
const SEARCH_LIMIT: u64 = 20;

#[derive(Default)]
struct Held {
    index: Option<Arc<Index>>,
    /// When it came from the network, for one that did.
    fetched_at: Option<i64>,
    /// When the network last did not give it, unless it has since.
    failed_at: Option<i64>,
}

pub struct Catalog {
    url: String,
    /// The last index that came, as it came.
    file: PathBuf,
    fetch: Arc<dyn Fetch>,
    clock: Arc<dyn Clock>,
    /// Never held across a wait: who has an index to hand is answered while
    /// another one is on its way.
    held: Mutex<Held>,
    /// One download at a time.
    fetching: tokio::sync::Mutex<()>,
    /// This computer as the index names it.
    platform: Option<String>,
}

fn unavailable(message: impl Into<String>) -> Refusal {
    Refusal::new(Reason::RegistryUnavailable, message)
}

fn decode(text: &str) -> Result<Index, Refusal> {
    index::decode(text).map_err(|error| {
        let message = match error {
            Unreadable::Json => "ACP Registry returned invalid JSON.",
            Unreadable::Shape(_) => "ACP Registry returned an invalid index.",
        };
        unavailable(message).because("SchemaError", error.to_string())
    })
}

/// The whole body, unless it is larger than the most an index may be.
async fn collect(mut body: Box<dyn Body>) -> Result<Vec<u8>, Refusal> {
    let mut all = Vec::new();
    loop {
        let chunk = body.chunk().await;
        let chunk = chunk.map_err(|_| unavailable("Could not read ACP Registry response body."))?;
        let Some(chunk) = chunk else {
            return Ok(all);
        };
        all.extend_from_slice(&chunk);
        if all.len() > MAX_BYTES {
            return Err(unavailable(format!(
                "ACP Registry index exceeds {MAX_BYTES} bytes."
            )));
        }
    }
}

impl Catalog {
    /// `caches` is the server's folder for what it can fetch again.
    #[must_use]
    pub fn new(
        url: impl Into<String>,
        caches: &std::path::Path,
        fetch: Arc<dyn Fetch>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            url: url.into(),
            file: caches.join("acp-registry").join("registry.json"),
            fetch,
            clock,
            held: Mutex::default(),
            fetching: tokio::sync::Mutex::default(),
            platform: index::platform(),
        }
    }

    /// For another computer than this one.
    #[must_use]
    pub fn on(mut self, platform: &str) -> Self {
        self.platform = Some(platform.to_owned());
        self
    }

    async fn download(&self) -> Result<(Index, String), Refusal> {
        let body = timeout(&*self.clock, TIMEOUT, self.fetch.get(&self.url))
            .await
            .ok_or_else(|| unavailable("Timed out fetching ACP Registry index."))?
            .map_err(|_| {
                unavailable(format!(
                    "Could not fetch ACP Registry index from {}.",
                    self.url
                ))
            })?;
        let bytes = timeout(&*self.clock, TIMEOUT, collect(body))
            .await
            .ok_or_else(|| unavailable("Timed out reading ACP Registry response body."))??;
        let text = String::from_utf8(bytes)
            .map_err(|_| unavailable("ACP Registry index is not valid UTF-8."))?;
        Ok((decode(&text)?, text))
    }

    /// Writes beside and renames, so a reader never sees half an index. A disk
    /// that refuses costs only the fallback.
    async fn keep(&self, text: String) {
        let file = self.file.clone();
        let written = tokio::task::spawn_blocking(move || -> std::io::Result<()> {
            let folder = file.parent().unwrap_or(&file);
            std::fs::create_dir_all(folder)?;
            let mut beside = tempfile::NamedTempFile::new_in(folder)?;
            std::io::Write::write_all(&mut beside, text.as_bytes())?;
            beside.persist(&file)?;
            Ok(())
        })
        .await;
        if !matches!(written, Ok(Ok(()))) {
            tracing::warn!("could not keep the ACP Registry index");
        }
    }

    async fn kept(&self) -> Option<Index> {
        let text = tokio::fs::read_to_string(&self.file).await.ok()?;
        decode(&text).ok()
    }

    fn held(&self) -> std::sync::MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The index held, if it came from the network less than `age` ago.
    fn younger_than(&self, age: i64) -> Option<Arc<Index>> {
        let now = self.clock.now_millis();
        let held = self.held();
        // A clock set back makes the stamp untrustworthy.
        let fresh = held
            .fetched_at
            .is_some_and(|at| (0..age).contains(&(now - at)));
        held.index.clone().filter(|_| fresh)
    }

    /// The index from the network. When it cannot be had, the last one that
    /// came is the answer. The caller holds `fetching`.
    async fn refreshed(&self) -> Result<Arc<Index>, Refusal> {
        match self.download().await {
            Ok((index, text)) => {
                self.keep(text).await;
                let index = Arc::new(index);
                let now = self.clock.now_millis();
                let mut held = self.held();
                held.index = Some(Arc::clone(&index));
                held.fetched_at = Some(now);
                held.failed_at = None;
                Ok(index)
            }
            Err(refusal) => {
                let now = self.clock.now_millis();
                let none = self.held().index.is_none();
                let kept = match none {
                    true => self.kept().await.map(Arc::new),
                    false => None,
                };
                let mut held = self.held();
                held.fetched_at = None;
                held.failed_at = Some(now);
                if held.index.is_none() {
                    held.index = kept;
                }
                held.index.clone().ok_or(refusal)
            }
        }
    }

    /// The index as the registry has it now.
    pub async fn latest(&self) -> Result<Arc<Index>, Refusal> {
        let _fetching = self.fetching.lock().await;
        self.refreshed().await
    }

    /// Any index there is: the one held, else the one on disk, else the
    /// network's.
    pub async fn loaded(&self) -> Result<Arc<Index>, Refusal> {
        let held = self.held().index.clone();
        if let Some(index) = held {
            return Ok(index);
        }
        if let Some(index) = self.kept().await {
            // A download that ended meanwhile wins.
            let mut held = self.held();
            return Ok(Arc::clone(
                held.index.get_or_insert_with(|| Arc::new(index)),
            ));
        }
        let _fetching = self.fetching.lock().await;
        let held = self.held().index.clone();
        match held {
            Some(index) => Ok(index),
            None => self.refreshed().await,
        }
    }

    async fn no_older_than(&self, age: i64) -> Result<Arc<Index>, Refusal> {
        if let Some(index) = self.younger_than(age) {
            return Ok(index);
        }
        let _fetching = self.fetching.lock().await;
        match self.younger_than(age) {
            Some(index) => Ok(index),
            None => self.refreshed().await,
        }
    }

    /// An index a few minutes old will do.
    pub async fn recent(&self) -> Result<Arc<Index>, Refusal> {
        self.no_older_than(SEARCH_MAX_AGE).await
    }

    /// Asks for a newer index, so that the check of an installed agent learns
    /// of its updates. A registry that did not answer is left alone for a
    /// while.
    pub async fn renew(&self) {
        let now = self.clock.now_millis();
        let failed_at = self.held().failed_at;
        if failed_at.is_some_and(|at| (0..FAILURE_PAUSE).contains(&(now - at))) {
            return;
        }
        let _ = self.no_older_than(CHECK_MAX_AGE).await;
    }

    /// The `AcpRegistrySearchResult`. An agent whose package manager is not on
    /// the `PATH` of `env` is left out.
    pub async fn search(
        &self,
        query: &str,
        limit: Option<u64>,
        env: &Env,
    ) -> Result<Value, Refusal> {
        let index = self.recent().await?;
        let limit = usize::try_from(limit.unwrap_or(SEARCH_LIMIT)).unwrap_or(usize::MAX);
        let found = index::search(&index, query, limit, self.platform.as_deref(), |manager| {
            find_on_path(manager, env).is_some()
        });
        let agents: Vec<Value> = found
            .into_iter()
            .map(|(agent, distribution)| {
                let verified =
                    matches!(distribution, Distribution::Binary(binary) if binary.sha256.is_some());
                json!({
                    "id": agent.id,
                    "name": agent.name,
                    "version": agent.version,
                    "description": agent.description,
                    "authors": agent.authors,
                    "license": agent.license,
                    "website": agent.website,
                    "repository": agent.repository,
                    "icon": agent.icon,
                    "distribution": distribution.kind().name(),
                    "integrity": if verified { "sha256" } else { "registry" },
                })
            })
            .collect();
        Ok(json!({"agents": agents}))
    }
}
