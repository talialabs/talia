//! The Labs switch and the calls behind it. Upstream: `WorkflowRuntime.ts`,
//! `gate`, and the reads of `WorkflowEngine.ts`.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value};
use talia_app::{ClientSession, Need, ServerOptions, Want};
use talia_auth::LinkSessions;
use talia_contracts_rpc::{
    WorkflowDefinitionChangeResult, WorkflowDefinitionFiles, WorkflowDefinitionProblem,
    WorkflowRunDetail, WorkflowRunsAbout,
};
use talia_kernel::LinkedEnvironments;
use talia_kernel::{
    Dispatcher, Env, IssueActions, ProviderSnapshots, PullRequestActions, Reads, RelayedDelivery,
    ServerLaunches, SettingsReader, WorktreeRestore,
};
use talia_milestones::Hub;
use talia_prims::Zone;
use talia_shell::ProjectShells;
use talia_store::Store;
use tokio::sync::{broadcast, watch};
use tokio::task::JoinHandle;

use crate::definitions::{Definitions, Registered};
use crate::engine::{Engine, Outside};
use crate::error::{Error, OFF};
use crate::exec::{Exec, Folder};
use crate::hooks::{self, Refused};
use crate::host::Host;
use crate::opened::Forge;
use crate::signals::Sender;
use crate::turns::Agents;
use crate::{runs, store, view, watcher};

#[derive(Clone)]
pub(crate) struct Ports {
    pub(crate) store: Need<Store>,
    pub(crate) env: Need<Env>,
    /// Told what the runs do, for those who follow events.
    pub(crate) hub: Want<Hub>,
    pub(crate) options: Need<ServerOptions>,
    pub(crate) settings: Want<dyn SettingsReader>,
    /// Names the client that answered a question.
    pub(crate) clients: Want<dyn LinkSessions>,
    pub(crate) launches: Want<dyn ServerLaunches>,
    pub(crate) dispatcher: Want<dyn Dispatcher>,
    pub(crate) reads: Want<dyn Reads>,
    pub(crate) providers: Want<dyn ProviderSnapshots>,
    pub(crate) projects: Want<dyn ProjectShells>,
    pub(crate) worktrees: Want<dyn WorktreeRestore>,
    pub(crate) linked: Want<dyn LinkedEnvironments>,
    pub(crate) issues: Want<dyn IssueActions>,
    pub(crate) pull_requests: Want<dyn PullRequestActions>,
}

/// What runs while the switch is on.
pub(crate) struct Live {
    pub(crate) definitions: Arc<Definitions>,
    pub(crate) engine: Arc<Engine>,
    watching: JoinHandle<()>,
    going: JoinHandle<()>,
    stopping: JoinHandle<()>,
}

#[derive(Clone)]
pub(crate) enum Switch {
    /// The settings have not been looked at yet; calls wait.
    Starting,
    Off,
    On(Arc<Live>),
}

pub(crate) struct Service {
    pub(crate) ports: Ports,
    switch: watch::Sender<Switch>,
    /// The id of each run that changed.
    pub(crate) changes: broadcast::Sender<String>,
    turning: tokio::sync::Mutex<()>,
}

/// The folder or the one file the environment names instead of `<home>/workflows`.
const OVERRIDE: &str = "TALIA_WORKFLOWS";
/// The `node` to run definitions with, instead of the one on `PATH`.
const NODE: &str = "TALIA_NODE";

impl Service {
    pub(crate) fn new(ports: Ports) -> Self {
        Self {
            ports,
            switch: watch::Sender::new(Switch::Starting),
            changes: broadcast::Sender::new(1024),
            turning: tokio::sync::Mutex::new(()),
        }
    }

    /// Whether the settings ask for workflows.
    fn enabled(&self) -> bool {
        self.ports
            .settings
            .get()
            .is_some_and(|settings| settings.current().workflows_enabled)
    }

    /// Where opened issues and pull requests are looked for, when the server
    /// has all of it.
    fn forge(&self) -> Option<Forge> {
        let ports = &self.ports;
        Some(Forge {
            issues: ports.issues.get()?.clone(),
            pull_requests: ports.pull_requests.get()?.clone(),
            projects: ports.projects.get()?.clone(),
        })
    }

