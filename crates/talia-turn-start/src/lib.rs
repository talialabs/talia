//! Prepares a stored run and hands it to the agent
//! (`ProviderTurnStartService.ts`): opens or reuses the session, loads the
//! native thread, moves the run to `running` and gives it to the
//! [`talia_kernel::RunExecutor`]. A start that fails for good is written on the
//! run.
//!
//! - [`starter`](Starter): the order of a start.
//! - `load`: which native thread the turn runs in.
//! - `dropped`: stopped turns that the agent did not keep.
//! - `checks`: what is refused before that.
//! - `context`, `prompt`, `notes`: what is sent.
//! - `handoff`, `history`: what the agent missed of earlier turns.
//! - `delivery`: puts what the agent must be told before the user's words.
//! - `settle`: ends a run that never started.
//! - `effects`: the outbox effects `provider-turn.start` and
//!   `provider-turn.restart`.
//!
//! What is left out, and what happens instead, is in
//! `docs/design/as-built/talia-turn-start.md`.

#![allow(
    clippy::result_large_err,
    reason = "the error type is the provider interface's"
)]

mod checks;
mod context;
mod controls;
mod delivery;
mod dropped;
mod effects;
mod failure;
mod handoff;
mod history;
mod load;
mod notes;
mod prompt;
mod records;
mod settle;
mod starter;

use std::sync::Arc;

use talia_app::{Feature, Need, Registry};
use talia_kernel::{
    Env, EventSink, OrchestrationRegistry, PolicyResolver, Reads, RunExecutor, Sessions,
    TurnStarter,
};

pub use effects::{RestartTurn, StartTurnEffect};
pub use starter::Starter;

/// What a start calls.
#[derive(Clone)]
pub struct Services {
    pub env: Need<Env>,
    pub reads: Need<dyn Reads>,
    pub sink: Need<dyn EventSink>,
    pub sessions: Need<dyn Sessions>,
    pub policy: Need<dyn PolicyResolver>,
    pub runs: Need<dyn RunExecutor>,
}

/// Provides [`TurnStarter`] and handles the two effects that start turns.
pub struct TurnStartFeature;

impl Feature for TurnStartFeature {
    fn name(&self) -> &'static str {
        "turn-start"
    }

    fn register(&self, app: &mut Registry) {
        let services = Services {
            env: app.needs::<Env>(),
            reads: app.needs::<dyn Reads>(),
            sink: app.needs::<dyn EventSink>(),
            sessions: app.needs::<dyn Sessions>(),
            policy: app.needs::<dyn PolicyResolver>(),
            runs: app.needs::<dyn RunExecutor>(),
        };
        let starter = Arc::new(Starter::new(services.clone()));
        app.provides::<dyn TurnStarter>(starter.clone());
        app.effect(
            "provider-turn.start",
            Arc::new(StartTurnEffect::new(starter.clone())),
        );
        app.effect(
            "provider-turn.restart",
            Arc::new(RestartTurn::new(services, starter)),
        );
    }
}
