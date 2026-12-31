//! What this crate adds to the server.

use crate::hosted::{Api, Http, LoginSettings, Logins, Network, Processes, Tools};
use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use axum::http::Method;
use futures_util::StreamExt as _;
use futures_util::stream::BoxStream;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use talia_app::{
    EnvironmentCapabilities, Feature, LoginPath, Need, Phase, Registry, Rescan, RpcError,
    RpcRequest, RpcSink, ServerOptions, Streaming, Unary, Want,
};
use talia_auth::SessionCheck;
use talia_contracts::RepositoryIdentity;
use talia_contracts_rpc::{
    PullRequestArtifactsInput, PullRequestCommentUpdateInput, PullRequestInvalidateInput,
    PullRequestLabelChangeInput, PullRequestReactionInput, PullRequestRef,
    PullRequestReviewerCandidatesInput, PullRequestReviewerRequestInput,
    PullRequestSetFilesViewedInput, PullRequestThreadReplyInput, PullRequestThreadResolutionInput,
};
use talia_contracts_rpc::{
    PullRequestDiffFileContentsInput, PullRequestFilterOptionsInput, PullRequestReportStateInput,
    PullRequestRoutingIdentityInput, PullRequestThreadCommentsInput,
};
use talia_contracts_rpc::{
    SourceControlAppAccessInput, SourceControlPublishHostInput,
    SourceControlPublishRepositoryInput, SourceControlSignInInput, SourceControlStarredInput,
};
use talia_git::{GitDriver, GitSettings};
use talia_prims::feature_flags;
use talia_provider::Secret;
use talia_shell::ProjectShells;
use talia_store::Store;
use talia_vcs::GitActionHost;
use tokio::sync::mpsc;
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use crate::guides::{self, Guides};
use crate::kept::Kept;
use crate::link_subjects::LinkReader;
use crate::linked::linked_threads;
use crate::list::Listing;
use talia_kernel::{
    BranchHead, BranchLookup as Lookup, BranchPullRequest, BranchPullRequests, Cause,
    CheckoutPullRequest, CloneProgress, CloneSource, CloneUrls, Dispatcher, Env, EventFilter,
    EventSink, ForgeEnvironment, ForgeFailure, ForgeLogins, HostMedia, HostMediaAnswer,
    HostMediaRequest, HostMediaUrl, LinkSubject, LinkSubjects, NamedPullRequest, OpenPullRequest,
    OrchestrationRegistry, ProjectFolders, PublishedHead, PullRequestActions, PullRequestCheckout,
    PullRequestCreation, PullRequestMerge, PullRequestReference, PullRequestSummary, Reactor,
    Reads, RepositoryCloner, ReviewGuideModel, SecretReader, SettingsReader,
    SettlementPullRequests, SignInStore, WATCHED_DETAIL, cause,
};
use talia_model::{EventBody, Run, RunStatus, StoredEvent};

use crate::agent_env::AgentLogins;
use crate::branch::BranchLookup;
use crate::checks::failed;
use crate::clone::Repositories;
use crate::detail::ref_key;
use crate::discovery::{Claims, Discovery};
use crate::github::{
    AppConfig, EndpointsFor, GhProcess, GitHub, GitHubConfig, HostSettings, Web, api_endpoints,
    decoded_settings, detached, web_address,
};
use crate::links::{self, PullRequestCommands};
use crate::live::Live;
use crate::media::{self, Fetcher};
use crate::origin::OriginHost;
use crate::settlement::Settlement;
use crate::sign_in::SignIn;
use crate::summary::{ReadFailure, Summaries};
use crate::sync::{self, Notices, ProjectReads, SyncHost, Syncer};
use crate::watch::{self, Fingerprint, WatchHost, Watcher};

/// The server's client for GitHub, which what else asks GitHub goes through,
/// so that it shares the login, the quota and the pauses.
pub trait GitHubClient: Send + Sync {
    fn github(&self) -> &GitHub;
}

impl GitHubClient for Shared {
    fn github(&self) -> &GitHub {
        &self.0.github
    }
}

#[async_trait]
impl WatchHost for Shared {
    async fn detail(&self, reference: &Value) -> Result<Value, ReadFailure> {
        self.0.listing.fresh_detail(reference).await
    }

    async fn activity(
        &self,
        reference: &Value,
        after: Option<&Value>,
    ) -> Result<Value, ReadFailure> {
        self.0.listing.watch_conversation(reference, after).await
    }

    async fn thread_comments(&self, input: &Value) -> Result<Value, ReadFailure> {
        let page = self.0.listing.thread_comments(input).await;
        page.map_err(|error| ReadFailure::of_wire(&error))
    }

    async fn fingerprint(&self, reference: &Value) -> Result<Option<Fingerprint>, ReadFailure> {
        self.0.listing.watch_fingerprint(reference).await
    }

    async fn checks(&self, reference: &Value) -> Result<Value, ReadFailure> {
        self.0.listing.watch_checks(reference).await
    }

    async fn moved(&self, reference: &Value) {
        self.0.listing.invalidate();
        let scope = self.0.listing.scope_of_reference(reference).await;
        self.refresh(Some(scope), "invalidate");
    }

    async fn changes(&self, reference: &Value, changed: mpsc::Sender<()>, stop: CancellationToken) {
        let listing = &self.0.listing;
        // Only GitHub tells of changes.
        if listing.on_gitlab(reference).await.is_some()
            || listing.on_forgejo(reference).await.is_some()
            || listing.on_bitbucket(reference).await.is_some()
            || listing.on_azure(reference).await.is_some()
            || listing.on_gitcafe(reference).await.is_some()
            || listing.on_tanstack(reference).await.is_some()
            || listing.on_origin(reference).await.is_some()
        {
            return;
        }
        let Ok(repository) = listing.addressed(reference).await else {
            return;
        };
        let number = reference["number"].as_u64().unwrap_or_default();
        self.0
            .github
            .follow_pull_request(&repository.host, &repository.name, number, changed, stop)
            .await;
    }

    async fn invalidate(&self, reference: &Value) {
        let named = serde_json::from_value::<PullRequestRef>(reference.clone()).ok();
        self.0.summaries.invalidate(named.as_ref());
        self.0.listing.forget_named(reference).await;
    }
}

#[async_trait]
impl SyncHost for Shared {
    fn sweeping(&self) {
        self.0.summaries.sweeping();
    }

    async fn summary(&self, reference: &Value) -> Result<Value, ReadFailure> {
        self.linked().summary(reference).await
    }

    async fn stack(&self, reference: &Value) -> Result<Value, ReadFailure> {
        self.linked().stack(reference).await
    }

    async fn invalidate(&self, reference: &Value) {
        WatchHost::invalidate(self, reference).await;
    }

    async fn batches(&self, reference: &Value) -> bool {
        self.linked().batches(reference).await
    }
}

impl Shared {
    fn linked(&self) -> ProjectReads<'_> {
        ProjectReads {
            summaries: &self.0.summaries,
            listing: &self.0.listing,
            github: &self.0.github,
        }
    }

    /// The sync reads the pull request `input` names at once.
    async fn sync(&self, input: &Value) {
        let host = match input["host"].is_string() {
            true => None,
            false => self.0.listing.addressed(input).await.ok(),
        };
        let host = host.map(|repository| repository.host);
        self.0.notices.request_reference(input, host.as_deref());
    }

    /// `{projectId}` of the project that is a checkout of `{host,
    /// repository}`, the `preferred` one first.
    async fn guide_project(&self, input: &Value) -> Value {
        let mut held = Vec::new();
        if let Some(projects) = self.0.shells.get()
            && let Ok(listed) = projects.list().await
        {
            for project in listed {
                let identity = match project.repository_identity.flatten() {
                    Some(identity) => Some(identity),
                    None => projects.identity(project.workspace_root.as_str()).await,
                };
                if let Some(identity) = identity.and_then(|it| serde_json::to_value(it).ok()) {
                    held.push((project.id.as_str().to_owned(), identity));
                }
            }
        }
        let text = |key: &str| input[key].as_str().unwrap_or_default();
        let preferred = input["preferred"].as_str();
        let found =
            guides::project_for_repository(&held, text("host"), text("repository"), preferred);
        json!({ "projectId": found })
    }
}