    /// What agent steps act through, when the server has all of it.
    fn agents(&self) -> Option<Agents> {
        let ports = &self.ports;
        let env = ports.env.get();
        let state = &ports.options.get().state_dir;
        let environment = talia_auth::environment_id(state, env.uuids.as_ref())
            .inspect_err(|error| tracing::warn!(%error, "workflows start no agents"))
            .ok()?;
        Some(Agents {
            launches: ports.launches.get()?.clone(),
            dispatcher: ports.dispatcher.get()?.clone(),
            reads: ports.reads.get()?.clone(),
            providers: ports.providers.get().cloned(),
            projects: ports.projects.get()?.clone(),
            worktrees: ports.worktrees.get().cloned(),
            linked: ports.linked.get().cloned(),
            environment,
        })
    }

    fn folder(&self) -> Folder {
        let options = self.ports.options.get();
        let target = std::env::var_os(OVERRIDE)
            .filter(|value| !value.is_empty())
            .map_or_else(|| options.base_dir.join("workflows"), Into::into);
        Folder::new(&std::path::absolute(&target).unwrap_or(target))
    }

    /// Follows the settings: loads the definitions when turned on, and ends
    /// every process when turned off.
    pub(crate) async fn turn(&self) {
        let _turning = self.turning.lock().await;
        let on = self.enabled();
        let current = self.switch.borrow().clone();
        match (on, current) {
            (true, Switch::On(_)) | (false, Switch::Off) => {}
            (true, _) => {
                let env = self.ports.env.get().clone();
                let exec = Exec::new(
                    std::env::var_os(NODE).filter(|value| !value.is_empty()),
                    &self.ports.options.get().state_dir,
                );
                let host = Arc::new(Host::new(exec, env.clone()));
                let store = self.ports.store.get().as_ref().clone();
                if let Err(error) = runs::prepare(&store).await {
                    tracing::error!(%error, "workflows cannot keep their runs, so they stay off");
                    self.switch.send_replace(Switch::Off);
                    return;
                }
                let definitions =
                    Arc::new(Definitions::new(self.folder(), host.clone(), store.clone()));
                let engine = Engine::new(
                    store,
                    env.clone(),
                    host.clone(),
                    definitions.clone(),
                    self.changes.clone(),
                    Zone::system(),
                    Outside {
                        settings: self.ports.settings.get().cloned(),
                        agents: self.agents(),
                        forge: self.forge(),
                        hub: self.ports.hub.get().cloned(),
                    },
                );
                definitions.reload().await;
                let watching = tokio::spawn(watcher::watch(definitions.clone(), env.clone()));
                let going = tokio::spawn(keep_going(engine.clone(), env.clone()));
                let stopping = tokio::spawn(keep_stopping(engine.clone(), env));
                self.switch.send_replace(Switch::On(Arc::new(Live {
                    definitions,
                    engine,
                    watching,
                    going,
                    stopping,
                })));
                tracing::info!("workflows are on");
            }
            (false, current) => {
                self.switch.send_replace(Switch::Off);
                if let Switch::On(live) = current {
                    stop_live(&live).await;
                    tracing::info!("workflows are off");
                }
            }
        }
    }

    pub(crate) async fn stop(&self) {
        let _turning = self.turning.lock().await;
        if let Switch::On(live) = self.switch.send_replace(Switch::Off) {
            stop_live(&live).await;
        }
    }

    /// The switch, once the settings have been looked at.
    pub(crate) async fn switched(&self) -> watch::Receiver<Switch> {
        let mut switch = self.switch.subscribe();
        // The sender lives as long as `self`.
        let _ = switch
            .wait_for(|held| !matches!(held, Switch::Starting))
            .await;
        switch
    }

    /// What runs now. A call made right after the switch was turned finds it
    /// as the settings say, not as it was.
    async fn live(&self) -> Option<Arc<Live>> {
        let held = matches!(*self.switch.borrow(), Switch::On(_));
        if held != self.enabled() {
            self.turn().await;
        }
        match self.switched().await.borrow().clone() {
            Switch::On(live) => Some(live),
            Switch::Starting | Switch::Off => None,
        }
    }

    pub(crate) async fn on(&self) -> Result<Arc<Live>, Error> {
        self.live().await.ok_or(Error::Off)
    }

    pub(crate) fn registered(live: &Live) -> Registered {
        live.definitions.registered().borrow().clone()
    }

