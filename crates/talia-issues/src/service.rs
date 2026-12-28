//! Which tracker serves a project, and what a call does with it
//! (`IssueService.ts`). A project's git host has one; a tracker bound to it in
//! Settings is read beside that one, and leads.

use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use futures_util::future::{BoxFuture, FutureExt, Shared};
use futures_util::stream::{self, StreamExt};
use indexmap::{IndexMap, IndexSet};
use serde::Serialize;
use serde_json::{Map, Value, json};
use talia_contracts::OrchestrationProjectShell;
use talia_contracts_rpc::{
    IssueCandidatesInput, IssueCommentAudience, IssueCommentInput, IssueCommentsPageInput,
    IssueCreateInput, IssueDetailInput, IssueInvolvement, IssueListInput, IssueListSort,
    IssueReactionInput, IssueScopeRef, IssueSetStateInput, IssueSummariesInput, IssueUpdateInput,
};
use talia_prims::collate::locale_compare;
use talia_prims::js::trim;
use talia_prims::{Clock, DateTimeUtc};
use talia_shell::ProjectShells;
use talia_store::Store;
use tokio::sync::OnceCell;

use crate::bindings::git_host_bindings;
use crate::error::IssueError;
use crate::standalone::StandaloneTracker;
use crate::tracker::{
    At, Capabilities, Changes, IssueDetail, IssueTracker, ListQuery, NewIssue, Reason, Scope,
    TrackerError,
};
use crate::tracker_store;

mod agent;
mod together;

const LIST_LIMIT: u64 = 50;
const CONCURRENCY: usize = 4;
const DETAIL_TTL_MS: i64 = 30_000;
const DETAIL_CAPACITY: usize = 512;

/// A project and one container of issues it reads.
#[derive(Clone)]
struct Served {
    project_id: String,
    title: String,
    cwd: String,
    host: String,
    scope: String,
    /// The tracker account the scope is read with; `None` for a git host and a
    /// tracker's first account.
    account: Option<String>,
    api: Arc<dyn IssueTracker>,
}

impl Served {
    fn at<'a>(&'a self, key: &'a str) -> At<'a> {
        At {
            cwd: &self.cwd,
            host: &self.host,
            scope: &self.scope,
            key,
        }
    }

    fn scope(&self) -> Scope<'_> {
        Scope {
            cwd: &self.cwd,
            host: &self.host,
            scope: &self.scope,
        }
    }

    /// Lower case, so a scope keeps its cursor whichever project's spelling
    /// is read. Clients group by the leading host.
    fn cursor_key(&self) -> String {
        let scope = self.scope.to_lowercase();
        match &self.account {
            None => format!("{} {scope}", self.host),
            Some(account) => format!("{} {account}/{scope}", self.host),
        }
    }

    /// Who the signed-in account is asked for: once per host and account.
    fn viewer_key(&self) -> String {
        match &self.account {
            None => self.host.clone(),
            Some(account) => format!("{} {account}", self.host),
        }
    }

    fn error(&self, operation: &'static str, error: &TrackerError) -> IssueError {
        IssueError::from_tracker(operation, self.api.kind(), error)
    }
}