#[async_trait]
impl guides::Host for Shared {
    async fn project(&self, id: &str) -> Option<(String, Value)> {
        let projects = self.0.shells.get()?;
        let held = projects.list().await.ok()?;
        let project = held.into_iter().find(|held| held.id.as_str() == id)?;
        let root = project.workspace_root.as_str().to_owned();
        let identity = match project.repository_identity.flatten() {
            Some(identity) => Some(identity),
            None => projects.identity(&root).await,
        };
        Some((root, serde_json::to_value(identity?).ok()?))
    }

    async fn detail(&self, reference: &Value) -> Result<Value, Value> {
        self.0.listing.detail(reference).await
    }

    async fn activity(&self, reference: &Value) -> Result<Value, Value> {
        self.0.listing.activity(reference).await
    }

    async fn stack(&self, reference: &Value) -> Result<Value, Value> {
        self.0.listing.stack(reference).await
    }

    async fn forget(&self, reference: &Value) {
        WatchHost::invalidate(self, reference).await;
    }
}

/// Starts reading watched pull requests: at once, then every two minutes, until
/// the server stops.
fn watch_pull_requests(app: &mut Registry, services: &Shared) {
    let watcher = Arc::new(OnceLock::new());
    app.reactor(Arc::new(watch::Follow(Arc::clone(&watcher))));
    let services = services.clone();
    let store = app.needs::<Store>();
    let env = app.needs::<Env>();
    let dispatcher = app.wants::<dyn Dispatcher>();
    app.on_start(Phase::Background, move |stopping| {
        let (services, store, env) = (services.clone(), store.clone(), env.clone());
        let (watcher, dispatcher) = (Arc::clone(&watcher), dispatcher.clone());
        async move {
            let Some(dispatcher) = dispatcher.get() else {
                return Ok(());
            };
            let env = Env::clone(env.get());
            let watcher = watcher.get_or_init(|| {
                Arc::new(Watcher::new(
                    Arc::new(services),
                    Arc::new(watch::StoreThreads(store.get().as_ref().clone())),
                    Arc::clone(dispatcher),
                    env.clone(),
                ))
            });
            let watcher = Arc::clone(watcher);
            tokio::spawn(check_watched(
                Arc::clone(&watcher),
                env.clone(),
                stopping.clone(),
            ));
            tokio::spawn(async move {
                let mut feeds = watch::Feeds::default();
                loop {
                    let pause = env
                        .clock
                        .sleep(Duration::from_millis(watch::watcher::SWEEP_MS));
                    let sweep = async {
                        watcher.sweep().await;
                        watcher.follow(&mut feeds, &stopping).await;
                    };
                    tokio::select! {
                        () = stopping.cancelled() => break,
                        () = sweep => {}
                    }
                    tokio::select! {
                        () = stopping.cancelled() => break,
                        () = pause => {}
                    }
                }
            });
            Ok(())
        }
    });
}

/// Starts reading linked pull requests: at once, then a minute after each
/// sweep, until the server stops.
fn sync_pull_requests(app: &mut Registry, services: &Shared) {
    let syncer = Arc::new(OnceLock::new());
    app.reactor(Arc::new(sync::Follow(Arc::clone(&syncer))));
    let services = services.clone();
    let store = app.needs::<Store>();
    let env = app.needs::<Env>();
    let dispatcher = app.wants::<dyn Dispatcher>();
    app.on_start(Phase::Background, move |stopping| {
        let (services, store, env) = (services.clone(), store.clone(), env.clone());
        let (syncer, dispatcher) = (Arc::clone(&syncer), dispatcher.clone());
        async move {
            let Some(dispatcher) = dispatcher.get() else {
                return Ok(());
            };
            let env = Env::clone(env.get());
            let made = Arc::new(Syncer::new(
                Arc::new(services.clone()),
                Arc::new(sync::StoreThreads(store.get().as_ref().clone())),
                Arc::clone(dispatcher),
                env.clone(),
                stopping.clone(),
            ));
            let syncer = Arc::clone(syncer.get_or_init(|| made));
            services.0.notices.tell(&syncer);
            tokio::spawn(async move {
                let pause = Duration::from_millis(sync::SWEEP_MS);
                let sweeps = async {
                    loop {
                        syncer.sweep().await;
                        env.clock.sleep(pause).await;
                    }
                };
                stopping.run_until_cancelled(sweeps).await;
            });
            Ok(())
        }
    });
}

/// Reads the checks last seen running, between the sweeps.
async fn check_watched(watcher: Arc<Watcher>, env: Env, stopping: CancellationToken) {
    loop {
        let pause = env
            .clock
            .sleep(Duration::from_millis(watch::watcher::CHECKS_MS));
        tokio::select! {
            () = stopping.cancelled() => break,
            () = pause => {}
        }
        tokio::select! {
            () = stopping.cancelled() => break,
            () = watcher.checks() => {}
        }
    }
}

/// What the parts work with, once per server.
struct Services {
    agent: AgentLogins,
    github: GitHub,
    branches: Arc<BranchLookup>,
    summaries: Arc<Summaries>,
    discovery: Discovery,
    claims: Claims,
    settlement: Settlement,
    repositories: Repositories,
    sign_in: Arc<SignIn>,
    listing: Arc<Listing>,
    live: Arc<Live>,
    media: Arc<Fetcher>,
    settings: Arc<dyn SettingsReader>,
    guides: Arc<Guides>,
    shells: Want<dyn ProjectShells>,
    notices: Arc<Notices>,
    links: LinkReader,
}

/// `input` as one that wants no earlier answer.
fn strict(mut input: Value) -> Value {
    input["allowStale"] = Value::Bool(false);
    input
}

/// Made at its first use: features get their services only after all have
/// registered.
#[derive(Clone)]
struct Shared(Arc<LazyLock<Services, Box<dyn FnOnce() -> Services + Send>>>);

impl Shared {
    /// The setting `removeAgentCreditsOnMerge` of the project `input` names.
    fn removes_agent_credits(&self, input: &Value) -> bool {
        let settings = self.0.settings.current();
        let own = input["projectId"].as_str().and_then(|wanted| {
            let mut overrides = settings.project_settings_overrides.iter();
            let (_, own) = overrides.find(|(id, _)| id.as_str() == wanted)?;
            own.remove_agent_credits_on_merge
        });
        own.unwrap_or(settings.remove_agent_credits_on_merge)
    }

    /// Readers hold what is no longer so of the pull request `input` names.
    async fn changed(&self, input: &Value, reason: &'static str) {
        let reference = serde_json::from_value::<PullRequestRef>(input.clone()).ok();
        // A write on a stack changes pull requests it does not name.
        let stack = !input["stackNumber"].is_null();
        self.0
            .summaries
            .invalidate(reference.as_ref().filter(|_| !stack));
        self.0.listing.invalidate();
        let mut scope = match reference {
            Some(_) => Some(self.0.listing.scope_of_reference(input).await),
            None => None,
        };
        if stack && let Some(Value::Object(scope)) = &mut scope {
            scope.remove("reference");
        }
        self.refresh(scope, reason);
    }

    /// A write on a pull request. It goes on when the caller gives up, so
    /// readers are told of what GitHub did all the same.
    async fn act(&self, method: &str, mut input: Value) -> Result<Value, RpcError> {
        if method == "runAction"
            && matches!(
                input["action"].as_str(),
                Some("merge" | "enable-auto-merge")
            )
        {
            // The server's to decide, whatever a client sent.
            input["removeAgentCreditsOnMerge"] = self.removes_agent_credits(&input).into();
        }
        let (shared, method) = (self.clone(), method.to_owned());
        let done = detached(async move { shared.written(&method, input).await });
        done.await
            .map_err(|error| RpcError::Die(error.to_string()))?
    }

