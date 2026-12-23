//! Keeping the price list: fetched once a day, saved beside the database
//! (`ensureRates` in `usage/UsageService.ts`).

use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use http_body_util::{BodyExt as _, Empty, Limited};
use hyper::Request;
use hyper::body::Bytes;
use hyper::header::{ACCEPT, USER_AGENT};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use serde_json::{Value, json};
use talia_contracts::TrimmedNonEmptyString;
use talia_contracts_rpc::{UsagePricing, UsagePricingStatus};
use talia_prims::{Clock, DateTimeUtc, timeout};

use crate::rates::Table;

const LIST: &str =
    "https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json";
/// The same file, for a network that has only the API.
const LIST_API: &str = "https://api.github.com/repos/BerriAI/litellm/contents/model_prices_and_context_window.json?ref=main";
const MAX_BYTES: usize = 64 * 1024 * 1024;
const FETCH_TIMEOUT: Duration = Duration::from_secs(10);
const GOOD_FOR: i64 = 24 * 60 * 60 * 1000;
/// The least time between two tries.
const BETWEEN: i64 = 60 * 1000;

/// Where the list comes from.
#[async_trait]
pub trait PriceSource: Send + Sync {
    /// The list, or `None` when it cannot be had.
    async fn fetch(&self, url: &str, accept: &str) -> Option<Value>;
}

type Pool = Client<HttpsConnector<HttpConnector>, Empty<Bytes>>;

/// The public list on GitHub.
#[derive(Default)]
pub(crate) struct Online(OnceLock<Option<Pool>>);

#[allow(
    deprecated,
    reason = "ring: aws-lc-rs is a C library that takes minutes to build"
)]
fn connect() -> Option<Pool> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let connector = HttpsConnectorBuilder::new()
        .with_provider_and_native_roots(provider)
        .map_err(|error| tracing::warn!(%error, "no TLS for the model prices"))
        .ok()?
        .https_only()
        .enable_http1()
        .build();
    Some(Client::builder(TokioExecutor::new()).build(connector))
}

#[async_trait]
impl PriceSource for Online {
    async fn fetch(&self, url: &str, accept: &str) -> Option<Value> {
        let pool = self.0.get_or_init(connect).as_ref()?;
        let request = Request::get(url)
            .header(ACCEPT, accept)
            // GitHub's API answers nobody without a name.
            .header(USER_AGENT, "talia")
            .body(Empty::new())
            .ok()?;
        let response = pool.request(request).await.ok()?;
        if !response.status().is_success() {
            return None;
        }
        let body = Limited::new(response.into_body(), MAX_BYTES);
        let body = body.collect().await.ok()?.to_bytes();
        serde_json::from_slice(&body).ok()
    }
}

struct State {
    table: Arc<Table>,
    fetched_at: Option<i64>,
    failed_at: Option<i64>,
    status: UsagePricingStatus,
    loaded: bool,
    /// A list was fetched by this run.
    fetched_here: bool,
}

pub(crate) struct Prices {
    source: Arc<dyn PriceSource>,
    clock: Arc<dyn Clock>,
    file: PathBuf,
    state: Mutex<State>,
    fetching: tokio::sync::Mutex<()>,
}

/// How much a list may have aged.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Age {
    Day,
    /// Asked for by name, or because a model is not in it.
    New,
}

impl Prices {
    pub(crate) fn new(source: Arc<dyn PriceSource>, clock: Arc<dyn Clock>, file: PathBuf) -> Self {
        Self {
            source,
            clock,
            file,
            state: Mutex::new(State {
                table: Arc::default(),
                fetched_at: None,
                failed_at: None,
                status: UsagePricingStatus::Unavailable,
                loaded: false,
                fetched_here: false,
            }),
            fetching: tokio::sync::Mutex::default(),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn table(&self) -> Arc<Table> {
        Arc::clone(&self.state().table)
    }

    pub(crate) fn describe(&self) -> Option<UsagePricing> {
        let state = self.state();
        Some(UsagePricing {
            status: state.status,
            source: TrimmedNonEmptyString::new(LIST).ok()?,
            fetched_at: state
                .fetched_at
                .and_then(DateTimeUtc::from_millis)
                .map(DateTimeUtc::format_iso),
            known_models: state.table.len() as u64,
        })
    }

    /// Whether a list was fetched since the server started.
    pub(crate) fn fetched_here(&self) -> bool {
        self.state().fetched_here
    }

    /// The list of the last run.
    pub(crate) async fn load(&self) {
        if self.state().loaded {
            return;
        }
        let file = self.file.clone();
        let read = tokio::task::spawn_blocking(move || {
            let saved: Value = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
            let table = Table::parse(&saved["document"]);
            (table.len() > 0).then_some((table, saved["fetchedAtMs"].as_i64()?))
        });
        let saved = read.await.ok().flatten();
        let mut state = self.state();
        if state.loaded {
            return;
        }
        state.loaded = true;
        if let Some((table, fetched_at)) = saved {
            state.table = Arc::new(table);
            state.fetched_at = Some(fetched_at);
            state.status = UsagePricingStatus::Cached;
        }
    }

    fn is_due(&self, age: Age) -> bool {
        let now = self.clock.now_millis();
        let state = self.state();
        let within = |at: Option<i64>, limit| at.is_some_and(|at| now - at < limit);
        let good_for = if age == Age::New { BETWEEN } else { GOOD_FOR };
        !within(state.fetched_at, good_for) && !within(state.failed_at, BETWEEN)
    }

    /// Sees to it that the list is no older than it may be. An old one is used
    /// while a new one is fetched.
    pub(crate) async fn ensure(self: &Arc<Self>, age: Age) {
        self.load().await;
        if !self.is_due(age) {
            return;
        }
        let prices = Arc::clone(self);
        let fetch = tokio::spawn(async move {
            let _turn = prices.fetching.lock().await;
            if prices.is_due(age) {
                prices.fetch().await;
            }
        });
        if age == Age::New || self.table().len() == 0 {
            // It goes on when nobody waits any more.
            let _ = fetch.await;
        }
    }

    async fn fetch(&self) {
        let now = self.clock.now_millis();
        let mut document = None;
        for (url, accept) in [
            (LIST, "application/json"),
            (LIST_API, "application/vnd.github.raw+json"),
        ] {
            let answer = timeout(&*self.clock, FETCH_TIMEOUT, self.source.fetch(url, accept)).await;
            document = answer.flatten().filter(|list| Table::parse(list).len() > 0);
            if document.is_some() {
                break;
            }
        }
        let Some(document) = document else {
            let mut state = self.state();
            state.failed_at = Some(self.clock.now_millis());
            if state.table.len() > 0 {
                state.status = UsagePricingStatus::Cached;
            }
            return;
        };
        {
            let mut state = self.state();
            state.table = Arc::new(Table::parse(&document));
            state.fetched_at = Some(now);
            state.failed_at = None;
            state.status = UsagePricingStatus::Fresh;
            state.fetched_here = true;
        }
        let file = self.file.clone();
        let save = tokio::task::spawn_blocking(move || {
            let text = json!({ "fetchedAtMs": now, "document": document }).to_string();
            let half = file.with_extension("json.new");
            std::fs::write(&half, text).and_then(|()| std::fs::rename(&half, &file))
        });
        if let Ok(Err(error)) = save.await {
            tracing::warn!(%error, "the model prices are not saved");
        }
    }
}
