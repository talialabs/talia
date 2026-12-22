//! The standalone trackers as Settings manages them
//! (`IssueTrackerConnections.ts`): one credential per tracker account in the
//! secret store, and the per-project binding that puts an account's scope
//! beside the project's git-host issues. A tracker's first account has no id;
//! each added one gets its own. Disconnecting an account clears the bindings
//! that pointed at it.
//!
//! This is where a key comes in. It is handed to the tracker to be vetted and
//! to [`Credentials`] to be stored, and no answer or error built here holds it.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use futures_util::stream::{self, StreamExt, TryStreamExt};
use indexmap::IndexMap;
use serde::Serialize;
use serde_json::{Map, Value, json};
use talia_contracts_rpc::{
    IssueTrackerBindProjectInput, IssueTrackerConnectInput, IssueTrackerProjectBinding,
};
use talia_prims::{Clock, DateTimeUtc, UuidSource};
use talia_store::Store;

use crate::secrets::{Credential, Credentials, Token};
use crate::standalone::{Descriptor, ScopeOption, StandaloneTracker};
use crate::tracker::{Reason, TrackerError};
use crate::tracker_store::{self, ProjectBinding};

const CONCURRENCY: usize = 4;

/// `IssueTrackerConnectionError`.
#[derive(Clone, Debug, thiserror::Error)]
#[error("{detail}")]
pub struct ConnectionError {
    tracker: String,
    reason: &'static str,
    detail: String,
    /// What the tracker's own error said, without the key in it.
    cause: Option<String>,
}

impl ConnectionError {
    fn new(tracker: &str, reason: &'static str, detail: impl Into<String>) -> Self {
        Self {
            tracker: tracker.to_owned(),
            reason,
            detail: detail.into(),
            cause: None,
        }
    }

    fn failed(tracker: &str, detail: impl Into<String>) -> Self {
        Self::new(tracker, "failed", detail)
    }

    /// The error as the client reads it.
    #[must_use]
    pub fn to_value(&self) -> Value {
        let mut value = Map::new();
        value.insert("_tag".into(), json!("IssueTrackerConnectionError"));
        value.insert("tracker".into(), json!(self.tracker));
        value.insert("reason".into(), json!(self.reason));
        value.insert("detail".into(), json!(self.detail));
        if let Some(cause) = &self.cause {
            let cause = json!({ "name": "IssueTrackerError", "message": cause });
            value.insert("cause".into(), cause);
        }
        Value::Object(value)
    }
}

/// `IssueTrackerConnection`: one account of a tracker as the settings page
/// sees it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Connection {
    #[serde(flatten)]
    descriptor: &'static Descriptor,
    #[serde(skip_serializing_if = "Option::is_none")]
    account_id: Option<String>,
    connected: bool,
    account: Option<String>,
    detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    workspace: Option<String>,
    scopes: Vec<ScopeOption>,
    /// The values beside the key, which are not secret.
    #[serde(skip_serializing_if = "Option::is_none")]
    fields: Option<IndexMap<String, String>>,
}

impl Connection {
    fn disconnected(descriptor: &'static Descriptor, account: Option<&str>) -> Self {
        Self {
            descriptor,
            account_id: account.map(ToOwned::to_owned),
            connected: false,
            account: None,
            detail: None,
            workspace: None,
            scopes: Vec::new(),
            fields: None,
        }
    }
}

/// The answers of `reads`, a few asked at a time, in their order.
async fn all<T>(
    reads: Vec<impl Future<Output = Result<T, ConnectionError>>>,
) -> Result<Vec<T>, ConnectionError> {
    stream::iter(reads)
        .buffered(CONCURRENCY)
        .try_collect()
        .await
}

/// `trackerDetail` of a refusal, without the key.
fn shown(credential: &Credential, error: &TrackerError) -> String {
    credential.scrub(&error.shown())
}

pub struct Connections {
    trackers: Vec<Arc<dyn StandaloneTracker>>,
    credentials: Credentials,
    store: Store,
    clock: Arc<dyn Clock>,
    uuids: Arc<dyn UuidSource>,
    /// Account checks, credential writes and removals run one at a time, so a
    /// removal cannot land between a check and the write that relied on it.
    lock: tokio::sync::Mutex<()>,
    /// First accounts have no row, so their disconnects are counted to reject a
    /// key that was being checked meanwhile.
    disconnects: Mutex<HashMap<&'static str, u64>>,
}