    async fn written(&self, method: &str, input: Value) -> Result<Value, RpcError> {
        let done = self.0.listing.act(method, &input).await;
        // A refusal means readers hold what is no longer so.
        self.changed(&input, "mutation").await;
        let root = done.map_err(RpcError::Fail)?;
        self.0.branches.forget(&root);
        if method == "runAction" {
            if input["action"] == "merge" {
                let settlement = &self.0.settlement;
                settlement.confirm_merge_on(&self.0.listing, &input).await;
            }
            self.sync(&input).await;
        }
        // `runAction` may answer with a summary; without one the client reads again.
        Ok(Value::Null)
    }

    /// `linkStack`, which like a write goes on when the caller gives up.
    async fn link(&self, mut input: Value) -> Result<Value, Value> {
        let linked = self.0.listing.link_stack(&input).await?;
        if !linked.is_null() {
            // Every layer's held stack is stale, not just this one's.
            input["stackNumber"] = linked["number"].clone();
            self.changed(&input, "mutation").await;
        }
        Ok(linked)
    }

    /// Tells readers, the settling of threads among them, to read again.
    fn refresh(&self, scope: Option<Value>, reason: &str) {
        self.0.live.refresh(scope, reason);
        self.0.settlement.refreshed();
    }

    /// `pullRequests.invalidate`: a person asked for what is true now.
    async fn invalidate(&self, payload: Value) -> Result<Value, RpcError> {
        let input: PullRequestInvalidateInput = decode(payload)?;
        let reference = input.reference.flatten();
        let named = reference.as_ref().map(serde_json::to_value).transpose();
        let named = named.map_err(|error| RpcError::Die(error.to_string()))?;
        if input.files_viewed_only.flatten() == Some(true) {
            self.0.listing.forget_viewed(named.as_ref());
            return Ok(Value::Null);
        }
        self.0.summaries.invalidate(reference.as_ref());
        match &named {
            // One pull request's answers, and no other's.
            Some(named) => self.0.listing.forget_named(named).await,
            None => self.0.listing.invalidate(),
        }
        let scope = match named {
            Some(named) => {
                self.sync(&named).await;
                Some(self.0.listing.scope_of_reference(&named).await)
            }
            None => None,
        };
        self.refresh(scope, "invalidate");
        Ok(Value::Null)
    }

    /// `pullRequests.reportState`: a reader saw a pull request in a state, so
    /// what was read of it before may no longer be so.
    async fn report_state(&self, payload: Value) -> Result<Value, RpcError> {
        let input: PullRequestReportStateInput = decode(payload)?;
        let named = serde_json::to_value(&input.reference);
        let named = named.map_err(|error| RpcError::Die(error.to_string()))?;
        let repository = self.0.listing.addressed(&named).await;
        let repository = repository.map_err(RpcError::Fail)?;
        let number = named["number"].as_u64().unwrap_or_default();
        let state = serde_json::to_value(input.state).unwrap_or_default();
        let state = state.as_str().unwrap_or_default();
        let key = ref_key("reported", &repository, number);
        if self.0.live.reported(key, state, input.is_draft.flatten()) {
            self.0.summaries.invalidate(Some(&input.reference));
            let notices = &self.0.notices;
            notices.request_reference(&named, Some(&repository.host));
            if state == "merged" {
                let mut merged = named;
                merged["repository"] = json!(repository.name);
                self.0.settlement.confirm_merge(&merged).await;
            }
        }
        Ok(Value::Null)
    }
}

/// Follows the events for what the server says about pull requests by itself.
struct Follow {
    services: Shared,
    reads: Want<dyn Reads>,
}

/// The run of an event that ends it, but for what startup repairs: that is
/// not news.
fn ended(event: &StoredEvent) -> Option<&Run> {
    let repaired = event
        .command_id
        .as_ref()
        .is_some_and(|id| id.as_str().starts_with("command:runtime-reconcile:"));
    match &event.event.body {
        EventBody::RunUpdated(run) if !repaired => matches!(
            run.status,
            RunStatus::Completed
                | RunStatus::Interrupted
                | RunStatus::Failed
                | RunStatus::Cancelled
        )
        .then_some(run),
        _ => None,
    }
}

#[async_trait]
impl Reactor for Follow {
    fn name(&self) -> &'static str {
        "pull-requests"
    }

    fn filter(&self) -> EventFilter {
        EventFilter::All
    }

    fn wants(&self, event: &StoredEvent) -> bool {
        // In the order of the log, as what changed depends on it.
        let body = &event.event.body;
        let kind = body.kind();
        let payload = kind
            .starts_with("thread.")
            .then(|| body.payload_json().ok());
        let live = &self.services.0.live;
        live.follow(
            kind,
            event.event.thread_id.as_str(),
            event.event.occurred_at.epoch_millis(),
            payload.flatten().as_ref(),
        );
        ended(event).is_some()
    }

    async fn handle(&self, event: &StoredEvent) -> Result<(), Cause> {
        let services = &self.services.0;
        let (Some(run), Some(reads)) = (ended(event), self.reads.get()) else {
            return Ok(());
        };
        if !services.live.ends(run.id.as_str()) {
            return Ok(());
        }
        let thread = reads.find_thread(&run.thread_id).await;
        let Some(thread) = thread.map_err(cause)? else {
            return Ok(());
        };
        let project = thread.project_id.as_str();
        let (scope, projects) = services.listing.turn_ended(project).await;
        services.summaries.invalidate_projects(&projects);
        self.services.refresh(Some(scope), "turn");
        Ok(())
    }
}

/// The settings as the client reads them: the login Settings choose per host.
struct Hosts(Arc<dyn SettingsReader>, Want<dyn SecretReader>);

impl Hosts {
    /// The saved entry of `host` and the secret providers.
    fn of(&self, host: &str) -> (Value, Value) {
        let settings = self.0.current();
        let saved = settings.source_control_hosts.get(host);
        (
            serde_json::to_value(saved).unwrap_or_default(),
            serde_json::to_value(&settings.secret_providers).unwrap_or_default(),
        )
    }
}

impl LoginSettings for Hosts {
    fn host(&self, kind: &str) -> (Value, Value) {
        self.of(kind)
    }

    fn secrets(&self) -> Option<Arc<dyn SecretReader>> {
        self.1.get().cloned()
    }
}

impl HostSettings for Hosts {
    fn secrets(&self) -> Option<Arc<dyn SecretReader>> {
        self.1.get().cloned()
    }

    fn github(&self) -> (Value, Value) {
        let (saved, providers) = self.of("github");
        (decoded_settings(&saved), providers)
    }

    fn bitbucket(&self) -> (Value, Value) {
        self.of("bitbucket")
    }
}

struct Needs {
    environment: Vec<(OsString, OsString)>,
    endpoints: EndpointsFor,
    options: Need<ServerOptions>,
    env: Need<Env>,
    settings: Need<dyn SettingsReader>,
    secrets: Want<dyn SecretReader>,
    projects: Want<dyn ProjectFolders>,
    shells: Want<dyn ProjectShells>,
    sign_ins: Want<dyn SignInStore>,
    web: Web,
    hosted: Option<(Arc<dyn Http>, Arc<dyn Tools>)>,
    store: Need<Store>,
    model: Want<dyn ReviewGuideModel>,
    stopping: CancellationToken,
    writes: TaskTracker,
}

