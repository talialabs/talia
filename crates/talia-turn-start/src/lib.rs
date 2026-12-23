//! Prepares a stored run and hands it to the agent
//! (`ProviderTurnStartService.ts`): opens or reuses the session, loads the
//! native thread, moves the run to `running` and gives it to the
//! [`talia_kernel::RunExecutor`]. A start that fails for good is written on the
//! run.
//!
//! - [`starter`](Starter): the order of a start.
//! - `load`: which native thread the turn runs in.
//! - `fork`: the first turn of a forked thread, and what a side chat is told of
//!   its parent.
//! - `dropped`: stopped turns that the agent did not keep.
//! - `admission`: a delegated task waits until its model can take it.
//! - `checks`: what is refused before that.
//! - `compacted`: the move onto a copy compacted in the background.
//! - `worktree`: brings back a folder that is gone.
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

mod admission;
mod checks;
mod compacted;
mod context;
mod controls;
mod delivery;
mod dropped;
mod effects;
mod failure;
mod fork;
mod handoff;
mod load;
mod notes;
mod prompt;
mod records;
mod rewound;
mod settle;
mod starter;
mod worktree;

use std::sync::Arc;

use talia_app::{Feature, Need, Registry, Want};
use talia_kernel::{
    ContextHandoffs, DelegateLaunches, Env, EventSink, FolderLeases, OrchestrationRegistry,
    PolicyResolver, Reads, RunExecutor, Sessions, SettingsReader, SignInGate, TurnStarter,
    WorktreeRestore,
};
use talia_provider::BackgroundCompactions;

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
    /// Without it a fork's agent must have its native conversation.
    pub handoffs: Want<dyn ContextHandoffs>,
    /// Without it a thread whose worktree is gone cannot start.
    pub worktrees: Want<dyn WorktreeRestore>,
    /// Without it nobody else changes folders.
    pub leases: Want<dyn FolderLeases>,
    /// Without it nobody signs out by typing `/logout`.
    pub sign_ins: Want<dyn SignInGate>,
    /// Without it no run starts on a copy compacted in the background.
    pub compactions: Want<BackgroundCompactions>,
    pub settings: Want<dyn SettingsReader>,
    /// Without it delegated tasks start all at once.
    pub launches: Want<dyn DelegateLaunches>,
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
            handoffs: app.wants::<dyn ContextHandoffs>(),
            worktrees: app.wants::<dyn WorktreeRestore>(),
            leases: app.wants::<dyn FolderLeases>(),
            sign_ins: app.wants::<dyn SignInGate>(),
            compactions: app.wants::<BackgroundCompactions>(),
            settings: app.wants::<dyn SettingsReader>(),
            launches: app.wants::<dyn DelegateLaunches>(),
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
