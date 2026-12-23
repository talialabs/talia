//! A continuation that is not made: what the load of its source kept at work
//! has no turn to come (`Orchestrator.ts:20494-20505`).

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::json;
use talia_app::{Need, Want};
use talia_kernel::testing::FakeSession;
use talia_kernel::*;
use talia_model::*;
use talia_provider::{AdapterEvents, OpenSession, SessionRuntime};
use talia_recovery::CarryOn;
use tokio_util::sync::CancellationToken;

use crate::feature::Silent;
use crate::snapshot::{cases, read};
use crate::world::{World, effect};

/// The one session that is live.
struct Live(Arc<FakeSession>);

#[async_trait]
impl Sessions for Live {
    async fn open(&self, _: OpenSession) -> Result<Arc<dyn SessionRuntime>, SessionError> {
        unreachable!()
    }
    async fn get(&self, _: &ProviderSessionId) -> Option<Arc<dyn SessionRuntime>> {
        Some(self.0.clone())
    }
    async fn release(
        &self,
        _: &ProviderSessionId,
        _: ReleaseReason,
        _: Option<String>,
    ) -> Result<(), SessionError> {
        unreachable!()
    }
    async fn detach(
        &self,
        _: &ProviderSessionId,
        _: &ThreadId,
        _: Option<String>,
    ) -> Result<(), SessionError> {
        unreachable!()
    }
    async fn hold_for_turn(&self, _: &ProviderSessionId, _: &ProviderThreadId, _: u64) -> TurnHold {
        TurnHold(None)
    }
    async fn turn_events(
        &self,
        _: &ProviderSessionId,
        _: &[ProviderThreadId],
    ) -> Result<AdapterEvents, SessionError> {
        unreachable!()
    }
    async fn shutdown(&self) {}
}

struct Defaults;

impl SettingsReader for Defaults {
    fn current(&self) -> Arc<ServerSettings> {
        Arc::new(read(&json!({ "continueThreadsAfterServerUpdate": false })))
    }
}

#[tokio::test]
async fn a_try_that_is_not_made_ends_the_load() {
    let cases = cases();
    let (_, case) = { cases.into_iter() }
        .find(|(name, _)| name == "killed-continuation")
        .expect("recorded");
    let world = World::of(&case, &case["startup"]["before"]);
    let (thread_id, source, before) = {
        let mut state = world.state();
        let (id, records) = { state.threads.iter_mut() }
            .find(|(_, records)| {
                let mut runs = records.runs.iter();
                runs.any(|run| matches!(run.restart_continuation_of_run_id, Some(Some(_))))
            })
            .expect("a continuation");
        let session: ProviderSessionId = read(&json!("session"));
        let run = { records.runs.iter_mut() }
            .find(|run| matches!(run.restart_continuation_of_run_id, Some(Some(_))))
            .expect("a continuation");
        run.status = RunStatus::Failed;
        let before = run.restart_continuation_of_run_id.clone().flatten();
        let (source, on) = (run.id.clone(), run.provider_thread_id.clone());
        for thread in &mut records.provider_threads {
            if Some(&thread.id) == on.as_ref() {
                thread.provider_session_id = Some(session.clone());
            }
        }
        (id.clone(), source, before.expect("a run"))
    };
    let capabilities: serde_json::Value =
        serde_json::from_str(include_str!("../../../talia-codex/data/capabilities.json"))
            .expect("capabilities");
    let (session, _, _) = FakeSession::new(
        read(&json!({
            "id": "session", "driver": "codex", "providerInstanceId": "codex",
            "status": "ready", "cwd": "/", "model": "gpt",
            "capabilities": capabilities,
            "createdAt": "2026-01-01T00:00:00.000Z", "updatedAt": "2026-01-01T00:00:00.000Z",
            "lastError": null,
        })),
        world.state().threads[&thread_id].provider_threads[0].clone(),
    );
    let session = Arc::new(session);
    let world = Arc::new(world);
    let carry_on = CarryOn {
        env: Need::ready(Arc::new(world.env.clone())),
        reads: Need::ready(world.clone() as _),
        settings: Need::ready(Arc::new(Defaults) as _),
        dispatcher: Need::ready(Arc::new(Silent) as _),
        delegation: Want::absent(),
        imported: Want::absent(),
        sessions: Want::ready(Arc::new(Live(session.clone())) as _),
    };
    let request = json!({ "type": "provider-runtime.continue", "sourceRunId": source });
    let pending = effect(
        &json!("effect"),
        &json!("command"),
        &json!(thread_id),
        request,
    );
    let done = carry_on.execute(&pending, false, CancellationToken::new());
    done.await.expect("nothing is carried on");
    let loads = [format!("{before} to {source}"), format!("end {source}")];
    assert_eq!(session.restart_loads(), loads);
}