impl Needs {
    fn build(self) -> Services {
        let env = self.env.get();
        let options = self.options.get();
        let base = options.base_dir.clone();
        let hosts = Hosts(Arc::clone(self.settings.get()), self.secrets);
        let hosts = Arc::new(hosts);
        let settings: Arc<dyn HostSettings> = Arc::clone(&hosts) as _;
        let mut github = GitHub::new(GitHubConfig {
            gh: GhProcess {
                program: "gh".into(),
                env: self.environment.clone(),
                cwd: base.clone(),
            },
            clock: Arc::clone(&env.clock),
            settings: Arc::clone(&settings),
            endpoints: self.endpoints,
        });
        // The sign-in needs the app this server is told of.
        let flags = self
            .environment
            .iter()
            .find(|(name, _)| name == "T3CODE_FEATURE_FLAGS")
            .and_then(|(_, value)| value.to_str());
        if let (Some(client_id), Some(store)) = (app_client_id(flags), self.sign_ins.get()) {
            github = github.with_app(AppConfig {
                client_id,
                store: Arc::clone(store),
                web: self.web,
            });
        }
        let variables: HashMap<String, String> = self
            .environment
            .iter()
            .filter_map(|(name, value)| Some((name.to_str()?.into(), value.to_str()?.into())))
            .collect();
        let forge_env = self.environment.clone();
        // GitCafe and TanStack Source are asked over this.
        let (http, tools) = match self.hosted {
            Some(own) => own,
            None => (Network::shared(), Arc::new(Processes) as Arc<dyn Tools>),
        };
        let logins = Logins::new(
            tools,
            hosts,
            Arc::clone(&env.clock),
            options.cwd.to_string_lossy().into_owned(),
        );
        let hosted = Arc::new(Api { http, logins });
        let discovery = Discovery::new(
            github.clone(),
            Arc::clone(&settings),
            self.environment.clone(),
            options.cwd.clone(),
            Arc::clone(&env.clock),
        )
        .with_hosted(Arc::clone(&hosted));
        let mut git = GitSettings::new(self.environment.into_iter().collect());
        // A folder under the state directory never belongs to a repository
        // around it.
        git.ceiling = Some(base);
        let git = GitDriver::new(git, Arc::clone(&env.uuids)).with_clock(Arc::clone(&env.clock));
        let clock = Arc::clone(&env.clock);
        let home = variables.get("HOME").map(PathBuf::from).unwrap_or_default();
        let guides = Guides::new(guides::Parts {
            store: self.store.get().as_ref().clone(),
            model: self.model.get().map(Arc::clone),
            settings: Arc::clone(self.settings.get()),
            git: git.clone(),
            env: Env::clone(env),
            worktrees: options.base_dir.join("worktrees"),
            home: home.clone(),
            stopping: self.stopping,
            writes: self.writes,
        });
        let default_host = variables.get("GH_HOST").cloned();
        let repositories = Repositories::new(
            git.clone(),
            github.clone(),
            home,
            options.cwd.clone(),
            default_host,
        )
        .with_clock(Arc::clone(&env.clock))
        .with_gitlab(variables.clone())
        .with_hosts(variables.clone(), Arc::clone(&settings))
        .with_hosted(Arc::clone(&hosted));
        let sign_in = Arc::new(SignIn::new(github.clone()));
        let claims = Claims::new(forge_env, Arc::clone(&env.clock), github.clone());
        let glab_env = variables.clone();
        let media_env = variables.clone();
        let links = LinkReader::new(
            github.clone(),
            variables.clone(),
            git.clone(),
            Arc::clone(&env.clock),
        );
        let notices = Arc::new(Notices::default());
        let origin = OriginHost::new(variables.clone(), Arc::clone(&env.clock));
        let branches = BranchLookup::new(git.clone(), github.clone(), variables.clone())
            .with_origin(origin.clone())
            .with_bitbucket(variables.clone(), Arc::clone(&settings))
            .with_azure(variables)
            .with_hosted(Arc::clone(&hosted));
        let branches = Arc::new(branches.with_notices(Arc::clone(&notices)));
        // Upstream keeps them in `caches/pull-requests` of the state.
        let kept = options.base_dir.join("caches").join("pull-requests");
        let kept = Arc::new(Kept::new(kept, Arc::clone(&env.clock)));
        let listing = Listing::new(
            github.clone(),
            git.clone(),
            self.shells.clone(),
            Arc::clone(&env.clock),
        )
        .with_forgejo(glab_env.clone())
        .with_bitbucket(glab_env.clone(), Arc::clone(&settings))
        .with_azure(glab_env.clone())
        .with_gitcafe(Arc::clone(&hosted), Arc::clone(&env.uuids))
        .with_hosted(hosted)
        .with_origin(origin)
        .with_gitlab(glab_env)
        .with_sign_in(Arc::clone(&sign_in))
        .with_notices(Arc::clone(&notices))
        .with_kept(Arc::clone(&kept))
        .with_store(self.store.get().as_ref().clone());
        let listing = Arc::new(listing);
        let summaries = Summaries::new(git.clone(), github.clone(), self.projects, clock)
            .with_listing(Arc::clone(&listing));
        let summaries = summaries.with_readings(listing.readings()).with_kept(kept);
        let summaries = Arc::new(summaries);
        let live = Arc::new(Live::new(Arc::clone(&env.clock), env.uuids.v4()));
        let media = Arc::new(media::of(
            github.clone(),
            media_env,
            options.cwd.clone(),
            Arc::clone(&env.clock),
        ));
        let agent = AgentLogins::new(git.clone(), github.clone());
        let settlement = Settlement::new(
            Arc::clone(&summaries),
            Arc::clone(&branches),
            git,
            Arc::clone(&env.clock),
        );
        Services {
            agent,
            github,
            branches,
            claims,
            summaries,
            discovery,
            settlement,
            repositories,
            sign_in,
            listing,
            live,
            media,
            settings: Arc::clone(self.settings.get()),
            guides,
            shells: self.shells,
            notices,
            links,
        }
    }
}

#[async_trait]
impl HostMedia for Shared {
    fn claim(&self, url: &str) -> Option<HostMediaUrl> {
        media::claimed(&self.0.settings.current(), url)
    }

    async fn fetch(&self, mut request: HostMediaRequest) -> Result<Option<HostMediaAnswer>, Cause> {
        // A client that does not name the repository means the checkout's.
        if request.repository.is_none() {
            let key = self.0.settlement.repository_key(&request.cwd).await;
            let ours = key
                .as_deref()
                .and_then(|key| key.strip_prefix("github.com/"));
            request.repository = ours.map(str::to_owned);
        }
        self.0.media.fetch(&request).await
    }
}

/// A checkout whose forge is not GitHub, or cannot be told, adds nothing
/// (`AgentSourceControlEnvironment.forCheckout`).
#[async_trait]
impl ForgeEnvironment for Shared {
    async fn for_checkout(&self, cwd: &str) -> BTreeMap<String, Secret> {
        let Some(shells) = self.0.shells.get() else {
            return BTreeMap::new();
        };
        let identity = shells.identity(cwd).await;
        let provider = identity.and_then(|identity| identity.provider);
        if provider.is_none_or(|provider| provider.as_str() != "github") {
            return BTreeMap::new();
        }
        let token = self.0.agent.token_for(Path::new(cwd)).await;
        let variable = token.map(|token| ("GH_TOKEN".to_owned(), token));
        variable.into_iter().collect()
    }
}

#[async_trait]
impl ForgeLogins for Shared {
    async fn refine(&self, identity: RepositoryIdentity) -> RepositoryIdentity {
        self.0.claims.refine(identity).await
    }
}

#[async_trait]
impl BranchPullRequests for Shared {
    async fn branch_pull_request(
        &self,
        head: BranchHead<'_>,
        refresh_missing: bool,
    ) -> BranchPullRequest {
        self.0
            .branches
            .branch_pull_request(head, refresh_missing)
            .await
    }

    fn forget(&self, cwd: &str) {
        self.0.branches.forget(cwd);
    }
}

#[async_trait]
impl SettlementPullRequests for Shared {
    async fn summary(
        &self,
        reference: &PullRequestReference,
        bypass_cache: bool,
    ) -> Result<PullRequestSummary, Cause> {
        self.0.settlement.summary(reference, bypass_cache).await
    }

    async fn branch_pull_request(
        &self,
        cwd: &str,
        branch: &str,
        lookup: Lookup,
    ) -> Result<Option<CheckoutPullRequest>, Cause> {
        SettlementPullRequests::branch_pull_request(&self.0.settlement, cwd, branch, lookup).await
    }

    async fn invalidate_status(&self, cwd: &str) {
        self.0.settlement.invalidate_status(cwd).await;
    }

    async fn repository_key(&self, workspace_root: &str) -> Option<String> {
        self.0.settlement.repository_key(workspace_root).await
    }

    fn merges(&self) -> BoxStream<'static, PullRequestMerge> {
        self.0.settlement.merges()
    }

    fn refreshes(&self) -> BoxStream<'static, ()> {
        self.0.settlement.refreshes()
    }
}

