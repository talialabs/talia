//! Runs: what starts them, what drives them and what ends them. Upstream:
//! `workflows/WorkflowEngine.ts` and the wrapper of a run in `workflow.ts`.
//!
//! A run is a pass of its body in the host, which asks the server before it
//! does anything that must happen once. A pass that is cut off, by a restart
//! or a failed step, is followed by another one that gets the same answers.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use futures_util::future::BoxFuture;
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};
use talia_kernel::{Env, SettingsReader};
use talia_milestones::Hub;
use talia_prims::{DateTimeUtc, Zone};
use talia_store::Store;
use tokio::sync::{broadcast, watch};

use crate::definitions::{Definition, Definitions, END_STEP, END_TRIES, Registered};
use crate::hooks::{self, Rates};
use crate::host::{Answer, Calls, Host, HostError, UNKNOWN_LOAD};
use crate::opened::{Forge, Looks};
use crate::references::{self, Reference};
use crate::runs::{self, BEGUN, Begin, Pause, Writer};
use crate::turns::{Agents, Turns};
use crate::{store, view};

/// How long a cancelled run's cleanup rests after each failed try.
const END_AFTER: [u64; 4] = [5 * 60, 20 * 60, 80 * 60, 5 * 60 * 60];
/// How long a cancel waits for the cleanup before it answers.
const CANCEL_WAITS: Duration = Duration::from_secs(30);
/// How long a body has to unwind before the server stops waiting for word.
const INTERRUPT_LIMIT: Duration = Duration::from_secs(10);
const INTERRUPT_AGAIN: Duration = Duration::from_secs(1);
pub(crate) const ASK_LIMIT: Duration = Duration::from_secs(30);
const ELSEWHERE: &str = "This run was begun by another server, so it is not replayed here. \
     Cancel it and start a new one.";

