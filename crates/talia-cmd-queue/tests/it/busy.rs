//! Agent processes, some of which still have background work.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;
use talia_kernel::testing::FakeSession;
use talia_kernel::{ReleaseReason, SessionError, Sessions, TurnHold};
use talia_model::*;
use talia_provider::{AdapterEvents, OpenSession, SessionRuntime};

use crate::stored::parse;

pub struct Busy(Vec<Arc<FakeSession>>);

impl Busy {
    /// What became of the loads before a turn.
    pub fn restart_loads(&self) -> Vec<String> {
        self.0.iter().flat_map(|it| it.restart_loads()).collect()
    }

    /// The sessions of the answer's threads.
    pub fn before(answer: &Value) -> Self {
        let threads = answer["before"]["threads"].as_object().unwrap().values();
        let mut sessions = Vec::new();
        for thread in threads {
            for session in thread["providerSessions"].as_array().unwrap() {
                let agent = session["providerInstanceId"].as_str().unwrap();
                let busy = answer["providers"][agent]["backgroundWork"] == true;
                let provider_thread = parse(&thread["providerThreads"][0]);
                let (session, _, _) = FakeSession::new(parse(session), provider_thread);
                sessions.push(Arc::new(session.with_background_work(busy)));
            }
        }
        Self(sessions)
    }
}

#[async_trait]
impl Sessions for Busy {
    async fn open(&self, _: OpenSession) -> Result<Arc<dyn SessionRuntime>, SessionError> {
        panic!("the queue opens no session")
    }
    async fn get(&self, id: &ProviderSessionId) -> Option<Arc<dyn SessionRuntime>> {
        let found = self.0.iter().find(|s| s.provider_session().id == *id);
        found.map(|session| session.clone() as Arc<dyn SessionRuntime>)
    }
    async fn release(
        &self,
        _: &ProviderSessionId,
        _: ReleaseReason,
        _: Option<String>,
    ) -> Result<(), SessionError> {
        panic!("the queue releases no session")
    }
    async fn detach(
        &self,
        _: &ProviderSessionId,
        _: &ThreadId,
        _: Option<String>,
    ) -> Result<(), SessionError> {
        panic!("the queue detaches no session")
    }
    async fn hold_for_turn(&self, _: &ProviderSessionId, _: &ProviderThreadId, _: u64) -> TurnHold {
        TurnHold(None)
    }
    async fn turn_events(
        &self,
        _: &ProviderSessionId,
        _: &[ProviderThreadId],
    ) -> Result<AdapterEvents, SessionError> {
        panic!("the queue follows no turn")
    }
    async fn shutdown(&self) {}
}