#[async_trait]
impl PullRequestCreation for Shared {
    async fn pushed(&self, project: &str) {
        // The push can have opened or moved a pull request of any repository,
        // so listings are read again too, and everyone who shows one.
        let (_, projects) = self.0.listing.turn_ended(project).await;
        self.0.listing.invalidate();
        self.0.summaries.invalidate_projects(&projects);
        self.refresh(None, "turn-pushed");
    }

    async fn published_head(
        &self,
        cwd: &str,
        branch: &str,
        upstream_ref: Option<&str>,
        remote_name: Option<&str>,
    ) -> PublishedHead {
        self.0
            .branches
            .published_head(cwd, branch, upstream_ref, remote_name)
            .await
    }

    async fn open_pull_request(
        &self,
        cwd: &str,
        head: &PublishedHead,
        base: Option<&str>,
    ) -> Result<Option<OpenPullRequest>, ForgeFailure> {
        self.0.branches.open_pull_request(cwd, head, base).await
    }

    async fn default_branch(&self, cwd: &str) -> Result<Option<String>, ForgeFailure> {
        self.0.branches.default_branch(cwd).await
    }

    async fn create_pull_request(
        &self,
        cwd: &str,
        head: &PublishedHead,
        base: &str,
        title: &str,
        body: &str,
    ) -> Result<(), ForgeFailure> {
        let branches = &self.0.branches;
        branches
            .create_pull_request(cwd, head, base, title, body)
            .await
    }

    async fn create_draft_pull_request(
        &self,
        cwd: &str,
        head: &PublishedHead,
        base: &str,
        title: &str,
        body: &str,
    ) -> Result<(), ForgeFailure> {
        let branches = &self.0.branches;
        branches
            .create_draft_pull_request(cwd, head, base, title, body)
            .await
    }
}

#[async_trait]
impl RepositoryCloner for Shared {
    fn resolve_destination(&self, typed: &str) -> PathBuf {
        self.0.repositories.resolve_destination(typed)
    }

    async fn prepare(&self, input: &Value) -> Result<CloneSource, Value> {
        self.0.repositories.prepare(input).await
    }

    async fn clone_to(
        &self,
        source: &CloneSource,
        folder: &Path,
        progress: UnboundedSender<CloneProgress>,
        cancel: CancellationToken,
    ) -> Result<(), String> {
        let repositories = &self.0.repositories;
        repositories
            .clone_to(source, folder, progress, cancel)
            .await
    }

    async fn clone_repository(&self, input: &Value) -> Result<Value, Value> {
        self.0.repositories.clone_repository(input).await
    }
}

#[async_trait]
impl PullRequestCheckout for Shared {
    async fn pull_request(
        &self,
        cwd: &str,
        reference: &str,
    ) -> Result<NamedPullRequest, ForgeFailure> {
        self.0.branches.pull_request(cwd, reference).await
    }

    async fn check_out(&self, cwd: &str, reference: &str) -> Result<(), ForgeFailure> {
        self.0.branches.check_out(cwd, reference).await
    }

    async fn clone_urls(
        &self,
        cwd: &str,
        host: &str,
        repository: &str,
    ) -> Result<CloneUrls, ForgeFailure> {
        self.0.branches.clone_urls(cwd, host, repository).await
    }

    async fn remote_url(&self, cwd: &str, remote: &str) -> Option<String> {
        self.0.branches.remote_url(cwd, remote).await
    }

    fn repository_key(&self, url: &str) -> String {
        self.0.branches.repository_key(url)
    }

    fn is_ssh(&self, url: &str) -> bool {
        self.0.branches.is_ssh(url)
    }
}

#[async_trait]
impl LinkSubjects for Shared {
    fn reads(&self, url: &str) -> bool {
        self.0.links.reads(url)
    }

    async fn subject(&self, cwd: &str, url: &str) -> Option<LinkSubject> {
        self.0.links.subject(cwd, url).await
    }
}

#[async_trait]
impl PullRequestActions for Shared {
    async fn pull_requests(&self, method: &str, input: Value) -> Result<Value, Value> {
        let listing = &self.0.listing;
        match method {
            "reviewGuide" => self.0.guides.get(self, &input).await,
            // For the agents' tools: the project a pull request is read from.
            "guideProject" => Ok(self.guide_project(&input).await),
            // With `started`, which a client is not told.
            "writeReviewGuide" => {
                let host = Arc::new(self.clone());
                self.0.guides.generate(host, &input).await
            }
            // For the agents' tools: an agent links again what it wants read.
            "requestSync" => {
                self.sync(&input).await;
                Ok(Value::Null)
            }
            "list" => listing.list(&input).await,
            // The agents' tools decide by it, so never an earlier answer.
            "detail" => listing.detail(&strict(input)).await,
            // For a workflow's wait on checks, which goes by what is missing too.
            WATCHED_DETAIL => {
                // On the heap: within this one it would take a debug build's
                // stack for every other call as well.
                let detail = Box::pin(listing.fresh_detail(&input)).await;
                detail.map_err(failed("detail"))
            }
            "activity" => listing.activity(&input).await,
            "diff" => listing.diff(&input).await,
            "stack" => listing.stack(&input).await,
            // A merge there lands the layers below on its own
            // (`mergeLandsStack`): it is sent with no stack to pin.
            "mergeLandsStack" => Ok(listing.on_tanstack(&input).await.is_some().into()),
            "freshStack" => listing.fresh_stack(&input).await,
            "linkStack" => {
                let shared = self.clone();
                let done = detached(async move { shared.link(input).await });
                done.await
                    .unwrap_or_else(|error| Err(operation_failed(method, &error.to_string())))
            }
            "artifacts" => listing.artifacts(&input).await,
            "threadComments" => listing.thread_comments(&input).await,
            "reviewerCandidates" => listing.choices(method, &input).await,
            "checkLogs" => {
                if let Some(read) = listing.bitbucket_check_logs(&input).await {
                    return read;
                }
                if let Some(read) = listing.tanstack_check_logs(&input).await {
                    return read;
                }
                if let Some(read) = listing.gitcafe_check_logs(&input).await {
                    return read;
                }
                let detail = listing.detail(&strict(input.clone())).await?;
                let checks = detail["checks"].as_array().map(Vec::as_slice);
                listing.check_logs(&input, checks.unwrap_or_default()).await
            }
            "rerunChecks" => {
                // A failed job read a while ago may have run again since.
                listing.invalidate();
                let done = if let Some(done) = listing.bitbucket_rerun_checks(&input).await {
                    done
                } else if let Some(done) = listing.tanstack_rerun_checks(&input).await {
                    done
                } else if let Some(done) = listing.gitcafe_rerun_checks(&input).await {
                    done
                } else {
                    let detail = listing.detail(&strict(input.clone())).await?;
                    let checks = detail["checks"].as_array().map(Vec::as_slice);
                    listing
                        .rerun_checks(&input, checks.unwrap_or_default())
                        .await
                };
                // A failure can follow a run that already started again.
                self.changed(&input, "checks-rerun").await;
                done
            }
            "summary" => {
                if let Some(read) = self.0.listing.asked_summary(&input).await {
                    return read.map_err(|failure| failure.wire());
                }
                if let Some(read) = self.0.listing.asked_azure_summary(&input).await {
                    return read;
                }
                if let Some(read) = self.0.listing.gitcafe_asked_summary(&input).await {
                    return read.map_err(|failure| failure.wire());
                }
                if let Some(read) = self.0.listing.asked_origin_summary(&input).await {
                    return read;
                }
                let reference: PullRequestRef = serde_json::from_value(input)
                    .map_err(|error| operation_failed(method, &error.to_string()))?;
                let read = self.0.summaries.summary(&reference, true).await;
                read.map_err(|failure| failure.wire())
            }
            "runAction"
            | "comment"
            | "submitReview"
            | "update"
            | "replyToThread"
            | "setThreadResolution"
            | "setLabels"
            | "requestReviewers" => match self.act(method, input).await {
                Ok(done) => Ok(done),
                Err(RpcError::Fail(error)) => Err(error),
                Err(RpcError::Die(error)) => Err(operation_failed(method, &error)),
                Err(error @ RpcError::Interrupted) => {
                    Err(operation_failed(method, &format!("{error:?}")))
                }
            },
            _ => Err(operation_failed(method, "Not built.")),
        }
    }
}