impl Connections {
    #[must_use]
    pub fn new(
        trackers: Vec<Arc<dyn StandaloneTracker>>,
        credentials: Credentials,
        store: Store,
        clock: Arc<dyn Clock>,
        uuids: Arc<dyn UuidSource>,
    ) -> Arc<Self> {
        Arc::new(Self {
            trackers,
            credentials,
            store,
            clock,
            uuids,
            lock: tokio::sync::Mutex::default(),
            disconnects: Mutex::default(),
        })
    }

    fn tracker(&self, kind: &str) -> Result<Arc<dyn StandaloneTracker>, ConnectionError> {
        let mut known = self.trackers.iter();
        let found = known.find(|tracker| tracker.descriptor().tracker == kind);
        found.cloned().ok_or_else(|| {
            ConnectionError::new(
                kind,
                "unknown-tracker",
                "This server has no such issue tracker.",
            )
        })
    }

    /// The kind an error about no tracker in particular is filed under.
    fn any_tracker(&self) -> &'static str {
        let first = self.trackers.first();
        first.map_or("none", |tracker| tracker.descriptor().tracker)
    }

    fn disconnected_times(&self, kind: &str) -> u64 {
        let counts = self
            .disconnects
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        counts.get(kind).copied().unwrap_or(0)
    }

    async fn saved(&self, tracker: &str) -> Result<Vec<(String, String)>, ConnectionError> {
        tracker_store::accounts(&self.store)
            .await
            .map_err(|_| ConnectionError::failed(tracker, "The saved accounts could not be read."))
    }

    async fn require_account(
        &self,
        tracker: &str,
        account: Option<&str>,
    ) -> Result<Option<String>, ConnectionError> {
        let Some(account) = account else {
            return Ok(None);
        };
        let saved = self.saved(tracker).await?;
        if saved
            .iter()
            .any(|(kind, id)| kind == tracker && id == account)
        {
            return Ok(Some(account.to_owned()));
        }
        Err(ConnectionError::failed(
            tracker,
            "This account is not saved on the server.",
        ))
    }

    async fn stored(
        &self,
        tracker: &str,
        account: Option<&str>,
    ) -> Result<Option<Credential>, ConnectionError> {
        self.credentials.get(tracker, account).await.map_err(|_| {
            ConnectionError::failed(tracker, "The stored credential could not be read.")
        })
    }

    /// One account with its stored credential asked about; a refusal is status,
    /// not a failure.
    async fn current(
        &self,
        tracker: Arc<dyn StandaloneTracker>,
        account: Option<String>,
    ) -> Result<Connection, ConnectionError> {
        let descriptor = tracker.descriptor();
        let account = account.as_deref();
        let Some(credential) = self.stored(descriptor.tracker, account).await? else {
            return Ok(Connection::disconnected(descriptor, account));
        };
        let mut connection = Connection::disconnected(descriptor, account);
        connection.connected = true;
        match tracker.probe(&credential).await {
            Ok(probe) => {
                connection.account = Some(probe.account);
                connection.workspace = probe.workspace;
                connection.scopes = probe.scopes;
            }
            Err(refused) => connection.detail = Some(shown(&credential, &refused.error)),
        }
        connection.fields = Some(credential.fields);
        Ok(connection)
    }

    /// `issueTrackers.list`.
    pub async fn list(&self) -> Result<Value, ConnectionError> {
        let trackers = async {
            let mut reads = Vec::new();
            for tracker in &self.trackers {
                reads.push(self.current(Arc::clone(tracker), None));
            }
            all(reads).await
        };
        let accounts = async {
            let mut reads = Vec::new();
            for (kind, account) in self.saved(self.any_tracker()).await? {
                if let Ok(tracker) = self.tracker(&kind) {
                    reads.push(self.current(tracker, Some(account)));
                }
            }
            all(reads).await
        };
        let bindings = async {
            tracker_store::bindings(&self.store, None)
                .await
                .map_err(|_| {
                    ConnectionError::failed(
                        self.any_tracker(),
                        "The project bindings could not be read.",
                    )
                })
        };
        let (trackers, accounts, bindings) = tokio::try_join!(trackers, accounts, bindings)?;
        let (added, first): (IndexMap<_, _>, IndexMap<_, _>) = bindings
            .into_iter()
            .partition(|(_, binding)| binding.account_id.is_some());
        Ok(json!({
            "trackers": trackers,
            "accounts": accounts,
            "bindings": first,
            "accountBindings": added,
        }))
    }

    /// `issueTrackers.connect`: stores a key only when its tracker accepts it.
    /// Without one, removes the stored key and unbinds every project that
    /// pointed at the account.
    ///
    /// The writes run on their own task, so that a client that goes away cannot
    /// leave one half done.
    pub async fn connect(
        self: &Arc<Self>,
        input: IssueTrackerConnectInput,
    ) -> Result<Value, ConnectionError> {
        let asked = input.tracker.as_str();
        let tracker = self.tracker(asked)?;
        let kind = tracker.descriptor().tracker;
        let add = input.add_account.flatten() == Some(true);
        let account = input.account_id.flatten().map(|id| id.as_str().to_owned());
        let Some(token) = input.token else {
            if add {
                return Err(ConnectionError::failed(
                    asked,
                    "A new account needs a credential.",
                ));
            }
            let this = Arc::clone(self);
            return finished(kind, async move {
                let _held = this.lock.lock().await;
                let account = this.require_account(kind, account.as_deref()).await?;
                this.disconnect(tracker, account.as_deref()).await
            })
            .await;
        };
        let given = input.fields.flatten().unwrap_or_default();
        let wanted = tracker.descriptor().credential.fields;
        let mut fields = IndexMap::new();
        for field in wanted {
            let value = given.iter().find(|(key, _)| key.as_str() == field.key);
            let Some((_, value)) = value else {
                return Err(ConnectionError::new(
                    asked,
                    "rejected",
                    format!(
                        "{} needs its {} too.",
                        tracker.descriptor().display_name,
                        field.label.to_lowercase()
                    ),
                ));
            };
            fields.insert(field.key.to_owned(), value.as_str().to_owned());
        }
        let credential = Credential {
            token: Token::new(token.as_str()),
            fields,
        };
        let seen = (account.is_none() && !add).then(|| self.disconnected_times(kind));
        // The tracker is asked before the lock, so a slow answer never holds up
        // other settings.
        let probe = tracker.probe(&credential).await.map_err(|refused| {
            let reason = match refused.error.reason {
                Reason::Unauthenticated => "rejected",
                _ => "failed",
            };
            let said = format!(
                "{kind} failed in {}: {}",
                refused.operation, refused.error.detail
            );
            ConnectionError {
                cause: Some(credential.scrub(&said)),
                ..ConnectionError::new(asked, reason, shown(&credential, &refused.error))
            }
        })?;
        let this = Arc::clone(self);
        let kept = credential.clone();
        let account = finished(kind, async move {
            let _held = this.lock.lock().await;
            let account = match add {
                true => Some(this.uuids.v4()),
                false => this.require_account(kind, account.as_deref()).await?,
            };
            if seen.is_some_and(|seen| this.disconnected_times(kind) != seen) {
                return Err(ConnectionError::failed(
                    kind,
                    "This account was disconnected while checking the credential.",
                ));
            }
            if this.held_elsewhere(kind, account.as_deref(), &kept).await? {
                return Err(ConnectionError::failed(
                    kind,
                    "This credential is already connected as another account.",
                ));
            }
            this.store(kind, account.as_deref(), add, &kept).await?;
            Ok(account)
        })
        .await?;
        let connection = Connection {
            descriptor: tracker.descriptor(),
            account_id: account,
            connected: true,
            account: Some(probe.account),
            detail: None,
            workspace: probe.workspace,
            scopes: probe.scopes,
            fields: Some(credential.fields),
        };
        Ok(json!(connection))
    }

    async fn store(
        &self,
        kind: &str,
        account: Option<&str>,
        added: bool,
        credential: &Credential,
    ) -> Result<(), ConnectionError> {
        self.credentials
            .set(kind, account, credential)
            .await
            .map_err(|_| ConnectionError::failed(kind, "The credential could not be stored."))?;
        let Some(account) = account.filter(|_| added) else {
            return Ok(());
        };
        let created = DateTimeUtc::now(self.clock.as_ref()).format_iso();
        let saved = tracker_store::add_account(&self.store, kind, account, created).await;
        if saved.is_err() {
            // Without its row nothing would ever read or remove the file.
            let _ = self.credentials.remove(kind, Some(account)).await;
            return Err(ConnectionError::failed(
                kind,
                "The account could not be saved.",
            ));
        }
        Ok(())
    }

    /// Whether another of the tracker's accounts already holds this exact
    /// credential.
    async fn held_elsewhere(
        &self,
        kind: &str,
        account: Option<&str>,
        credential: &Credential,
    ) -> Result<bool, ConnectionError> {
        let saved = self.saved(kind).await?;
        let added = saved
            .iter()
            .filter(|(tracker, _)| tracker == kind)
            .map(|(_, id)| Some(id.as_str()));
        let others = std::iter::once(None)
            .chain(added)
            .filter(|other| *other != account);
        for other in others {
            if self.stored(kind, other).await?.as_ref() == Some(credential) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    async fn disconnect(
        &self,
        tracker: Arc<dyn StandaloneTracker>,
        account: Option<&str>,
    ) -> Result<Value, ConnectionError> {
        let descriptor = tracker.descriptor();
        let kind = descriptor.tracker;
        let previous = self.credentials.get(kind, account).await.ok().flatten();
        self.credentials
            .remove(kind, account)
            .await
            .map_err(|_| ConnectionError::failed(kind, "The credential could not be removed."))?;
        // Bindings to an account nobody is signed into would only produce errors
        // in every listing.
        if tracker_store::remove_account(&self.store, kind, account)
            .await
            .is_err()
        {
            if let Some(previous) = previous
                && self
                    .credentials
                    .set(kind, account, &previous)
                    .await
                    .is_err()
            {
                return Err(ConnectionError::failed(
                    kind,
                    "Could not clear project bindings or restore the credential. \
                     Reconnect this account.",
                ));
            }
            return Err(ConnectionError::failed(
                kind,
                "The project bindings could not be cleared.",
            ));
        }
        if account.is_none() {
            let mut counts = self
                .disconnects
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            *counts.entry(kind).or_insert(0) += 1;
        }
        Ok(json!(Connection::disconnected(descriptor, account)))
    }

    /// `issueTrackers.bindProject`.
    pub async fn bind_project(
        &self,
        input: IssueTrackerBindProjectInput,
    ) -> Result<Value, ConnectionError> {
        let _held = self.lock.lock().await;
        let project = input.project_id.as_str();
        let binding = match input.binding {
            None => {
                // Older clients cannot see a project bound with an added account
                // and offer it as unbound; an unbind that does not name the
                // binding's account leaves it alone.
                let current = tracker_store::bindings(&self.store, Some(project))
                    .await
                    .map_err(|_| {
                        ConnectionError::failed(
                            self.any_tracker(),
                            "The project bindings could not be read.",
                        )
                    })?;
                let named = input.account_id.as_ref().map(|id| id.as_str());
                if current
                    .get(project)
                    .is_some_and(|current| current.account_id.as_deref() != named)
                {
                    return Ok(Value::Null);
                }
                None
            }
            Some(binding) => Some(self.binding(binding).await?),
        };
        // Unbinding names no tracker; the first registered one carries any
        // report.
        let tracker = binding
            .as_ref()
            .map_or_else(|| self.any_tracker().to_owned(), |b| b.tracker.clone());
        let updated = DateTimeUtc::now(self.clock.as_ref()).format_iso();
        tracker_store::bind(&self.store, project, binding, updated)
            .await
            .map_err(|_| {
                ConnectionError::failed(&tracker, "The project binding could not be saved.")
            })?;
        Ok(Value::Null)
    }

    async fn binding(
        &self,
        asked: IssueTrackerProjectBinding,
    ) -> Result<ProjectBinding, ConnectionError> {
        let tracker = self.tracker(asked.tracker.as_str())?;
        let kind = tracker.descriptor().tracker;
        let account = asked.account_id.flatten();
        let account = self
            .require_account(kind, account.as_ref().map(|id| id.as_str()))
            .await?;
        let additional = asked.additional_scopes.unwrap_or_default();
        Ok(ProjectBinding {
            tracker: kind.to_owned(),
            account_id: account,
            scope: asked.scope.as_str().to_owned(),
            additional_scopes: additional.iter().map(|s| s.as_str().to_owned()).collect(),
        })
    }
}

/// Runs `work` to its end whether or not anyone still waits.
async fn finished<T: Send + 'static>(
    tracker: &str,
    work: impl Future<Output = Result<T, ConnectionError>> + Send + 'static,
) -> Result<T, ConnectionError> {
    tokio::spawn(work).await.unwrap_or_else(|_| {
        Err(ConnectionError::failed(
            tracker,
            "The tracker account could not be changed.",
        ))
    })
}
