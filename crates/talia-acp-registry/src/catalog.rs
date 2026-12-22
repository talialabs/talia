//! The registry's index as this server knows it: fetched when it is asked
//! about and older than a few minutes, and kept on disk for a day the network
//! is gone (`AcpRegistrySupport.ts`).

use std::path::PathBuf;
use std::sync::Arc;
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
/// Older clients leave the limit out and take at most this many.
const SEARCH_LIMIT: u64 = 20;

#[derive(Default)]
struct Held {
    index: Option<Arc<Index>>,
    /// When it came from the network, for one that did.
    fetched_at: Option<i64>,
}

pub struct Catalog {
    url: String,
    /// The last index that came, as it came.
    file: PathBuf,
    fetch: Arc<dyn Fetch>,
    clock: Arc<dyn Clock>,
    held: tokio::sync::Mutex<Held>,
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
            held: tokio::sync::Mutex::default(),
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

    /// The index from the network. When it cannot be had, the last one that
    /// came is the answer.
    async fn refreshed(&self, held: &mut Held) -> Result<Arc<Index>, Refusal> {
        match self.download().await {
            Ok((index, text)) => {
                self.keep(text).await;
                let index = Arc::new(index);
                held.index = Some(Arc::clone(&index));
                held.fetched_at = Some(self.clock.now_millis());
                Ok(index)
            }
            Err(refusal) => {
                held.fetched_at = None;
                if held.index.is_none() {
                    held.index = self.kept().await.map(Arc::new);
                }
                held.index.clone().ok_or(refusal)
            }
        }
    }

    /// The index as the registry has it now.
    pub async fn latest(&self) -> Result<Arc<Index>, Refusal> {
        let mut held = self.held.lock().await;
        self.refreshed(&mut held).await
    }

    /// Any index there is: the one held, else the one on disk, else the
    /// network's.
    pub async fn loaded(&self) -> Result<Arc<Index>, Refusal> {
        let mut held = self.held.lock().await;
        if held.index.is_none() {
            held.index = self.kept().await.map(Arc::new);
        }
        match &held.index {
            Some(index) => Ok(Arc::clone(index)),
            None => self.refreshed(&mut held).await,
        }
    }

    /// An index a few minutes old will do.
    pub async fn recent(&self) -> Result<Arc<Index>, Refusal> {
        let mut held = self.held.lock().await;
        let now = self.clock.now_millis();
        // A clock set back makes the stamp untrustworthy.
        if let (Some(index), Some(fetched_at)) = (&held.index, held.fetched_at)
            && (0..SEARCH_MAX_AGE).contains(&(now - fetched_at))
        {
            return Ok(Arc::clone(index));
        }
        self.refreshed(&mut held).await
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