fn operation_failed(operation: &str, detail: &str) -> Value {
    json!({ "_tag": "PullRequestOperationError", "operation": operation, "detail": detail })
}

/// `github_app_client_id` of the `T3CODE_FEATURE_FLAGS` list; none when the list is invalid.
fn app_client_id(flags: Option<&str>) -> Option<String> {
    feature_flags::parse(flags).ok()?.github_app_client_id
}

/// The pull request of each branch a status is shown for.
pub struct PullRequestsFeature {
    environment: Vec<(OsString, OsString)>,
    endpoints: EndpointsFor,
    web: Web,
    hosted: Option<(Arc<dyn Http>, Arc<dyn Tools>)>,
}

impl PullRequestsFeature {
    /// `environment` is what git and `gh` run with, and where `GH_TOKEN` is
    /// looked for.
    pub fn new(environment: impl IntoIterator<Item = (OsString, OsString)>) -> Self {
        Self {
            environment: environment.into_iter().collect(),
            endpoints: Arc::new(api_endpoints),
            web: Arc::new(web_address),
            hosted: None,
        }
    }

    /// What `GitCafe` and TanStack Source are asked over, and what their tokens
    /// are read from, for a test with a host of its own.
    #[must_use]
    pub fn with_hosted_stand(mut self, http: Arc<dyn Http>, tools: Arc<dyn Tools>) -> Self {
        self.hosted = Some((http, tools));
        self
    }

    /// Where the sign-in pages of a host are, for such a test.
    #[must_use]
    pub fn with_web(mut self, web: Web) -> Self {
        self.web = web;
        self
    }

    /// Where the requests for a host go, for a test with a GitHub of its own.
    #[must_use]
    pub fn with_endpoints(mut self, endpoints: EndpointsFor) -> Self {
        self.endpoints = endpoints;
        self
    }
}

impl Default for PullRequestsFeature {
    fn default() -> Self {
        Self::new(std::env::vars_os())
    }
}

fn decode<T: DeserializeOwned>(payload: Value) -> Result<T, RpcError> {
    serde_json::from_value(payload).map_err(|error| RpcError::Die(error.to_string()))
}

fn register_methods(app: &mut Registry, services: &Shared) {
    let shared = services.clone();
    app.unary(
        "sourceControl.lookupRepository",
        move |request: RpcRequest| {
            let shared = shared.clone();
            async move {
                let found = shared.0.repositories.lookup(&request.payload).await;
                found.map_err(RpcError::Fail)
            }
        },
    );
    let shared = services.clone();
    app.unary(
        "sourceControl.cloneRepository",
        move |request: RpcRequest| {
            let shared = shared.clone();
            async move {
                let done = shared.0.repositories.clone_repository(&request.payload);
                done.await.map_err(RpcError::Fail)
            }
        },
    );
    let shared = services.clone();
    let login = app.wants::<dyn LoginPath>();
    app.unary("server.discoverSourceControl", move |_: RpcRequest| {
        let (shared, login) = (shared.clone(), login.clone());
        async move {
            // A tool installed since the start resolves here and in every
            // later spawn (`SourceControlDiscovery.ts`).
            if let Some(login) = login.get() {
                login.reread(Rescan::SourceControl).await;
            }
            Ok(shared.0.discovery.discover().await)
        }
    });
    let shared = services.clone();
    app.unary("pullRequests.list", move |request: RpcRequest| {
        let shared = shared.clone();
        async move {
            let listed = shared.0.listing.list(&request.payload).await;
            listed.map_err(RpcError::Fail)
        }
    });
    let shared = services.clone();
    app.unary("pullRequests.listStats", move |request: RpcRequest| {
        let shared = shared.clone();
        async move {
            let counted = shared.0.listing.list_stats(&request.payload).await;
            counted.map_err(RpcError::Fail)
        }
    });
    let shared = services.clone();
    guarded(app, services, "detail", move |request: RpcRequest| {
        let shared = shared.clone();
        async move {
            let detail = shared.0.listing.detail(&request.payload).await;
            detail.map_err(RpcError::Fail)
        }
    });
    for method in ["runAction", "comment", "submitReview", "update"] {
        let shared = services.clone();
        guarded(app, services, method, move |request: RpcRequest| {
            let shared = shared.clone();
            async move { shared.act(method, request.payload).await }
        });
    }
    register_source_control(app, services);
    register_talk(app, services);
    register_viewed(app, services);
    register_page(app, services);
    register_around(app, services);
    register_parts(app, services);
    register_routing(app, services);
    let shared = services.clone();
    guarded(app, services, "activity", move |request: RpcRequest| {
        let shared = shared.clone();
        async move {
            let activity = shared.0.listing.activity(&request.payload).await;
            activity.map_err(RpcError::Fail)
        }
    });
    let shared = services.clone();
    let route = crate::http::diff_route(
        app.needs::<dyn SessionCheck>(),
        app.needs::<Env>(),
        move |input| {
            let shared = shared.clone();
            async move { shared.0.listing.diff(&input).await }
        },
    );
    app.http(Method::POST, "/api/pull-requests/diff", route);
    let shared = services.clone();
    guarded(app, services, "summary", move |request: RpcRequest| {
        let shared = shared.clone();
        async move {
            let reference: PullRequestRef = decode(request.payload.clone())?;
            if let Some(read) = shared.0.listing.asked_summary(&request.payload).await {
                return read.map_err(|failure| RpcError::Fail(failure.wire()));
            }
            if let Some(read) = shared.0.listing.asked_azure_summary(&request.payload).await {
                return read.map_err(RpcError::Fail);
            }
            if let Some(read) = shared
                .0
                .listing
                .gitcafe_asked_summary(&request.payload)
                .await
            {
                return read.map_err(|failure| RpcError::Fail(failure.wire()));
            }
            if let Some(read) = shared
                .0
                .listing
                .asked_origin_summary(&request.payload)
                .await
            {
                return read.map_err(RpcError::Fail);
            }
            let read = shared.0.summaries.summary(&reference, true).await;
            read.map_err(|failure| RpcError::Fail(failure.wire()))
        }
    });
    let shared = services.clone();
    app.unary("pullRequests.invalidate", move |request: RpcRequest| {
        let shared = shared.clone();
        async move { shared.invalidate(request.payload).await }
    });
    let shared = services.clone();
    app.unary("pullRequests.reportState", move |request: RpcRequest| {
        let shared = shared.clone();
        async move { shared.report_state(request.payload).await }
    });
}

/// `sourceControl.*` but for finding and cloning, which the projects share.
fn register_source_control(app: &mut Registry, services: &Shared) {
    let shared = services.clone();
    app.unary("sourceControl.publishHost", move |request: RpcRequest| {
        let shared = shared.clone();
        async move {
            let input = read_as::<SourceControlPublishHostInput>(request.payload)?;
            Ok(shared.0.repositories.publish_host(&input).await)
        }
    });
    let shared = services.clone();
    let shells = app.wants::<dyn ProjectShells>();
    let checkouts = app.wants::<dyn GitActionHost>();
    app.unary(
        "sourceControl.publishRepository",
        move |request: RpcRequest| {
            let shared = shared.clone();
            let (shells, checkouts) = (shells.clone(), checkouts.clone());
            async move {
                let input = read_as::<SourceControlPublishRepositoryInput>(request.payload)?;
                let done = shared.0.repositories.publish(&input).await;
                // A failed push still leaves the new remote added.
                let cwd = input["cwd"].as_str().unwrap_or_default();
                if let Some(shells) = shells.get() {
                    shells.refresh_identity(cwd).await;
                }
                if let Some(checkouts) = checkouts.get() {
                    checkouts.refresh_status(cwd).await;
                }
                done.map_err(RpcError::Fail)
            }
        },
    );
    let shared = services.clone();
    app.unary("sourceControl.appAccess", move |request: RpcRequest| {
        let shared = shared.clone();
        async move {
            let input = read_as::<SourceControlAppAccessInput>(request.payload)?;
            Ok(shared.0.sign_in.access(&input).await)
        }
    });
    let shared = services.clone();
    app.unary("sourceControl.signInStart", move |request: RpcRequest| {
        let shared = shared.clone();
        async move {
            let input = read_as::<SourceControlSignInInput>(request.payload)?;
            shared.0.sign_in.start(&input).await.map_err(RpcError::Fail)
        }
    });
    let shared = services.clone();
    app.unary("sourceControl.signInWait", move |request: RpcRequest| {
        let shared = shared.clone();
        async move {
            let input = read_as::<SourceControlSignInInput>(request.payload)?;
            shared.0.sign_in.wait(&input).await.map_err(RpcError::Fail)
        }
    });
    let shared = services.clone();
    app.unary("sourceControl.signInCancel", move |request: RpcRequest| {
        let shared = shared.clone();
        async move {
            let input = read_as::<SourceControlSignInInput>(request.payload)?;
            let done = shared.0.sign_in.cancel(&input).await;
            done.map_err(RpcError::Fail)
        }
    });
    let shared = services.clone();
    app.unary("sourceControl.starred", move |request: RpcRequest| {
        let shared = shared.clone();
        async move {
            let input = read_as::<SourceControlStarredInput>(request.payload)?;
            Ok(Value::Bool(shared.0.repositories.starred(&input).await))
        }
    });
    let shared = services.clone();
    app.unary("sourceControl.star", move |request: RpcRequest| {
        let shared = shared.clone();
        async move {
            let input = read_as::<SourceControlStarredInput>(request.payload)?;
            Ok(Value::Bool(shared.0.repositories.star(&input).await))
        }
    });
}