#[derive(Debug, thiserror::Error)]
pub(crate) enum RunError {
    #[error("Workflow run {0} was not found.")]
    NotFound(String),
    #[error("{0}")]
    Missing(String),
    #[error("No workflow named {0} is registered.")]
    NotRegistered(String),
    #[error("Version {1} of workflow {0} is not registered.")]
    VersionNotRegistered(String, String),
    #[error("{0}")]
    Input(String),
    #[error("{0}")]
    Elsewhere(&'static str),
    #[error("the workflow host: {0}")]
    Host(#[from] HostError),
    #[error("a workflow run could not be read or written: {0}")]
    Store(#[from] talia_store::Error),
}

/// A run to be started.
pub(crate) struct Start {
    pub(crate) workflow: String,
    /// The version its starter was written against; the newest without one.
    pub(crate) version: Option<f64>,
    pub(crate) input: Value,
    /// Whether `input` is as the payload's schema writes it.
    pub(crate) encoded: bool,
    pub(crate) key: String,
    /// The run that invokes it and the wait that hears how it ends.
    pub(crate) parent: Option<(String, String)>,
    /// What the new run is about.
    pub(crate) subject: Option<Reference>,
}

struct Driver {
    /// Ends the pass under way.
    interrupt: watch::Sender<bool>,
    /// Asked for again while it was going.
    again: bool,
    /// The definition of the pass under way.
    tag: String,
    revision: u64,
    /// Dropped when the pass under way ends, which tells what waits for it.
    alive: Option<watch::Sender<()>>,
}

/// What an engine reads and acts through besides its own store. A server that
/// lacks one does without what needs it.
#[derive(Clone, Default)]
pub(crate) struct Outside {
    pub(crate) settings: Option<Arc<dyn SettingsReader>>,
    pub(crate) agents: Option<Agents>,
    /// What the `opened` triggers ask.
    pub(crate) forge: Option<Forge>,
    /// Told of the runs' transitions.
    pub(crate) hub: Option<Arc<Hub>>,
}

/// A run's place in [`Engine::cancelling`], given up however the cancel ends.
struct Cancelling<'a> {
    runs: &'a Mutex<HashSet<String>>,
    run_id: &'a str,
}

impl<'a> Cancelling<'a> {
    fn of(runs: &'a Mutex<HashSet<String>>, run_id: &'a str) -> Option<Self> {
        let new = locked(runs).insert(run_id.to_owned());
        new.then(|| Self { runs, run_id })
    }
}

impl Drop for Cancelling<'_> {
    fn drop(&mut self) {
        locked(self.runs).remove(self.run_id);
    }
}

pub(crate) struct Engine {
    pub(crate) store: Store,
    pub(crate) env: Arc<Env>,
    host: Arc<Host>,
    pub(crate) definitions: Arc<Definitions>,
    pub(crate) changes: broadcast::Sender<String>,
    pub(crate) hub: Option<Arc<Hub>>,
    drivers: Mutex<HashMap<String, Driver>>,
    /// The cancelled runs whose cleanup is under way.
    ending: Mutex<HashSet<String>>,
    /// The runs being cancelled: the first cancel and the loop that stops what
    /// it left must not both stop one turn.
    pub(crate) cancelling: Mutex<HashSet<String>>,
    pub(crate) rates: Rates,
    /// Set by [`Engine::stop`]: nothing is driven after it.
    closed: AtomicBool,
    /// What agent steps act through.
    pub(crate) agents: Option<Agents>,
    pub(crate) forge: Option<Forge>,
    pub(crate) looks: tokio::sync::Mutex<Looks>,
    /// The turns they watch and the starts under way.
    pub(crate) turns: Mutex<Turns>,
    /// Itself, for what has to go on apart from the call that began it.
    pub(crate) me: Weak<Engine>,
    /// How many skipped runs are kept is asked of them.
    pub(crate) settings: Option<Arc<dyn SettingsReader>>,
    /// The server's clock on the wall, which `daily` goes by.
    pub(crate) zone: Zone,
}

pub(crate) fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A run's id is what upstream's engine makes it: a hash of the definition and
/// the key.
fn execution_id(tag: &str, key: &str) -> String {
    let digest = Sha256::digest(format!("{}:{tag}:{key}", tag.encode_utf16().count()));
    digest
        .iter()
        .take(16)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

fn fields(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(fields) => fields,
        _ => Map::new(),
    }
}

async fn stopped(interrupted: &mut watch::Receiver<bool>) {
    // A sender that is gone stops the pass too.
    let _ = interrupted.wait_for(|stop| *stop).await;
}

impl Engine {
    pub(crate) fn new(
        store: Store,
        env: Arc<Env>,
        host: Arc<Host>,
        definitions: Arc<Definitions>,
        changes: broadcast::Sender<String>,
        zone: Zone,
        outside: Outside,
    ) -> Arc<Self> {
        let Outside {
            settings,
            agents,
            forge,
            hub,
        } = outside;
        let engine = Arc::new_cyclic(|me| Self {
            me: me.clone(),
            settings,
            zone,
            store,
            env,
            host: host.clone(),
            definitions,
            changes,
            hub,
            drivers: Mutex::default(),
            ending: Mutex::default(),
            cancelling: Mutex::default(),
            rates: Rates::default(),
            closed: AtomicBool::new(false),
            agents,
            forge,
            looks: tokio::sync::Mutex::default(),
            turns: Mutex::default(),
        });
        let calls: Arc<dyn Calls> = engine.clone();
        host.answer_with(Arc::downgrade(&calls));
        engine
    }

    pub(crate) fn now(&self) -> DateTimeUtc {
        DateTimeUtc::now(self.env.clock.as_ref())
    }

    pub(crate) fn registered(&self) -> Registered {
        self.definitions.registered().borrow().clone()
    }

    pub(crate) async fn write<T: Send + 'static>(
        &self,
        run_id: &str,
        work: impl FnOnce(&mut Writer<'_, '_>) -> talia_store::Result<T> + Send + 'static,
    ) -> talia_store::Result<T> {
        let at = self.now().format_iso();
        let (result, freed) = runs::write(
            &self.store,
            &self.changes,
            self.hub.clone(),
            run_id,
            at,
            work,
        )
        .await?;
        if freed {
            self.places_freed().await?;
        }
        Ok(result)
    }

    pub(crate) async fn row(&self, run_id: &str) -> talia_store::Result<Option<store::RunRow>> {
        let run_id = run_id.to_owned();
        self.store.read(move |conn| store::run(conn, &run_id)).await
    }

    pub(crate) async fn require(&self, run_id: &str) -> Result<store::RunRow, RunError> {
        self.row(run_id)
            .await?
            .ok_or_else(|| RunError::NotFound(run_id.to_owned()))
    }

