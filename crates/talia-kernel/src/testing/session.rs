use std::sync::{Mutex, PoisonError};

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
}

impl FakeSession {
    /// `thread` is what `ensure_thread`, `resume_thread` and `rollback_thread`
    /// answer.
    pub fn new(
        session: ProviderSession,
        thread: ProviderThread,
    ) -> (
        Self,
        mpsc::Sender<Result<AdapterEvent, AdapterError>>,
        AdapterEvents,
    ) {
        let (send, receive) = mpsc::channel(64);
        let calls = Mutex::default();
        let session = Self {
            session,
            thread,
            features: SessionFeatures::default(),
            background_work: false,
            calls,
        };
        (session, send, receive)
    }

    pub fn with_features(self, features: SessionFeatures) -> Self {
        Self { features, ..self }
    }

    /// The session has background work, whichever thread is asked about.
    pub fn with_background_work(self, background_work: bool) -> Self {
        Self {
            background_work,
            ..self
        }
    }

    pub fn calls(&self) -> Vec<Call> {
        let calls = self.calls.lock().unwrap_or_else(PoisonError::into_inner);
        calls.clone()
    }

    fn record(&self, call: Call) {
        let mut calls = self.calls.lock().unwrap_or_else(PoisonError::into_inner);
        calls.push(call);
    }
}

#[async_trait]
impl SessionRuntime for FakeSession {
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
        Err(self.unsupported("read thread snapshot"))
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
    async fn close(&self) {
        self.record(Call::Close);
    }
}