/// The projects' bindings: those a tracker serves, and the hosts nothing reads
/// yet with their tracker and projects.
#[derive(Default)]
struct Bound {
    supported: Vec<Served>,
    unimplemented: IndexMap<String, (String, IndexSet<String>)>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TrackerSummary {
    tracker: String,
    host: String,
    project_count: usize,
    capabilities: Option<Capabilities>,
    configured: bool,
    detail: Option<String>,
}

type Read = Shared<BoxFuture<'static, Result<Arc<IssueDetail>, IssueError>>>;

/// A detail being read, or one read lately.
struct Cached {
    read: Read,
    /// When the read ended.
    ended: Arc<OnceLock<i64>>,
}

/// The trackers Settings binds to projects, and where the bindings are.
struct Bindable {
    trackers: Vec<Arc<dyn StandaloneTracker>>,
    store: Store,
}

pub struct IssueService {
    shells: Arc<dyn ProjectShells>,
    /// The git hosts' own.
    trackers: Vec<Arc<dyn IssueTracker>>,
    bindable: Option<Bindable>,
    clock: Arc<dyn Clock>,
    details: Mutex<IndexMap<String, Cached>>,
    together: Mutex<together::Held>,
}

fn object(entries: impl IntoIterator<Item = (&'static str, Value)>) -> Map<String, Value> {
    entries
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect()
}

fn sort_time(entry: &Value, field: &str) -> (i64, String) {
    let text = entry[field].as_str().unwrap_or_default();
    let time = DateTimeUtc::parse(text).map_or(i64::MIN, DateTimeUtc::millis);
    (time, text.to_owned())
}

impl IssueService {
    pub fn new(
        shells: Arc<dyn ProjectShells>,
        trackers: Vec<Arc<dyn IssueTracker>>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            shells,
            trackers,
            bindable: None,
            clock,
            details: Mutex::default(),
            together: Mutex::default(),
        }
    }

    /// Adds the trackers a project is bound to in Settings.
    #[must_use]
    pub fn with_bindable(
        mut self,
        trackers: Vec<Arc<dyn StandaloneTracker>>,
        store: Store,
    ) -> Self {
        self.bindable = Some(Bindable { trackers, store });
        self
    }

    fn git_tracker(&self, kind: &str) -> Option<Arc<dyn IssueTracker>> {
        let mut known = self.trackers.iter();
        known.find(|tracker| tracker.kind() == kind).cloned()
    }

    fn standalone(&self, kind: &str) -> Option<&Arc<dyn StandaloneTracker>> {
        let mut known = self.bindable.iter().flat_map(|bindable| &bindable.trackers);
        known.find(|tracker| tracker.descriptor().tracker == kind)
    }

    /// Where the issues of the projects live (`listProjects`).
    async fn projects(
        &self,
        only: Option<&str>,
        excluded: &[&str],
        host: Option<&str>,
    ) -> Result<Bound, IssueError> {
        let shells = self.shells.list().await.map_err(|_| {
            IssueError::operation("listProjects", "The project list could not be read.")
        })?;
        let shells = shells.into_iter().filter(|shell| {
            only.is_none_or(|only| shell.id.as_str() == only)
                && !excluded.contains(&shell.id.as_str())
        });
        let shells: Vec<_> = shells.collect();
        // One read per listing, not per project, and never kept, so that a
        // change in Settings applies. A failed read is not an unbound project.
        let chosen = match &self.bindable {
            Some(bindable) if !shells.is_empty() => tracker_store::bindings(&bindable.store, only)
                .await
                .map_err(|_| {
                    IssueError::operation(
                        "listProjects",
                        "The project's issue tracker binding could not be read.",
                    )
                })?,
            _ => IndexMap::new(),
        };
        let bound: Vec<_> = stream::iter(shells)
            .map(|shell| self.identified(shell))
            .buffered(CONCURRENCY)
            .collect()
            .await;
        let host = host.map(|host| trim(host).to_lowercase());
        let wanted = |found: &str| host.as_ref().is_none_or(|host| host == found);
        let mut found = Bound::default();
        for (shell, bindings) in bound {
            let project_id = shell.id.as_str();
            let serve = |host: &str, scope: &str, account: Option<&str>, api| Served {
                project_id: project_id.to_owned(),
                title: shell.title.as_str().to_owned(),
                cwd: shell.workspace_root.as_str().to_owned(),
                host: host.to_owned(),
                scope: scope.to_owned(),
                account: account.map(ToOwned::to_owned),
                api,
            };
            // The tracker bound in Settings leads, as the one the user chose.
            let binding = chosen.get(project_id);
            let standalone = binding.and_then(|b| Some((b, self.standalone(&b.tracker)?)));
            if let Some((binding, tracker)) = standalone {
                let host = tracker.descriptor().host;
                if wanted(host) {
                    let account = binding.account_id.as_deref();
                    let api = tracker.for_account(account);
                    for scope in binding.scopes() {
                        let served = serve(host, scope, account, Arc::clone(&api));
                        found.supported.push(served);
                    }
                }
            }
            for binding in bindings {
                if !wanted(&binding.host) {
                    continue;
                }
                match self.git_tracker(&binding.tracker) {
                    Some(api) => {
                        found
                            .supported
                            .push(serve(&binding.host, &binding.scope, None, api))
                    }
                    None => {
                        let counted = found.unimplemented.entry(binding.host);
                        let counted = counted.or_insert_with(|| (binding.tracker, IndexSet::new()));
                        counted.1.insert(project_id.to_owned());
                    }
                }
            }
        }
        Ok(found)
    }

    async fn identified(
        &self,
        shell: OrchestrationProjectShell,
    ) -> (OrchestrationProjectShell, Vec<crate::bindings::Binding>) {
        let identity = match shell.repository_identity.clone().flatten() {
            Some(identity) => Some(identity),
            None => self.shells.identity(shell.workspace_root.as_str()).await,
        };
        let bindings = git_host_bindings(identity.as_ref());
        (shell, bindings)
    }

    /// A project with no binding for a tracker of Settings, the "No project"
    /// one included, serves its references with the first account.
    async fn require_unbound(
        &self,
        project_id: &str,
        tracker: &Arc<dyn StandaloneTracker>,
        host: Option<&str>,
        scope: &str,
    ) -> Result<(Served, bool), IssueError> {
        let own = tracker.descriptor().host;
        if host.is_some_and(|host| trim(host).to_lowercase() != own) {
            return Err(IssueError::unsupported_tracker());
        }
        let shells = self.shells.list().await.map_err(|_| {
            IssueError::operation("listProjects", "The project list could not be read.")
        })?;
        let mut shells = shells.iter();
        let shell = shells
            .find(|shell| shell.id.as_str() == project_id)
            .ok_or_else(IssueError::unsupported_tracker)?;
        let served = Served {
            project_id: project_id.to_owned(),
            title: shell.title.as_str().to_owned(),
            cwd: shell.workspace_root.as_str().to_owned(),
            host: own.to_owned(),
            scope: trim(scope).to_owned(),
            account: None,
            api: tracker.for_account(None),
        };
        Ok((served, true))
    }

    /// The project whose checkout and credentials serve a reference, and
    /// whether the reference is one of its own scopes.
    async fn require(
        &self,
        project_id: &str,
        tracker: &str,
        host: Option<&str>,
        scope: &str,
    ) -> Result<(Served, bool), IssueError> {
        let bound = self.projects(Some(project_id), &[], None).await?;
        let mut on_tracker = bound.supported.iter();
        if !on_tracker.any(|served| served.api.kind() == tracker)
            && let Some(standalone) = self.standalone(tracker)
        {
            return self
                .require_unbound(project_id, standalone, host, scope)
                .await;
        }
        let host = host.map(|host| trim(host).to_lowercase());
        let mut on_host = bound.supported.into_iter().filter(|served| {
            served.api.kind() == tracker && host.as_ref().is_none_or(|h| *h == served.host)
        });
        let scope = trim(scope).to_owned();
        let first = on_host.next();
        let wanted = scope.to_lowercase();
        let own = first
            .iter()
            .cloned()
            .chain(on_host)
            .find(|served| served.scope.to_lowercase() == wanted);
        let writable = own.is_some();
        let mut served = own.or(first).ok_or_else(IssueError::unsupported_tracker)?;
        served.scope = scope;
        Ok((served, writable))
    }

    async fn writable(
        &self,
        operation: &'static str,
        project_id: &str,
        tracker: &str,
        host: Option<&str>,
        scope: &str,
    ) -> Result<Served, IssueError> {
        let (served, writable) = self.require(project_id, tracker, host, scope).await?;
        match writable {
            true => Ok(served),
            false => Err(IssueError::read_only(operation)),
        }
    }

    /// `issues.list`.
    pub async fn list(&self, input: IssueListInput) -> Result<Value, IssueError> {
        let project_id = input.project_id.flatten();
        let excluded = input.exclude_project_ids.flatten().unwrap_or_default();
        let excluded: Vec<&str> = excluded.iter().map(|id| id.as_str()).collect();
        let bound = self
            .projects(project_id.as_ref().map(|id| id.as_str()), &excluded, None)
            .await?;
        let host = input.host.flatten();
        let host = host.map(|host| trim(host.as_str()).to_lowercase());
        let limit = input.limit.flatten().unwrap_or(LIST_LIMIT);
        // Worktrees of one repository are separate projects; each scope is
        // read once.
        let mut scopes: IndexMap<String, Served> = IndexMap::new();
        for served in &bound.supported {
            if host.as_ref().is_some_and(|host| *host != served.host) {
                continue;
            }
            let entry = scopes.entry(served.cursor_key());
            entry.or_insert_with(|| served.clone());
        }
        let involvement = input.involvement.flatten();
        let involvement = involvement.unwrap_or(IssueInvolvement::All);
        let sort = input.sort.flatten().unwrap_or(IssueListSort::Updated);
        let refresh = input.refresh.flatten() == Some(true);
        let cursors = input.cursors.flatten();
        let query = input.query.flatten();
        let labels = input.labels.flatten().unwrap_or_default();
        let labels: Vec<String> = labels.iter().map(|l| l.as_str().to_owned()).collect();
        let assignee = input.assignee.flatten();
        let state = input.state;

        // The signed-in account per host and tracker account, asked once and
        // only to compare with.
        let viewers: IndexMap<String, OnceCell<Result<String, TrackerError>>> = scopes
            .values()
            .map(|served| (served.viewer_key(), OnceCell::new()))
            .collect();

        let mut trackers: IndexMap<String, TrackerSummary> = IndexMap::new();
        let mut counted = IndexSet::new();
        for served in &bound.supported {
            if !counted.insert((served.host.clone(), served.project_id.clone())) {
                continue;
            }
            trackers
                .entry(served.host.clone())
                .and_modify(|summary| summary.project_count += 1)
                .or_insert_with(|| TrackerSummary {
                    tracker: served.api.kind().to_owned(),
                    host: served.host.clone(),
                    project_count: 1,
                    capabilities: Some(served.api.capabilities()),
                    configured: true,
                    detail: None,
                });
        }

        let mut reads = Vec::new();
        for (key, served) in &scopes {
            // A continuation names the scopes it wants; one not named has
            // nothing to add.
            let cursor = match &cursors {
                Some(cursors) => match cursors.iter().find(|(k, _)| k.as_str() == key) {
                    Some((_, cursor)) => Some(cursor.as_str()),
                    None => continue,
                },
                None => None,
            };
            let cell = viewers.get(&served.viewer_key());
            let (labels, query, assignee) = (&labels, &query, &assignee);
            reads.push(async move {
                let viewer = match cell.filter(|_| involvement != IssueInvolvement::All) {
                    Some(cell) => cell
                        .get_or_init(|| served.api.viewer(&served.cwd, &served.host))
                        .await
                        .clone()
                        .map(Some),
                    None => Ok(None),
                };
                let page = match viewer {
                    Ok(viewer) => {
                        let asked = ListQuery {
                            at: served.scope(),
                            state,
                            involvement,
                            viewer: viewer.as_deref(),
                            limit,
                            query: query.as_ref().map(|q| q.as_str()),
                            labels,
                            assignee: assignee.as_ref().map(|a| a.as_str()),
                            sort,
                            cursor,
                            refresh,
                        };
                        served.api.list(asked).await
                    }
                    Err(error) => Err(error),
                };
                (key, served, cursor, page)
            });
        }
        let pages: Vec<_> = stream::iter(reads).buffered(CONCURRENCY).collect().await;

        let mut entries = Vec::new();
        let mut errors = Vec::new();
        let mut next_cursors = Map::new();
        // Accounts of one tracker share its host: the host is unusable only when
        // every account read failed for want of a tool or credential.
        let mut unusable: IndexMap<String, String> = IndexMap::new();
        let mut usable = IndexSet::new();
        for (key, served, cursor, page) in pages {
            match page {
                Err(error) => {
                    if let Some(cursor) = cursor {
                        next_cursors.insert(key.clone(), json!(cursor));
                    }
                    let host = served.host.as_str();
                    match error.reason {
                        Reason::MissingTool | Reason::Unauthenticated => {
                            unusable.insert(served.viewer_key(), error.shown());
                        }
                        _ => {
                            usable.insert(host);
                        }
                    }
                    // A fork reads several scopes; the failure names its own.
                    let forked = bound.supported.iter().any(|other| {
                        other.project_id == served.project_id && other.scope != served.scope
                    });
                    let title = match forked {
                        true => format!("{} ({})", served.title, served.scope),
                        false => served.title.clone(),
                    };
                    errors.push(json!({
                        "projectId": served.project_id,
                        "projectTitle": title,
                        "message": error.shown(),
                    }));
                }
                Ok(page) => {
                    usable.insert(served.host.as_str());
                    for item in page.items {
                        let mut entry = object([
                            ("tracker", json!(served.api.kind())),
                            ("host", json!(served.host)),
                            ("scope", json!(served.scope)),
                        ]);
                        entry.extend(item);
                        entry.insert("projectId".into(), json!(served.project_id));
                        entry.insert("projectTitle".into(), json!(served.title));
                        entries.push(Value::Object(entry));
                    }
                    if let Some(next) = page.next_cursor {
                        next_cursors.insert(key.clone(), json!(next));
                    }
                }
            }
        }
        for (host, summary) in &mut trackers {
            if usable.contains(host.as_str()) {
                continue;
            }
            let accounts = scopes.values().filter(|served| served.host == *host);
            let details: Option<Vec<&String>> = accounts
                .map(|served| unusable.get(&served.viewer_key()))
                .collect();
            if let Some(detail) = details.as_ref().and_then(|details| details.first()) {
                summary.configured = false;
                summary.detail = Some((*detail).clone());
            }
        }
        for (host, (tracker, projects)) in bound.unimplemented {
            trackers.insert(
                host.clone(),
                TrackerSummary {
                    tracker,
                    host,
                    project_count: projects.len(),
                    capabilities: None,
                    configured: false,
                    detail: Some("Issues cannot be browsed for this host yet.".to_owned()),
                },
            );
        }
        let field = match sort {
            IssueListSort::Created => "createdAt",
            IssueListSort::Updated => "updatedAt",
        };
        entries.sort_by(|a, b| {
            let (a_time, a_text) = sort_time(a, field);
            let (b_time, b_text) = sort_time(b, field);
            b_time
                .cmp(&a_time)
                .then_with(|| locale_compare(&b_text, &a_text))
        });
        let viewers: Map<String, Value> = viewers
            .iter()
            .filter_map(|(key, cell)| {
                let viewer = cell.get()?.as_ref().ok()?;
                Some((key.clone(), json!(viewer)))
            })
            .collect();
        let read: Vec<Value> = scopes
            .values()
            .map(|served| {
                json!({
                    "projectId": served.project_id,
                    "tracker": served.api.kind(),
                    "host": served.host,
                    "scope": served.scope,
                })
            })
            .collect();
        let trackers: Vec<TrackerSummary> = trackers.into_values().collect();
        Ok(json!({
            "viewers": viewers,
            "trackers": trackers,
            "entries": entries,
            "errors": errors,
            "nextCursors": next_cursors,
            "scopes": read,
        }))
    }

    /// Forgets what was read of an issue, so that the next read sees a write.
    fn forget(&self, key: &str) {
        let mut details = self.details.lock().unwrap_or_else(PoisonError::into_inner);
        details.shift_remove(key);
        drop(details);
        self.forget_together(key);
    }

    fn detail_key(served: &Served, issue: &str) -> String {
        let account = served.account.as_deref().unwrap_or_default();
        [
            served.api.kind(),
            &served.host,
            account,
            &served.scope,
            issue,
        ]
        .map(str::to_lowercase)
        .join(" ")
    }

    /// One read of an issue for those who ask together, kept for a while.
    fn read(&self, served: &Served, issue: &str) -> Read {
        let key = Self::detail_key(served, issue);
        let now = self.clock.now_millis();
        let mut details = self.details.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(cached) = details.get(&key) {
            let fresh = match cached.read.peek() {
                None => true,
                Some(answer) => {
                    let ended = cached.ended.get();
                    answer.is_ok() && ended.is_some_and(|at| now - at < DETAIL_TTL_MS)
                }
            };
            if fresh {
                return cached.read.clone();
            }
        }
        // What was read of it with others is older than this one.
        self.forget_together(&key);
        let ended = Arc::new(OnceLock::new());
        let done = Arc::clone(&ended);
        let clock = Arc::clone(&self.clock);
        let served = served.clone();
        let issue = issue.to_owned();
        let read = async move {
            let answer = served.api.issue(served.at(&issue)).await;
            let _ = done.set(clock.now_millis());
            answer
                .map(Arc::new)
                .map_err(|error| served.error("detail", &error))
        }
        .boxed()
        .shared();
        details.shift_remove(&key);
        if details.len() >= DETAIL_CAPACITY {
            details.shift_remove_index(0);
        }
        let cached = Cached {
            read: read.clone(),
            ended,
        };
        details.insert(key, cached);
        read
    }

    /// `issues.detail`.
    pub async fn detail(&self, input: IssueDetailInput) -> Result<Value, IssueError> {
        let host = input.host.flatten();
        let (served, writable) = self
            .require(
                input.project_id.as_str(),
                input.tracker.as_str(),
                host.as_ref().map(|h| h.as_str()),
                input.scope.as_str(),
            )
            .await?;
        let key = input.key.as_str();
        if input.refresh.flatten() == Some(true) {
            self.forget(&Self::detail_key(&served, key));
        }
        let issue = self.read(&served, key).await?;
        Ok(Self::detail_value(&served, writable, &issue))
    }

    fn detail_value(served: &Served, writable: bool, issue: &IssueDetail) -> Value {
        let mut detail = object([
            ("tracker", json!(served.api.kind())),
            ("host", json!(served.host)),
            ("scope", json!(served.scope)),
        ]);
        detail.extend(issue.summary.clone());
        detail.extend(object([
            ("projectId", json!(served.project_id)),
            ("projectTitle", json!(served.title)),
            ("writable", json!(writable)),
            ("capabilities", json!(served.api.capabilities())),
        ]));
        detail.extend(issue.rest.clone());
        Value::Object(detail)
    }

    /// `issues.comments`.
    pub async fn comments(&self, input: IssueCommentsPageInput) -> Result<Value, IssueError> {
        let host = input.host.flatten();
        let (served, _) = self
            .require(
                input.project_id.as_str(),
                input.tracker.as_str(),
                host.as_ref().map(|h| h.as_str()),
                input.scope.as_str(),
            )
            .await?;
        let page = served
            .api
            .comments(served.at(input.key.as_str()), input.cursor.as_str());
        page.await.map_err(|error| served.error("comments", &error))
    }

    /// `issues.summaries`.
    pub async fn summaries(&self, input: IssueSummariesInput) -> Result<Value, IssueError> {
        let host = input.host.flatten();
        let (served, _) = self
            .require(
                input.project_id.as_str(),
                input.tracker.as_str(),
                host.as_ref().map(|h| h.as_str()),
                input.scope.as_str(),
            )
            .await?;
        if !served.api.reads_summaries() {
            let what = "reading linked issues together";
            return Err(IssueError::unsupported("summaries", what));
        }
        let keys: Vec<_> = input.keys.iter().map(|key| key.as_str()).collect();
        let items = self.read_together(&served, &keys).await;
        let items = items.map_err(|error| served.error("summaries", &error))?;
        let items = items.into_iter().map(|item| {
            let mut entry = object([
                ("tracker", json!(served.api.kind())),
                ("host", json!(served.host)),
                ("scope", json!(served.scope)),
            ]);
            entry.extend(item);
            Value::Object(entry)
        });
        Ok(Value::Array(items.collect()))
    }

    /// `issues.templates`.
    pub async fn templates(&self, input: IssueScopeRef) -> Result<Value, IssueError> {
        let host = input.host.flatten();
        let (served, _) = self
            .require(
                input.project_id.as_str(),
                input.tracker.as_str(),
                host.as_ref().map(|h| h.as_str()),
                input.scope.as_str(),
            )
            .await?;
        if !served.api.capabilities().templates {
            return Err(IssueError::unsupported("templates", "issue templates"));
        }
        let templates = served.api.templates(served.scope()).await;
        templates.map_err(|error| served.error("templates", &error))
    }

    /// `issues.candidates`.
    pub async fn candidates(&self, input: IssueCandidatesInput) -> Result<Value, IssueError> {
        let host = input.host.flatten();
        let (served, _) = self
            .require(
                input.project_id.as_str(),
                input.tracker.as_str(),
                host.as_ref().map(|h| h.as_str()),
                input.scope.as_str(),
            )
            .await?;
        let capabilities = served.api.capabilities();
        if !(capabilities.labels || capabilities.assignees) {
            return Err(IssueError::unsupported("candidates", "labels or assignees"));
        }
        let query = input.query.flatten();
        let query = query.as_deref().map(trim).filter(|q| !q.is_empty());
        let found = served.api.candidates(served.scope(), query).await;
        found.map_err(|error| served.error("candidates", &error))
    }

    /// `issues.create`.
    pub async fn create(&self, input: IssueCreateInput) -> Result<Value, IssueError> {
        let host = input.host.flatten();
        let served = self
            .writable(
                "create",
                input.project_id.as_str(),
                input.tracker.as_str(),
                host.as_ref().map(|h| h.as_str()),
                input.scope.as_str(),
            )
            .await?;
        if !served.api.capabilities().create {
            return Err(IssueError::unsupported("create", "filing issues"));
        }
        let labels: Vec<String> = input.labels.iter().map(|l| l.as_str().to_owned()).collect();
        let assignees = input.assignees.iter();
        let assignees: Vec<String> = assignees.map(|a| a.as_str().to_owned()).collect();
        let issue = NewIssue {
            at: served.scope(),
            title: input.title.as_str(),
            body: &input.body,
            labels: &labels,
            assignees: &assignees,
        };
        let made = served.api.create(issue).await;
        made.map_err(|error| served.error("create", &error))
    }

    /// `issues.comment`.
    pub async fn comment(&self, input: IssueCommentInput) -> Result<Value, IssueError> {
        let host = input.host.flatten();
        let served = self
            .writable(
                "comment",
                input.project_id.as_str(),
                input.tracker.as_str(),
                host.as_ref().map(|h| h.as_str()),
                input.scope.as_str(),
            )
            .await?;
        if trim(&input.body).is_empty() {
            return Err(IssueError::operation(
                "comment",
                "A comment needs some text.",
            ));
        }
        let capabilities = served.api.capabilities();
        let internal = input.audience.flatten() == Some(IssueCommentAudience::Internal);
        if internal && !capabilities.internal_comments {
            return Err(IssueError::unsupported("comment", "internal notes"));
        }
        if !capabilities.comment {
            return Err(IssueError::unsupported("comment", "comments"));
        }
        let key = input.key.as_str();
        let audience = input.audience.flatten();
        let done = served.api.comment(served.at(key), &input.body, audience);
        let done = done.await;
        self.forget(&Self::detail_key(&served, key));
        done.map_err(|error| served.error("comment", &error))?;
        Ok(Value::Null)
    }

    /// `issues.update`.
    pub async fn update(&self, input: IssueUpdateInput) -> Result<Value, IssueError> {
        let host = input.host.flatten();
        let served = self
            .writable(
                "update",
                input.project_id.as_str(),
                input.tracker.as_str(),
                host.as_ref().map(|h| h.as_str()),
                input.scope.as_str(),
            )
            .await?;
        let title = input.title.flatten();
        let body = input.body.flatten();
        let labels = input.labels.flatten();
        let labels: Option<Vec<String>> =
            labels.map(|l| l.iter().map(|l| l.as_str().to_owned()).collect());
        let assignees = input.assignees.flatten();
        let assignees: Option<Vec<String>> =
            assignees.map(|a| a.iter().map(|a| a.as_str().to_owned()).collect());
        let words = title.is_some() || body.is_some();
        if !words && labels.is_none() && assignees.is_none() {
            return Err(IssueError::operation("update", "Nothing to change."));
        }
        if served.api.read_only() {
            return Err(IssueError::unsupported("update", "edits"));
        }
        let capabilities = served.api.capabilities();
        if words && !capabilities.edit {
            return Err(IssueError::unsupported(
                "update",
                "editing the title or body",
            ));
        }
        if labels.is_some() && !capabilities.labels {
            return Err(IssueError::unsupported("update", "labels"));
        }
        if assignees.is_some() && !capabilities.assignees {
            return Err(IssueError::unsupported("update", "assignees"));
        }
        let changes = Changes {
            title: title.as_ref().map(|t| t.as_str()),
            body: body.as_deref(),
            labels: labels.as_deref(),
            assignees: assignees.as_deref(),
        };
        let key = input.key.as_str();
        let done = served.api.update(served.at(key), changes).await;
        self.forget(&Self::detail_key(&served, key));
        done.map_err(|error| served.error("update", &error))?;
        Ok(Value::Null)
    }

    /// `issues.setState`.
    pub async fn set_state(&self, input: IssueSetStateInput) -> Result<Value, IssueError> {
        let host = input.host.flatten();
        let served = self
            .writable(
                "setState",
                input.project_id.as_str(),
                input.tracker.as_str(),
                host.as_ref().map(|h| h.as_str()),
                input.scope.as_str(),
            )
            .await?;
        if served.api.read_only() {
            let what = "changing an issue's state";
            return Err(IssueError::unsupported("setState", what));
        }
        let key = input.key.as_str();
        let done = served.api.set_state(served.at(key), input.state.as_str());
        let done = done.await;
        self.forget(&Self::detail_key(&served, key));
        done.map_err(|error| served.error("setState", &error))?;
        Ok(Value::Null)
    }

    /// `issues.react`.
    pub async fn react(&self, input: IssueReactionInput) -> Result<Value, IssueError> {
        let host = input.host.flatten();
        let served = self
            .writable(
                "react",
                input.project_id.as_str(),
                input.tracker.as_str(),
                host.as_ref().map(|h| h.as_str()),
                input.scope.as_str(),
            )
            .await?;
        if !served.api.capabilities().reactions {
            return Err(IssueError::unsupported("react", "reactions"));
        }
        let key = input.key.as_str();
        let subject = input.subject_id.flatten();
        let done = served.api.react(
            served.at(key),
            subject.as_ref().map(|s| s.as_str()),
            input.content,
            input.reacted,
        );
        let done = done.await;
        self.forget(&Self::detail_key(&served, key));
        done.map_err(|error| served.error("react", &error))?;
        Ok(Value::Null)
    }
}
