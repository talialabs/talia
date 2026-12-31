use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use talia_model::*;
use talia_provider::*;
use tokio::sync::mpsc;

/// What a [`FakeSession`] was asked to do.
#[derive(Clone, Debug)]
pub enum Call {
    EnsureThread(Box<EnsureThread>),
    ResumeThread(Box<ResumeThread>),
    StartTurn(Box<StartTurn>),
    SteerTurn(Box<SteerTurn>),
    InterruptTurn(Box<InterruptTurn>),
    Respond(Box<RequestResponse>),
    RollbackThread(Box<RollbackThread>),
    Close,
}

/// A session that records its calls. The test plays the agent: it sends the
/// events through the sender [`FakeSession::new`] returns.
pub struct FakeSession {
    session: ProviderSession,
    thread: ProviderThread,
    features: SessionFeatures,
    background_work: bool,
    calls: Mutex<Vec<Call>>,
    restart_loads: Mutex<Vec<String>>,
    tasks: Vec<String>,
    awaited: Mutex<Vec<AwaitTasks>>,
    apps: Option<Arc<dyn McpApps>>,
    sign_in: Option<Arc<dyn McpSignIn>>,
    snapshot: Option<ThreadSnapshot>,
    /// `None`: the agent takes no feedback. Else what was uploaded.
    uploads: Option<Mutex<Vec<Upload>>>,
}

/// The conversation of an uploaded feedback, and its reason.
type Upload = (ProviderThreadId, Option<String>);

impl FakeSession {
    /// `thread` is what `ensure_thread`, `resume_thread` and `rollback_thread`
    /// answer.
    pub fn new(
        session: ProviderSession,
        thread: ProviderThread,
    ) -> (
        Self,
        mpsc::UnboundedSender<Result<AdapterEvent, AdapterError>>,
        ReportedEvents,
    ) {
        let (send, receive) = mpsc::unbounded_channel();
        let calls = Mutex::default();
        let session = Self {
            session,
            thread,
            features: SessionFeatures::default(),
            background_work: false,
            calls,
            restart_loads: Mutex::default(),
            tasks: Vec::new(),
            awaited: Mutex::default(),
            apps: None,
            sign_in: None,
            snapshot: None,
            uploads: None,
        };
        (session, send, receive)
    }

    pub fn with_features(self, features: SessionFeatures) -> Self {
        Self { features, ..self }
    }

    /// The session's agent signs MCP servers in.
    pub fn with_sign_in(self, sign_in: Arc<dyn McpSignIn>) -> Self {
        Self {
            sign_in: Some(sign_in),
            ..self
        }
    }

    /// The session serves MCP apps.
    pub fn with_apps(self, apps: Arc<dyn McpApps>) -> Self {
        Self {
            apps: Some(apps),
            ..self
        }
    }

    /// The session has background work, whichever thread is asked about.
    pub fn with_background_work(self, background_work: bool) -> Self {
        Self {
            background_work,
            ..self
        }
    }

    /// What `read_thread_snapshot` answers; without it the session cannot say.
    pub fn with_snapshot(self, snapshot: ThreadSnapshot) -> Self {
        let snapshot = Some(snapshot);
        Self { snapshot, ..self }
    }

    /// The session's agent takes feedback and calls every upload "feedback-1".
    pub fn with_feedback(self) -> Self {
        let uploads = Some(Mutex::default());
        Self { uploads, ..self }
    }

    pub fn uploads(&self) -> Vec<(ProviderThreadId, Option<String>)> {
        let uploads = self.uploads.as_ref();
        uploads.map_or_else(Vec::new, |uploads| {
            uploads
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
        })
    }

    /// The background tasks that are running and can be waited for.
    pub fn with_tasks(self, tasks: &[&str]) -> Self {
        let tasks = tasks.iter().map(|task| (*task).to_owned()).collect();
        Self { tasks, ..self }
    }

    /// The marks asked for, oldest first.
    pub fn awaited(&self) -> Vec<AwaitTasks> {
        let awaited = self.awaited.lock().unwrap_or_else(PoisonError::into_inner);
        awaited.clone()
    }

    pub fn calls(&self) -> Vec<Call> {
        let calls = self.calls.lock().unwrap_or_else(PoisonError::into_inner);
        calls.clone()
    }