    async fn by_key(
        &self,
        workflow: &str,
        key: &str,
    ) -> talia_store::Result<Option<store::RunRow>> {
        let (workflow, key) = (workflow.to_owned(), key.to_owned());
        self.store
            .read(move |conn| store::by_key(conn, &workflow, &key))
            .await
    }

    async fn begun_here(&self, run_id: &str) -> talia_store::Result<bool> {
        Ok(runs::journaled(&self.store, run_id, BEGUN).await?.is_some())
    }

    async fn input(&self, run_id: &str) -> talia_store::Result<Value> {
        let run_id = run_id.to_owned();
        let held = self
            .store
            .read(move |conn| store::input(conn, &run_id))
            .await?;
        Ok(held
            .and_then(|json| talia_json::parse(&json).ok())
            .unwrap_or(Value::Null))
    }

    /// Whether a run of `workflow` was ever started under `key`, also one that
    /// was skipped and has since been deleted.
    pub(crate) async fn seen(&self, workflow: &str, key: &str) -> talia_store::Result<bool> {
        let (workflow, key) = (workflow.to_owned(), key.to_owned());
        self.store
            .read(move |conn| store::seen(conn, &workflow, &key))
            .await
    }

    /// Asks the host about `definition`, loading the files again for a host
    /// that was started anew.
    pub(crate) async fn ask(
        &self,
        definition: &Definition,
        op: &str,
        more: Value,
        limit: Option<Duration>,
    ) -> Result<Value, HostError> {
        let tag = definition.tag();
        let mut definition = definition.clone();
        let mut again = true;
        loop {
            let mut fields = fields(more.clone());
            fields.insert("load".into(), definition.load.into());
            fields.insert("name".into(), definition.name.clone().into());
            match self.host.request(op, fields, limit).await {
                Err(HostError::Failed(error)) if error == UNKNOWN_LOAD && again => {
                    again = false;
                    self.definitions.forget().await;
                    match self.registered().get(&tag) {
                        Some(found) => definition = found.clone(),
                        None => return Err(HostError::Failed(error)),
                    }
                    // The pass under way is of what it is sent now.
                    if let Some(run) = more["run"].as_str()
                        && let Some(driver) = locked(&self.drivers).get_mut(run)
                    {
                        driver.revision = definition.revision;
                    }
                }
                answer => return answer,
            }
        }
    }

    // ---- starting

    /// Starts a run of the newest version of `name`, or answers with the run
    /// there is under `key`.
    pub(crate) async fn start(
        self: &Arc<Self>,
        name: &str,
        input: Value,
        key: &str,
    ) -> Result<String, RunError> {
        self.start_run(Start {
            workflow: name.to_owned(),
            version: None,
            input,
            encoded: false,
            key: key.to_owned(),
            parent: None,
            subject: None,
        })
        .await
    }

