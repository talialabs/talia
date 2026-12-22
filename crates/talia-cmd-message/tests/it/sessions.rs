//! The agent processes of an answer.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;
use talia_kernel::testing::FakeSession;
use talia_kernel::{ReleaseReason, SessionError, Sessions, TurnHold};
use talia_model::*;
use talia_provider::{AdapterEvents, OpenSession, SessionFeatures, SessionRuntime};

use crate::stored::parse;

/// The sessions whose records the answer's threads hold are alive.
pub struct Alive(Vec<Arc<FakeSession>>);

impl Alive {
    /// Everything `answer` says about the agents of its threads.
    pub fn before(answer: &Value) -> Self {
        let threads = answer["before"]["threads"].as_object().unwrap().values();
        let mut sessions = Vec::new();
        for thread in threads {
            for session in thread["providerSessions"].as_array().unwrap() {
                let provider_thread = parse(&thread["providerThreads"][0]);
                let agent = session["providerInstanceId"].as_str().unwrap();
                let reports = &answer["providers"][agent]["reportsSteerAcceptance"];
                let busy = &answer["providers"][agent]["backgroundWork"];
                let (session, _events, _receive) =
                    FakeSession::new(parse(session), provider_thread);
                let session = session.with_features(SessionFeatures {
                    reports_steer_acceptance: *reports == true,
                    ..Default::default()
                });
                sessions.push(Arc::new(session.with_background_work(busy == true)));
            }
        }
        Self(sessions)
    }
}

#[async_trait]
impl Sessions for Alive {
    async fn open(&self, _input: OpenSession) -> Result<Arc<dyn SessionRuntime>, SessionError> {
        panic!("a decision opens no session")
    }
    async fn get(&self, id: &ProviderSessionId) -> Option<Arc<dyn SessionRuntime>> {
        let found = self.0.iter().find(|s| s.provider_session().id == *id);
        found.map(|session| session.clone() as Arc<dyn SessionRuntime>)
    }
    async fn release(
        &self,
        _id: &ProviderSessionId,
        _reason: ReleaseReason,
        _detail: Option<String>,
    ) -> Result<(), SessionError> {
        panic!("a decision releases no session")
    }
    async fn detach(
        &self,
        _id: &ProviderSessionId,
        _thread_id: &ThreadId,
        _detail: Option<String>,
    ) -> Result<(), SessionError> {
        panic!("a decision detaches no session")
    }
    async fn hold_for_turn(
        &self,
        _id: &ProviderSessionId,
        _provider_thread_id: &ProviderThreadId,
        _run_ordinal: u64,
    ) -> TurnHold {
        TurnHold(None)
    }
    async fn turn_events(
        &self,
        _id: &ProviderSessionId,
        _provider_thread_ids: &[ProviderThreadId],
    ) -> Result<AdapterEvents, SessionError> {
        panic!("a decision follows no turn")
    }
    async fn shutdown(&self) {}
}