    /// What became of the loads before a turn: `<run> to <next try>`, `end <run>`.
    pub fn restart_loads(&self) -> Vec<String> {
        let loads = self.restart_loads.lock();
        loads.unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn note_load(&self, what: String) {
        let loads = self.restart_loads.lock();
        loads.unwrap_or_else(PoisonError::into_inner).push(what);
    }

    fn record(&self, call: Call) {
        let mut calls = self.calls.lock().unwrap_or_else(PoisonError::into_inner);
        calls.push(call);
    }
}

#[async_trait]
impl SessionRuntime for FakeSession {
    async fn await_background_tasks(
        &self,
        input: AwaitTasks,
    ) -> Result<Result<Vec<String>, UnmatchedTasks>, AdapterError> {
        let mut matched = input.task_ids.clone();
        matched.retain(|task| self.tasks.contains(task));
        let mut awaited = self.awaited.lock().unwrap_or_else(PoisonError::into_inner);
        awaited.push(input);
        Ok(match matched.is_empty() {
            true => Err(UnmatchedTasks::NeverListed),
            false => Ok(matched),
        })
    }

    fn instance_id(&self) -> &ProviderInstanceId {
        &self.session.provider_instance_id
    }
    fn driver(&self) -> &ProviderDriverKind {
        &self.session.driver
    }
    fn provider_session(&self) -> &ProviderSession {
        &self.session
    }
    fn features(&self) -> SessionFeatures {
        self.features
    }
    fn mcp_sign_in(&self) -> Option<&dyn McpSignIn> {
        self.sign_in.as_deref()
    }

    fn mcp_apps(&self) -> Option<&dyn McpApps> {
        self.apps.as_deref()
    }
    async fn has_background_work(&self, _thread: Option<&ProviderThread>) -> bool {
        self.background_work
    }
    async fn ensure_thread(&self, input: EnsureThread) -> Result<ProviderThread, AdapterError> {
        self.record(Call::EnsureThread(Box::new(input)));
        Ok(self.thread.clone())
    }
    async fn resume_thread(&self, input: ResumeThread) -> Result<ProviderThread, AdapterError> {
        self.record(Call::ResumeThread(Box::new(input)));
        Ok(self.thread.clone())
    }
    async fn start_turn(&self, input: StartTurn) -> Result<(), AdapterError> {
        self.record(Call::StartTurn(Box::new(input)));
        Ok(())
    }
    async fn steer_turn(&self, input: SteerTurn) -> Result<(), AdapterError> {
        self.record(Call::SteerTurn(Box::new(input)));
        Ok(())
    }
    async fn interrupt_turn(&self, input: InterruptTurn) -> Result<(), AdapterError> {
        self.record(Call::InterruptTurn(Box::new(input)));
        Ok(())
    }
    async fn respond_to_request(&self, input: RequestResponse) -> Result<(), AdapterError> {
        self.record(Call::Respond(Box::new(input)));
        Ok(())
    }
    async fn read_thread_snapshot(
        &self,
        _thread: &ProviderThread,
    ) -> Result<ThreadSnapshot, AdapterError> {
        match &self.snapshot {
            Some(snapshot) => Ok(snapshot.clone()),
            None => Err(self.unsupported("read thread snapshot")),
        }
    }
    async fn rollback_thread(&self, input: RollbackThread) -> Result<ThreadSnapshot, AdapterError> {
        self.record(Call::RollbackThread(Box::new(input)));
        Ok(ThreadSnapshot {
            provider_thread: self.thread.clone(),
            messages: Vec::new(),
            reasoning_messages: Vec::new(),
            runtime_requests: Vec::new(),
            provider_payload: None,
        })
    }
    async fn fork_thread(&self, _input: ForkThread) -> Result<ProviderThread, AdapterError> {
        Err(self.unsupported("fork"))
    }
    async fn end_restart_load(&self, _thread: &ProviderThread, run: &RunId) {
        self.note_load(format!("end {run}"));
    }
    fn retry_restart_load(&self, _thread: &ProviderThread, run: &RunId, retry: &RunId) {
        self.note_load(format!("{run} to {retry}"));
    }
    async fn upload_feedback(
        &self,
        thread: &ProviderThread,
        reason: Option<String>,
    ) -> Option<Result<String, AdapterError>> {
        let mut uploads = (self.uploads.as_ref()?.lock()).unwrap_or_else(PoisonError::into_inner);
        uploads.push((thread.id.clone(), reason));
        Some(Ok("feedback-1".to_owned()))
    }
    async fn close(&self) {
        self.record(Call::Close);
    }
}