    pub(crate) async fn start_run(self: &Arc<Self>, start: Start) -> Result<String, RunError> {
        let Start {
            workflow,
            version,
            input,
            encoded,
            key,
            parent,
            subject,
        } = start;
        let registered = self.registered();
        let definition = match version {
            None => registered.latest(&workflow),
            Some(version) => registered.definitions.iter().find(|definition| {
                definition.name == workflow
                    && crate::definitions::number(&definition.version) == version
            }),
        }
        .cloned()
        .ok_or_else(|| match version {
            None => RunError::NotRegistered(workflow.clone()),
            Some(version) => RunError::VersionNotRegistered(
                workflow.clone(),
                talia_json::stringify(&json!(version)),
            ),
        })?;
        let tag = definition.tag();
        // A run a key names is not this parent's when something else started
        // it: it would never tell this parent how it ended.
        let other = |row: &store::RunRow| -> Result<(), RunError> {
            let Some((run_id, wait)) = &parent else {
                return Ok(());
            };
            if row.parent_run_id.as_ref() == Some(run_id) && row.parent_wait.as_ref() == Some(wait)
            {
                return Ok(());
            }
            Err(RunError::Input(format!(
                "Run {} of {workflow} was started by something else under this key, so it cannot \
                 be invoked. Give the invoke a key of its own.",
                row.run_id
            )))
        };
        // An ended run is not started again, and a key is one run across versions.
        let earlier = self.by_key(&workflow, &key).await?;
        if let Some(earlier) = &earlier
            && (earlier.engine_tag != tag || earlier.ended_at.is_some())
        {
            other(earlier)?;
            if earlier.ended_at.is_none() {
                self.dispatch(&earlier.run_id);
            }
            return Ok(earlier.run_id.clone());
        }
        if earlier.is_none() && self.seen(&workflow, &key).await? {
            // A live row another start just wrote is not a receipt: it has a row.
            if self.by_key(&workflow, &key).await?.is_none() {
                return Err(RunError::Input(format!(
                    "The run of {workflow} under this key was skipped and has since been deleted, \
                     so it is not started again. Give the start a key of its own."
                )));
            }
        }
        let input = if encoded {
            input
        } else {
            let checked = self
                .ask(
                    &definition,
                    "validate",
                    json!({ "input": input }),
                    Some(ASK_LIMIT),
                )
                .await?;
            if let Some(problem) = checked.get("problem") {
                return Err(RunError::Input(text(problem)));
            }
            checked.get("encoded").cloned().unwrap_or(Value::Null)
        };
        let run_id = execution_id(&tag, &key);
        let begin = Begin {
            workflow: definition.name.clone(),
            version: crate::definitions::number(&definition.version),
            engine_tag: tag,
            key: key.clone(),
            input,
            parent: parent.clone(),
        };
        let subject = subject.filter(|_| earlier.is_none());
        self.write(&run_id, move |run| {
            if run.begin(&begin)?
                && let Some(subject) = &subject
            {
                run.about(subject)?;
            }
            Ok(())
        })
        .await?;
        // The key is unique, so the row holding it is the run.
        let Some(holder) = self.by_key(&workflow, &key).await? else {
            return Err(RunError::NotFound(run_id));
        };
        if holder.run_id != run_id || parent.is_some() {
            other(&holder)?;
        }
        self.dispatch(&holder.run_id);
        Ok(holder.run_id)
    }

    // ---- driving

    /// Drives the run, unless something does already.
    pub(crate) fn dispatch(self: &Arc<Self>, run_id: &str) {
        let mut drivers = locked(&self.drivers);
        if self.closed.load(Ordering::Acquire) {
            return;
        }
        if let Some(driver) = drivers.get_mut(run_id) {
            driver.again = true;
            return;
        }
        let (interrupt, interrupted) = watch::channel(false);
        drivers.insert(
            run_id.to_owned(),
            Driver {
                interrupt,
                again: false,
                tag: String::new(),
                revision: 0,
                alive: None,
            },
        );
        tokio::spawn(self.clone().drive(run_id.to_owned(), interrupted));
    }

    async fn drive(self: Arc<Self>, run_id: String, mut interrupted: watch::Receiver<bool>) {
        loop {
            if let Err(error) = self.pass(&run_id, &mut interrupted).await {
                tracing::warn!(run = run_id, %error, "a workflow run could not go on");
            }
            let mut drivers = locked(&self.drivers);
            if let Some(driver) = drivers.get_mut(&run_id)
                && driver.again
                && !*interrupted.borrow()
            {
                driver.again = false;
                continue;
            }
            drivers.remove(&run_id);
            break;
        }
    }

    /// One pass over the run's body, when it is one that goes on.
    async fn pass(
        &self,
        run_id: &str,
        interrupted: &mut watch::Receiver<bool>,
    ) -> Result<(), RunError> {
        let Some(row) = self.row(run_id).await? else {
            return Ok(());
        };
        if row.ended_at.is_some() || row.status == "paused" || *interrupted.borrow() {
            return Ok(());
        }
        // A resumed run goes on once it has its places again.
        if self.places_returning(run_id).await? {
            return Ok(());
        }
        // A run of a version that no file defines any more waits for it.
        let Some(definition) = self.registered().get(&row.engine_tag).cloned() else {
            return Ok(());
        };
        if !self.begun_here(run_id).await? {
            self.write(run_id, |run| run.paused(ELSEWHERE, Some(true)))
                .await?;
            return Ok(());
        }
        if let Some(driver) = locked(&self.drivers).get_mut(run_id) {
            driver.tag.clone_from(&row.engine_tag);
            driver.revision = definition.revision;
            driver.alive = Some(watch::Sender::new(()));
        }
        let input = self.input(run_id).await?;
        let request = self.ask(
            &definition,
            "run",
            json!({ "run": run_id, "input": input }),
            None,
        );
        tokio::pin!(request);
        let answer = tokio::select! {
            biased;
            answer = &mut request => answer,
            () = stopped(interrupted) => loop {
                self.interrupt_host(run_id).await;
                // The run may not have reached the host when it was told.
                tokio::select! {
                    answer = &mut request => break answer,
                    () = self.env.clock.sleep(INTERRUPT_AGAIN) => {}
                }
            },
        };
        // What the body still waits for is answered to no one.
        if let Some(driver) = locked(&self.drivers).get_mut(run_id) {
            driver.alive = None;
        }
        let reply = answer?;
        if reply.get("interrupted").is_some() {
            return Ok(());
        }
        if let Some(reason) = reply.get("broke") {
            // A failing step paused the run itself. What gets here otherwise is
            // the body breaking outside a step.
            let reason = text(reason);
            self.write(run_id, move |run| run.paused(&reason, None))
                .await?;
            return Ok(());
        }
        let outcome = text(&reply["outcome"]);
        let reason = reply.get("reason").map(text);
        let result = reply.get("value").cloned().unwrap_or(Value::Null);
        self.write(run_id, move |run| {
            run.ended(&outcome, reason.as_deref(), &result)
        })
        .await?;
        Ok(())
    }