    pub(crate) async fn get(&self, run_id: &str) -> Result<WorkflowRunDetail, Error> {
        let live = self.on().await?;
        let registered = Self::registered(&live);
        if registered.disabled {
            return Err(Error::RunNotFound(run_id.to_owned()));
        }
        let id = run_id.to_owned();
        let detail = self
            .ports
            .store
            .get()
            .read(move |conn| -> Result<_, Error> {
                let Some(row) = store::run(conn, &id)? else {
                    return Err(Error::RunNotFound(id));
                };
                let questions =
                    view::questions(conn, &store::questions_of(conn, std::slice::from_ref(&id))?)?;
                let mut children = store::children(conn, &id)?;
                view::cut_results(&mut children);
                let children: Vec<_> = children
                    .iter()
                    .map(|child| view::run(child, &registered))
                    .collect();
                Ok(WorkflowRunDetail {
                    run: view::run(&row, &registered),
                    steps: store::steps(conn, &id)?
                        .into_iter()
                        .filter_map(view::step)
                        .collect(),
                    references: store::references(conn, &id)?
                        .into_iter()
                        .filter_map(view::reference)
                        .collect(),
                    questions: Some(Some(questions)),
                    children: (!children.is_empty()).then(|| Some(children)),
                })
            })
            .await?;
        Ok(detail)
    }

    /// The runs about an item, by its web address or by the issue or pull
    /// request it is.
    pub(crate) async fn about(&self, input: &Value) -> Result<WorkflowRunsAbout, Error> {
        let live = self.on().await?;
        let registered = Self::registered(&live);
        if registered.disabled {
            return Ok(WorkflowRunsAbout {
                runs: Vec::new(),
                questions: Vec::new(),
            });
        }
        let address = input["subject"].as_str().unwrap_or_default().to_owned();
        let identity = identity(input);
        let read = self
            .ports
            .store
            .get()
            .read(move |conn| -> Result<_, Error> {
                let identity = identity.as_ref().map(|(kind, key)| (*kind, key.as_str()));
                let mut runs: Vec<store::RunRow> = Vec::new();
                for skipped in [false, true] {
                    let mut found = store::about(conn, &address, identity, skipped)?;
                    found.sort_by(|a, b| b.started_at.cmp(&a.started_at));
                    let mut kept = 0;
                    for row in found {
                        if kept < 500 && !runs.iter().any(|held| held.run_id == row.run_id) {
                            kept += 1;
                            runs.push(row);
                        }
                    }
                }
                runs.sort_by(|a, b| b.started_at.cmp(&a.started_at));
                let ids: Vec<String> = runs.iter().map(|row| row.run_id.clone()).collect();
                let open = store::questions(conn)?;
                let open: Vec<_> = open
                    .into_iter()
                    .filter(|question| ids.contains(&question.run_id))
                    .collect();
                Ok(WorkflowRunsAbout {
                    runs: runs.iter().map(|row| view::run(row, &registered)).collect(),
                    questions: view::questions(conn, &open)?,
                })
            })
            .await?;
        Ok(read)
    }

    /// Why a run cannot be changed here: the switch, or nothing to run it.
    pub(crate) async fn runnable(&self) -> Result<(Arc<Live>, Registered), Error> {
        let live = self.on().await?;
        let registered = Self::registered(&live);
        if registered.disabled {
            return Err(Error::NoWorkflows);
        }
        Ok((live, registered))
    }

    pub(crate) async fn resume(&self, run_id: &str) -> Result<(), Error> {
        let (live, _) = self.runnable().await?;
        Ok(live.engine.resume(run_id).await?)
    }

    /// `workflows.answer`, as the client of `session`.
    pub(crate) async fn answer(
        &self,
        run_id: &str,
        name: &str,
        choice: &str,
        reason: Option<&str>,
        session: &ClientSession,
    ) -> Result<(), Error> {
        // Upstream names the client before it looks for the question.
        let label = match self.ports.clients.get() {
            Some(clients) => clients.client_label(&session.session_id).await,
            None => "T3 Code client".to_owned(),
        };
        let (live, _) = self.runnable().await?;
        let mut answer = Map::from_iter([("choice".to_owned(), Value::from(choice))]);
        if let Some(reason) = reason {
            answer.insert("reason".to_owned(), reason.into());
        }
        let sender = Sender {
            label: Some(label),
            session: Some(session.session_id.clone()),
        };
        Ok(live
            .engine
            .answer_question(run_id, name, Value::Object(answer), sender)
            .await?)
    }

    pub(crate) async fn cancel(&self, run_id: &str, reason: Option<String>) -> Result<(), Error> {
        let (live, _) = self.runnable().await?;
        Ok(live.engine.cancel(run_id, reason).await?)
    }

    /// A webhook delivery; nothing while workflows are off.
    pub(crate) async fn deliver(
        &self,
        hook_id: &str,
        token: &str,
        request: Value,
        relayed: Option<RelayedDelivery>,
    ) -> Result<Option<String>, Refused> {
        match self.live().await {
            Some(live) => hooks::deliver(&live.engine, hook_id, token, request, relayed).await,
            None => Ok(None),
        }
    }