/// A method about one pull request, which a client may ask to have answered as
/// one account (`withPullRequestViewer`, `ws.ts`).
struct Guarded<H> {
    services: Shared,
    handler: H,
}

#[async_trait]
impl<H: Unary> Unary for Guarded<H> {
    async fn call(&self, request: RpcRequest) -> Result<Value, RpcError> {
        let listing = &self.services.0.listing;
        let verified = listing.verify_route(&request.payload).await;
        match verified.map_err(RpcError::Fail)? {
            Some(route) => route.keep(self.handler.call(request)).await,
            None => self.handler.call(request).await,
        }
    }
}

fn guarded(app: &mut Registry, services: &Shared, method: &str, handler: impl Unary + 'static) {
    let services = services.clone();
    app.unary(
        &format!("pullRequests.{method}"),
        Guarded { services, handler },
    );
}

/// The payload as upstream's schema reads it, strings trimmed.
fn read_as<T: DeserializeOwned + Serialize>(payload: Value) -> Result<Value, RpcError> {
    let input: T = decode(payload)?;
    serde_json::to_value(input).map_err(|error| RpcError::Die(error.to_string()))
}

fn register_write<T>(app: &mut Registry, services: &Shared, method: &'static str)
where
    T: DeserializeOwned + Serialize + 'static,
{
    let shared = services.clone();
    guarded(app, services, method, move |request: RpcRequest| {
        let shared = shared.clone();
        async move { shared.act(method, read_as::<T>(request.payload)?).await }
    });
}

fn register_choices<T>(app: &mut Registry, services: &Shared, method: &'static str)
where
    T: DeserializeOwned + Serialize + 'static,
{
    let shared = services.clone();
    guarded(app, services, method, move |request: RpcRequest| {
        let shared = shared.clone();
        async move {
            let input = read_as::<T>(request.payload)?;
            let found = shared.0.listing.choices(method, &input).await;
            found.map_err(RpcError::Fail)
        }
    });
}

/// The reads of one part of a page, asked when a reader opens it.
fn register_parts(app: &mut Registry, services: &Shared) {
    let shared = services.clone();
    guarded(
        app,
        services,
        "diffFileContents",
        move |request: RpcRequest| {
            let shared = shared.clone();
            async move {
                let input = read_as::<PullRequestDiffFileContentsInput>(request.payload)?;
                let read = shared.0.listing.diff_file_contents(&input).await;
                read.map_err(RpcError::Fail)
            }
        },
    );
    let shared = services.clone();
    guarded(
        app,
        services,
        "threadComments",
        move |request: RpcRequest| {
            let shared = shared.clone();
            async move {
                let input = read_as::<PullRequestThreadCommentsInput>(request.payload)?;
                let page = shared.0.listing.thread_comments(&input).await;
                page.map_err(RpcError::Fail)
            }
        },
    );
    let shared = services.clone();
    guarded(app, services, "checks", move |request: RpcRequest| {
        let shared = shared.clone();
        async move {
            let input = read_as::<PullRequestRef>(request.payload)?;
            let checks = shared.0.listing.checks(&input).await;
            checks.map_err(RpcError::Fail)
        }
    });
    let shared = services.clone();
    guarded(app, services, "preview", move |request: RpcRequest| {
        let shared = shared.clone();
        async move {
            let input = read_as::<PullRequestRef>(request.payload)?;
            let preview = shared.0.listing.preview(&input).await;
            preview.map_err(RpcError::Fail)
        }
    });
    let shared = services.clone();
    app.unary("pullRequests.filterOptions", move |request: RpcRequest| {
        let shared = shared.clone();
        async move {
            let input = read_as::<PullRequestFilterOptionsInput>(request.payload)?;
            let found = shared.0.listing.filter_options(&input).await;
            found.map_err(RpcError::Fail)
        }
    });
}

/// Whose account this server reads with, for a client that reaches several.
fn register_routing(app: &mut Registry, services: &Shared) {
    let shared = services.clone();
    app.unary("pullRequests.routing", move |request: RpcRequest| {
        let shared = shared.clone();
        async move {
            let input = read_as::<PullRequestRef>(request.payload)?;
            let route = shared.0.listing.routing(&input).await;
            route.map_err(RpcError::Fail)
        }
    });
    let shared = services.clone();
    app.unary(
        "pullRequests.routingIdentity",
        move |request: RpcRequest| {
            let shared = shared.clone();
            async move {
                let input = read_as::<PullRequestRoutingIdentityInput>(request.payload)?;
                let identity = shared.0.listing.routing_identity(&input).await;
                identity.map_err(RpcError::Fail)
            }
        },
    );
}

fn register_around(app: &mut Registry, services: &Shared) {
    let shared = services.clone();
    guarded(app, services, "stack", move |request: RpcRequest| {
        let shared = shared.clone();
        async move {
            let input = read_as::<PullRequestRef>(request.payload)?;
            let stack = shared.0.listing.stack(&input).await;
            stack.map_err(RpcError::Fail)
        }
    });
    let shared = services.clone();
    guarded(app, services, "artifacts", move |request: RpcRequest| {
        let shared = shared.clone();
        async move {
            let input = read_as::<PullRequestArtifactsInput>(request.payload)?;
            let page = shared.0.listing.artifacts(&input).await;
            page.map_err(|mut error| {
                // For the agents' tool alone.
                if let Some(error) = error.as_object_mut() {
                    error.remove("forbidden");
                }
                RpcError::Fail(error)
            })
        }
    });
}

/// What the page asks on opening that needs no GitHub, or none yet.
fn register_page(app: &mut Registry, services: &Shared) {
    let shared = services.clone();
    let store = app.needs::<Store>();
    app.unary("pullRequests.linkedThreads", move |request: RpcRequest| {
        let (shared, store) = (shared.clone(), store.clone());
        async move {
            let input = request.payload;
            let number = input["number"].as_u64().unwrap_or_default();
            let named = input["repository"].as_str().unwrap_or_default();
            let host = match input["host"].as_str() {
                Some(host) if named.contains('/') => Some(host.to_owned()),
                _ => shared.0.listing.host_of(&input).await,
            };
            let Some(host) = host else {
                return Ok(json!({ "threads": [] }));
            };
            let linked = linked_threads(store.get(), &host, named, number).await;
            linked.map_err(RpcError::Fail)
        }
    });
    register_guides(app, services);
    let shared = services.clone();
    guarded(
        app,
        services,
        "changeBreakdown",
        move |request: RpcRequest| {
            let shared = shared.clone();
            async move {
                let input = read_as::<PullRequestRef>(request.payload)?;
                let counted = shared.0.listing.change_breakdown(&input).await;
                counted.map_err(RpcError::Fail)
            }
        },
    );
    app.stream(
        "pullRequests.subscribeRefreshes",
        Refreshes(services.clone()),
    );
    app.stream(
        "pullRequests.subscribeLinkedThreadRefreshes",
        LinkedRefreshes(services.clone()),
    );
}

/// The guide of a pull request, and asking for one to be written. A client
/// that watches a run asks again every few seconds: nothing is pushed.
fn register_guides(app: &mut Registry, services: &Shared) {
    let shared = services.clone();
    guarded(app, services, "reviewGuide", move |request: RpcRequest| {
        let shared = shared.clone();
        async move {
            let input = read_as::<PullRequestRef>(request.payload)?;
            let held = shared.0.guides.get(&shared, &input).await;
            held.map_err(RpcError::Fail)
        }
    });
    let shared = services.clone();
    guarded(
        app,
        services,
        "generateReviewGuide",
        move |request: RpcRequest| {
            let shared = shared.clone();
            async move {
                let input = read_as::<PullRequestRef>(request.payload)?;
                let host = Arc::new(shared.clone());
                let asked = shared.0.guides.generate(host, &input).await;
                let mut asked = asked.map_err(RpcError::Fail)?;
                // Told to the agent tool only.
                if let Some(asked) = asked.as_object_mut() {
                    asked.shift_remove("started");
                }
                Ok(asked)
            }
        },
    );
}

/// What a reader of pull requests should read again.
struct Refreshes(Shared);

#[async_trait]
impl Streaming for Refreshes {
    async fn run(&self, request: RpcRequest, sink: &mut dyn RpcSink) -> Result<(), RpcError> {
        self.0.0.live.stream_refreshes(request, sink).await
    }
}

/// A number for every change of which threads are linked to pull requests.
struct LinkedRefreshes(Shared);

#[async_trait]
impl Streaming for LinkedRefreshes {
    async fn run(&self, request: RpcRequest, sink: &mut dyn RpcSink) -> Result<(), RpcError> {
        self.0.0.live.stream_linked(request, sink).await
    }
}

fn register_viewed(app: &mut Registry, services: &Shared) {
    let shared = services.clone();
    guarded(app, services, "filesViewed", move |request: RpcRequest| {
        let shared = shared.clone();
        async move {
            let input = read_as::<PullRequestRef>(request.payload)?;
            let seen = shared.0.listing.files_viewed(&input).await;
            seen.map_err(RpcError::Fail)
        }
    });
    let shared = services.clone();
    guarded(
        app,
        services,
        "setFilesViewed",
        move |request: RpcRequest| {
            let shared = shared.clone();
            async move {
                let input = read_as::<PullRequestSetFilesViewedInput>(request.payload)?;
                let done = shared.0.listing.set_files_viewed(&input).await;
                done.map(|()| Value::Null).map_err(RpcError::Fail)
            }
        },
    );
}

fn register_talk(app: &mut Registry, services: &Shared) {
    register_write::<PullRequestThreadReplyInput>(app, services, "replyToThread");
    register_write::<PullRequestThreadResolutionInput>(app, services, "setThreadResolution");
    register_write::<PullRequestReactionInput>(app, services, "setReaction");
    register_write::<PullRequestCommentUpdateInput>(app, services, "updateComment");
    register_write::<PullRequestLabelChangeInput>(app, services, "setLabels");
    register_write::<PullRequestReviewerRequestInput>(app, services, "requestReviewers");
    register_choices::<PullRequestRef>(app, services, "labelCandidates");
    register_choices::<PullRequestReviewerCandidatesInput>(app, services, "reviewerCandidates");
}

/// Account choices decide who reads which repository, so a change to them
/// drops everything read as the previous account at once and tells readers to
/// ask again.
fn follow_account_choices(app: &mut Registry, services: &Shared) {
    let settings = app.needs::<dyn SettingsReader>();
    let services = services.clone();
    app.on_start(Phase::Background, move |stopping| {
        let (settings, services) = (settings.clone(), services.clone());
        async move {
            let settings = Arc::clone(settings.get());
            let hosts = move |settings: &dyn SettingsReader| {
                let current = settings.current();
                serde_json::to_value(&current.source_control_hosts).unwrap_or_default()
            };
            // Subscribed before the first look, so that no change is missed.
            let mut changes = settings.changes();
            let mut held = hosts(settings.as_ref());
            tokio::spawn(async move {
                let follow = async {
                    while changes.next().await.is_some() {
                        let next = hosts(settings.as_ref());
                        if next != held {
                            held = next;
                            services.0.summaries.invalidate(None);
                            services.0.listing.invalidate();
                            services.0.branches.forget_accounts();
                            services.refresh(None, "invalidate");
                        }
                    }
                };
                stopping.run_until_cancelled(follow).await;
            });
            Ok(())
        }
    });
}

/// A stopping server ends the guides being written and waits until their
/// checkouts are gone.
fn stop_guides(app: &mut Registry, stopping: CancellationToken, writes: TaskTracker) {
    app.on_stop(move || {
        let (stopping, writes) = (stopping.clone(), writes.clone());
        async move {
            stopping.cancel();
            writes.close();
            writes.wait().await;
            Ok(())
        }
    });
}

impl Feature for PullRequestsFeature {
    fn name(&self) -> &'static str {
        "pull-requests"
    }

    fn register(&self, app: &mut Registry) {
        let needs = Needs {
            hosted: self.hosted.clone(),
            environment: self.environment.clone(),
            endpoints: Arc::clone(&self.endpoints),
            options: app.needs::<ServerOptions>(),
            env: app.needs::<Env>(),
            settings: app.needs::<dyn SettingsReader>(),
            secrets: app.wants::<dyn SecretReader>(),
            projects: app.wants::<dyn ProjectFolders>(),
            shells: app.wants::<dyn ProjectShells>(),
            sign_ins: app.wants::<dyn SignInStore>(),
            web: Arc::clone(&self.web),
            store: app.needs::<Store>(),
            model: app.wants::<dyn ReviewGuideModel>(),
            stopping: CancellationToken::new(),
            writes: TaskTracker::new(),
        };
        stop_guides(app, needs.stopping.clone(), needs.writes.clone());
        let services = Shared(Arc::new(LazyLock::new(Box::new(move || needs.build()))));
        app.provides::<dyn GitHubClient>(Arc::new(services.clone()));
        app.provides::<dyn BranchPullRequests>(Arc::new(services.clone()));
        app.provides::<dyn SettlementPullRequests>(Arc::new(services.clone()));
        app.provides::<dyn PullRequestCreation>(Arc::new(services.clone()));
        app.provides::<dyn PullRequestCheckout>(Arc::new(services.clone()));
        app.provides::<dyn LinkSubjects>(Arc::new(services.clone()));
        app.provides::<dyn PullRequestActions>(Arc::new(services.clone()));
        app.provides::<dyn RepositoryCloner>(Arc::new(services.clone()));
        app.provides::<dyn HostMedia>(Arc::new(services.clone()));
        app.provides::<dyn ForgeLogins>(Arc::new(services.clone()));
        app.provides::<dyn ForgeEnvironment>(Arc::new(services.clone()));
        register_methods(app, &services);
        // What a client that sees each name asks or sends is built here.
        app.slot::<EnvironmentCapabilities>().announce(&[
            "pullRequests",
            "pullRequestChecks",
            "linkedThreadRefreshes",
            // The one link of a thread, sent with `thread.metadata.update`.
            "threadPullRequestLinking",
            "threadPullRequestWatch",
            "threadPullRequests",
            "pullRequestStackActions",
        ]);
        let reads = app.wants::<dyn Reads>();
        app.reactor(Arc::new(Follow {
            services: services.clone(),
            reads,
        }));

        let commands = Arc::new(PullRequestCommands::new(
            app.wants::<dyn ProjectFolders>(),
            app.wants::<dyn EventSink>(),
        ));
        for kind in links::TYPES {
            app.command(kind, commands.clone());
        }
        watch_pull_requests(app, &services);
        sync_pull_requests(app, &services);
        follow_account_choices(app, &services);
    }
}