    async fn interrupt_host(&self, run_id: &str) {
        self.tell_host("interrupt", run_id).await;
    }

    /// Has the pass under way stop before its next step.
    async fn host_cancel(&self, run_id: &str) {
        if locked(&self.drivers).contains_key(run_id) {
            self.tell_host("cancel", run_id).await;
        }
    }

    async fn tell_host(&self, op: &str, run_id: &str) {
        let fields = fields(json!({ "run": run_id }));
        if let Err(error) = self.host.request(op, fields, Some(INTERRUPT_LIMIT)).await {
            tracing::warn!(run = run_id, %error, "a workflow run could not be stopped");
        }
    }

    /// Until nothing drives the run.
    async fn over(&self, run_id: &str) {
        let interrupt = locked(&self.drivers)
            .get(run_id)
            .map(|driver| driver.interrupt.clone());
        if let Some(interrupt) = interrupt {
            interrupt.closed().await;
        }
    }

    /// Ends the pass of the run and waits until it is over.
    async fn interrupt(&self, run_id: &str) {
        let Some(interrupt) = locked(&self.drivers)
            .get(run_id)
            .map(|driver| driver.interrupt.clone())
        else {
            return;
        };
        interrupt.send_replace(true);
        interrupt.closed().await;
    }

    /// Ends every pass and the host, for a server that stops or a switch turned
    /// off.
    pub(crate) async fn stop(&self) {
        let running: Vec<String> = {
            let drivers = locked(&self.drivers);
            self.closed.store(true, Ordering::Release);
            locked(&self.turns).abort();
            drivers.keys().cloned().collect()
        };
        let unwound =
            futures_util::future::join_all(running.iter().map(|run_id| self.interrupt(run_id)));
        tokio::select! {
            _ = unwound => {}
            () = self.env.clock.sleep(INTERRUPT_LIMIT) => {}
        }
        // What still runs is inside a step that does not return: it ends with
        // its host.
        self.host.close().await;
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    /// Ends when the pass under way does; `None` when none is.
    pub(crate) fn pass_over(&self, run_id: &str) -> Option<watch::Receiver<()>> {
        locked(&self.drivers)
            .get(run_id)
            .and_then(|driver| driver.alive.as_ref())
            .map(watch::Sender::subscribe)
    }

    // ---- what a person does

    /// Runs a paused run's failed step again.
    pub(crate) async fn resume(self: &Arc<Self>, run_id: &str) -> Result<(), RunError> {
        let row = self.require(run_id).await?;
        self.resume_row(&row, None).await
    }

    /// With `pause`, only that pause is resumed and not a later one.
    async fn resume_row(
        self: &Arc<Self>,
        row: &store::RunRow,
        pause: Option<Pause>,
    ) -> Result<(), RunError> {
        if self.registered().get(&row.engine_tag).is_none() {
            // Without Node.js nothing is registered, and that is what to say.
            return Err(match self.definitions.missing().await {
                Some(sentence) => RunError::Missing(sentence),
                None => RunError::NotRegistered(row.engine_tag.clone()),
            });
        }
        if row.ended_at.is_some() {
            return Ok(());
        }
        if !self.begun_here(&row.run_id).await? {
            return Err(RunError::Elsewhere(ELSEWHERE));
        }
        if row.status == "paused" {
            let meant = pause.clone();
            let unpaused = self
                .write(&row.run_id, move |run| run.unpaused(meant.as_ref()))
                .await?;
            if !unpaused && pause.is_some() {
                return Ok(());
            }
        }
        // The places its pause gave up come back first, in its old turn.
        if self.places_first(&row.run_id).await? {
            return Ok(());
        }
        self.write(&row.run_id, |run| run.unheld()).await?;
        self.dispatch(&row.run_id);
        Ok(())
    }

    pub(crate) async fn cancel(
        self: &Arc<Self>,
        run_id: &str,
        reason: Option<String>,
    ) -> Result<(), RunError> {
        if self.require(run_id).await?.ended_at.is_some() {
            return Ok(());
        }
        {
            let Some(_cancelling) = Cancelling::of(&self.cancelling, run_id) else {
                return Ok(());
            };
            if !self.end_and_stop(run_id, reason.as_deref()).await? {
                return Ok(());
            }
        }
        // What this run invoked was part of it.
        let id = run_id.to_owned();
        let children = self
            .store
            .read(move |conn| store::unfinished_children(conn, &id))
            .await?;
        for child in children {
            if let Err(error) = Box::pin(self.cancel(&child, reason.clone())).await {
                tracing::warn!(run = child, %error, "an invoked run was not cancelled");
            }
        }
        // Waited for briefly, so the caller usually hears of a run that is
        // cleaned up; a long cleanup goes on by itself.
        let cleanup = tokio::spawn(self.clone().clean_up(run_id.to_owned()));
        tokio::select! {
            _ = cleanup => {}
            () = self.env.clock.sleep(CANCEL_WAITS) => {}
        }
        Ok(())
    }

    /// Ends the run as cancelled and has its body go no further: `false` when
    /// it had ended by itself.
    async fn end(&self, run_id: &str, reason: Option<&str>) -> Result<bool, RunError> {
        // Ended first, so nothing the run still does is recorded as its outcome.
        let detail = reason.map(str::to_owned);
        let ended = self
            .write(run_id, move |run| {
                run.ended("cancelled", detail.as_deref(), &Value::Null)
            })
            .await?;
        if ended {
            // A step under way goes on to its end, as upstream lets it;
            // nothing after it does.
            self.host_cancel(run_id).await;
        }
        Ok(ended)
    }

    /// [`Engine::end`], and each agent's turn is asked once to stop.
    async fn end_and_stop(&self, run_id: &str, reason: Option<&str>) -> Result<bool, RunError> {
        let ended = self.end(run_id, reason).await?;
        if ended {
            self.stop_turns(run_id).await?;
        }
        Ok(ended)
    }

    /// The `onEnd` of a cancelled run, whose body is gone.
    async fn clean_up(self: Arc<Self>, run_id: String) {
        if !locked(&self.ending).insert(run_id.clone()) {
            return;
        }
        if let Err(error) = self.end_cancelled(&run_id).await {
            tracing::warn!(run = run_id, %error, "a cancelled workflow run was not cleaned up");
        }
        locked(&self.ending).remove(&run_id);
    }

    async fn end_cancelled(&self, run_id: &str) -> Result<(), RunError> {
        if self.closed.load(Ordering::Acquire) {
            return Ok(());
        }
        let tag = self.require(run_id).await?.engine_tag;
        let has_cleanup = |registered: &Registered| {
            registered
                .get(&tag)
                .filter(|definition| definition.on_end)
                .cloned()
        };
        if has_cleanup(&self.registered()).is_none() || !self.begun_here(run_id).await? {
            return Ok(());
        }
        // A step still running would race the cleanup: a machine deleted before
        // it is made. The sweep comes back to it.
        self.over(run_id).await;
        let id = run_id.to_owned();
        if !self
            .store
            .read(move |conn| store::cancel_stop_ready(conn, &id))
            .await?
        {
            return Ok(());
        }
        let row = self.require(run_id).await?;
        let Some(definition) = has_cleanup(&self.registered()) else {
            return Ok(());
        };
        // The body may have run its `onEnd` as the run was cancelled.
        let id = run_id.to_owned();
        let status = self
            .store
            .read(move |conn| store::step_status(conn, &id, END_STEP))
            .await?;
        if status.as_deref() == Some("completed") {
            return Ok(());
        }
        let input = self.input(run_id).await?;
        self.write(run_id, |run| run.step_started(END_STEP, "step"))
            .await?;
        let answer = self
            .ask(
                &definition,
                "end",
                json!({ "run": run_id, "input": input, "reason": row.detail }),
                None,
            )
            .await;
        match answer {
            Ok(reply) if reply.get("done").is_some() => {
                self.write(run_id, |run| run.step_ended(END_STEP, "completed", None))
                    .await?;
            }
            Ok(reply) if reply.get("broke").is_some() => {
                let reason = text(&reply["broke"]);
                self.write(run_id, move |run| {
                    run.step_ended(END_STEP, "failed", Some(&reason))
                })
                .await?;
            }
            // Cut off without failing: the try is given back.
            Ok(_) | Err(_) => {
                self.write(run_id, |run| run.step_cut_off(END_STEP)).await?;
            }
        }
        Ok(())
    }

    // ---- the sweep

    /// What is looked at again and again: runs nothing drives, pauses that are
    /// over and cleanups that failed.
    pub(crate) async fn sweep(self: &Arc<Self>) -> Result<(), RunError> {
        self.expire().await?;
        self.places_swept().await?;
        self.fire_schedules().await?;
        self.fire_opened().await?;
        self.fire_watches().await?;
        let registered = self.registered();
        let at = self.now();
        let on_end: Vec<String> = registered
            .definitions
            .iter()
            .filter(|definition| definition.on_end)
            .map(Definition::tag)
            .collect();
        // A cancel that was cut short before it reached what the run had
        // invoked. A machine that does not answer must not hold the sweep, so
        // their agents are left to the loop that stops turns.
        for child in self.store.read(store::orphans).await? {
            let reason = "the run that invoked it was cancelled";
            if let Err(error) = self.end(&child, Some(reason)).await {
                tracing::warn!(run = child, %error, "an invoked run was not cancelled");
            }
        }
        self.watch_turns().await?;
        let unfinished = self.store.read(store::unfinished).await?;
        let to_end = self
            .store
            .read(move |conn| store::to_end(conn, END_STEP, END_TRIES, &on_end))
            .await?;
        for (run_id, attempts, ended_at) in to_end {
            let rest = usize::try_from(attempts - 1)
                .ok()
                .and_then(|index| END_AFTER.get(index));
            if let (Some(rest), Some(ended)) =
                (rest, ended_at.as_deref().and_then(DateTimeUtc::parse))
            {
                let due = ended.checked_add_millis(i64::try_from(*rest * 1000).unwrap_or(i64::MAX));
                if due.is_some_and(|due| at < due) {
                    continue;
                }
            }
            if !locked(&self.drivers).contains_key(&run_id) {
                // A cleanup can take minutes.
                tokio::spawn(self.clone().clean_up(run_id));
            }
        }
        for row in unfinished {
            if row.status != "paused" {
                self.dispatch(&row.run_id);
                continue;
            }
            if view::resumes_at(&row, &registered).is_some_and(|due| due <= at) {
                let pause = Pause {
                    pauses: row.pauses,
                    updated_at: row.updated_at.clone(),
                };
                if let Err(error) = self.resume_row(&row, Some(pause)).await {
                    tracing::warn!(run = row.run_id, %error, "a workflow run was not resumed");
                }
            }
        }
        self.prune().await?;
        Ok(())
    }

    /// Takes in new definitions: a body whose file changed goes on with the new
    /// one, and what waited for a definition goes on.
    pub(crate) async fn reloaded(self: &Arc<Self>) -> Result<(), RunError> {
        hooks::keep(self).await?;
        self.keep_triggers().await?;
        let registered = self.registered();
        let stale: Vec<String> = locked(&self.drivers)
            .iter()
            .filter(|(_, driver)| {
                !driver.tag.is_empty()
                    && registered
                        .get(&driver.tag)
                        .is_none_or(|definition| definition.revision != driver.revision)
            })
            .map(|(run_id, _)| run_id.clone())
            .collect();
        // A step under way goes on to its end first, which can take long, so
        // each run is waited for beside the rest.
        for run_id in stale {
            let engine = self.clone();
            tokio::spawn(async move {
                engine.interrupt(&run_id).await;
                match engine.row(&run_id).await {
                    Ok(Some(row)) if row.ended_at.is_none() && row.status != "paused" => {
                        engine.dispatch(&run_id);
                    }
                    Ok(_) => {}
                    Err(error) => {
                        tracing::warn!(run = run_id, %error, "a workflow run was not taken up again");
                    }
                }
            });
        }
        self.sweep().await
    }

    // ---- what a body asks

    async fn answer(
        self: &Arc<Self>,
        run_id: &str,
        op: &str,
        mut fields: Map<String, Value>,
    ) -> Answer {
        let failed = |error: talia_store::Error| error.to_string();
        if op == "activity" {
            let action = text(&fields.remove("action").unwrap_or(Value::Null));
            if let Some(value) = runs::journaled(&self.store, run_id, &action)
                .await
                .map_err(failed)?
            {
                return Ok(json!({ "done": value }));
            }
            let row = self.row(run_id).await.map_err(failed)?;
            // A step beside the one that failed does not go on.
            return match row {
                Some(row) if row.ended_at.is_some() => Err("The run has ended.".to_owned()),
                Some(row)
                    if row.status == "paused"
                        && (action.starts_with("step/") || action.starts_with("agent/")) =>
                {
                    Err("The run is paused.".to_owned())
                }
                _ => Ok(json!({})),
            };
        }
        if let Some(answer) = self.step_call(run_id, op, &mut fields).await {
            return answer;
        }
        if let Some(answer) = self.agent_call(run_id, op, &mut fields).await {
            return answer;
        }
        match op {
            "wait" => return self.wait(run_id, fields).await,
            "wait.reopen" => return self.reopen(run_id, fields).await,
            "wait.close" => return self.close_wait(run_id, fields).await,
            "sleep" => return self.sleep(run_id, fields).await,
            "place.left" => {
                let name = text(&fields.remove("name").unwrap_or(Value::Null));
                self.place_left(run_id, &name).await.map_err(failed)?;
                return Ok(Value::Null);
            }
            _ => {}
        }
        let mut take = |name: &str| fields.remove(name).unwrap_or(Value::Null);
        let written = match op {
            "step.started" => {
                let name = text(&take("name"));
                self.write(run_id, move |run| run.step_started(&name, "step"))
                    .await
            }
            "step.completed" => {
                let name = text(&take("name"));
                let action = text(&take("action"));
                let value = take("value");
                self.write(run_id, move |run| {
                    run.step_ended(&name, "completed", None)?;
                    run.step_result(&name, &value)?;
                    run.journal(&action, &value)
                })
                .await
            }
            "step.failed" => {
                let name = text(&take("name"));
                let reason = text(&take("reason"));
                self.write(run_id, move |run| {
                    run.step_ended(&name, "failed", Some(&reason))?;
                    run.paused(&format!("{name}: {reason}"), Some(false))?;
                    Ok(())
                })
                .await
            }
            "title" => {
                let action = text(&take("action"));
                let title = text(&take("title"));
                self.write(run_id, move |run| {
                    run.title(&title)?;
                    run.journal(&action, &Value::Null)
                })
                .await
            }
            "tags" => {
                let action = text(&take("action"));
                let tags = take("tags");
                self.write(run_id, move |run| {
                    run.tags(&tags)?;
                    run.journal(&action, &Value::Null)
                })
                .await
            }
            "subject" => {
                let action = text(&take("action"));
                let subject = references::subject("subject", &take("subject"))?;
                self.write(run_id, move |run| {
                    run.about(&subject)?;
                    run.journal(&action, &Value::Null)
                })
                .await
            }
            other => return Err(format!("This server does not answer {other}.")),
        };
        written.map_err(failed)?;
        Ok(Value::Null)
    }
}

impl Calls for Engine {
    fn call(
        self: Arc<Self>,
        run: String,
        op: String,
        fields: Map<String, Value>,
    ) -> BoxFuture<'static, Answer> {
        Box::pin(async move { self.answer(&run, &op, fields).await })
    }
}

#[cfg(test)]
mod tests {
    use super::execution_id;

    /// Upstream's `Workflow.executionId`, as Node computes it:
    /// `sha256("9:release@1:hook:wf-release.go:k1").slice(0, 32)`.
    #[test]
    fn a_run_has_the_id_upstream_gives_it() {
        assert_eq!(
            execution_id("release@1", "hook:wf-release.go:k1"),
            "b6156bb321a9f7c3bb884a95f78b7026"
        );
    }
}