    /// Whether [`deliver`](Self::deliver) would take this token.
    pub(crate) async fn opens(&self, hook_id: &str, token: &str) -> Result<bool, Refused> {
        match self.live().await {
            Some(live) => Ok(hooks::opened(&live.engine, hook_id, token).await?.is_some()),
            None => Ok(false),
        }
    }

    pub(crate) async fn read_definitions(&self) -> WorkflowDefinitionFiles {
        match self.live().await {
            Some(live) => live.definitions.read().await,
            None => {
                let folder = self.folder();
                WorkflowDefinitionFiles {
                    directory: folder.directory.to_string_lossy().into_owned(),
                    single: folder.single.is_some(),
                    files: Vec::new(),
                    problems: vec![off_problem()],
                    revision: view::num(0),
                    problem: None,
                }
            }
        }
    }

    pub(crate) async fn save_definition(
        &self,
        name: &str,
        source: &str,
    ) -> WorkflowDefinitionChangeResult {
        match self.live().await {
            Some(live) => live.definitions.save(name, source).await,
            None => off_change(),
        }
    }

    pub(crate) async fn delete_definition(&self, name: &str) -> WorkflowDefinitionChangeResult {
        match self.live().await {
            Some(live) => live.definitions.remove(name).await,
            None => off_change(),
        }
    }
}

/// How often runs that nothing drives and pauses that are over are looked for.
const SWEEP_EVERY: Duration = Duration::from_secs(15);

/// Goes on with the runs: now, whenever the definitions change, and every so
/// often.
async fn keep_going(engine: Arc<Engine>, env: Arc<Env>) {
    let mut registered = engine.definitions.registered();
    loop {
        if let Err(error) = engine.reloaded().await {
            tracing::warn!(%error, "the workflow runs could not be looked over");
        }
        loop {
            tokio::select! {
                changed = registered.changed() => match changed {
                    Ok(()) => break,
                    Err(_) => return,
                },
                () = env.clock.sleep(SWEEP_EVERY) => {
                    if let Err(error) = engine.sweep().await {
                        tracing::warn!(%error, "the workflow runs could not be looked over");
                    }
                }
            }
        }
    }
}

/// How often the agents of cancelled runs that did not stop are asked again.
const STOP_AGAIN_EVERY: Duration = Duration::from_secs(30);

/// A loop of its own: a machine that does not answer holds up nothing else.
/// It takes no definitions, only what the store holds.
async fn keep_stopping(engine: Arc<Engine>, env: Arc<Env>) {
    loop {
        if let Err(error) = engine.recover_cancels().await {
            tracing::warn!(%error, "the agents of cancelled workflow runs could not be stopped");
        }
        env.clock.sleep(STOP_AGAIN_EVERY).await;
    }
}

async fn stop_live(live: &Live) {
    live.watching.abort();
    live.going.abort();
    live.stopping.abort();
    live.engine.stop().await;
}

fn off_problem() -> WorkflowDefinitionProblem {
    WorkflowDefinitionProblem {
        message: OFF.to_owned(),
        file: None,
        line: None,
    }
}

fn off_change() -> WorkflowDefinitionChangeResult {
    WorkflowDefinitionChangeResult {
        changed: false,
        problems: vec![off_problem()],
    }
}

/// The kind and key an issue or a pull request is kept under, when the call
/// named one (`runReferences.ts`).
fn identity(input: &Value) -> Option<(&'static str, String)> {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    if let Some(issue) = input.get("issue").filter(|value| value.is_object()) {
        let key: Value = vec![
            text(&issue["tracker"]),
            text(&issue["host"]),
            text(&issue["scope"]).to_lowercase(),
            text(&issue["key"]),
        ]
        .into();
        return Some(("issue", talia_json::stringify(&key)));
    }
    let request = input.get("pullRequest").filter(|value| value.is_object())?;
    let number = request["number"].as_f64()?;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let key = talia_fold::pull_request_key(
        request["host"].as_str().unwrap_or_default(),
        request["repository"].as_str().unwrap_or_default(),
        number.max(0.0) as u64,
        input["subject"].as_str(),
    );
    let key: Value = vec![
        Value::from(key.host),
        Value::from(key.repository),
        Value::from(key.number),
    ]
    .into();
    Some(("pullRequest", talia_json::stringify(&key)))
}

/// How long a held change or an unreadable folder waits to be tried again.
pub(crate) const RETRY: Duration = Duration::from_secs(15);
