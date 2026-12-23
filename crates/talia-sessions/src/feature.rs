use std::sync::Arc;

use talia_agent_scope::AgentScopes;
use talia_app::{Feature, HookError, Phase, Registry};
use talia_kernel::{
    AgentServers, AttachmentTexts, BrokenRuntimes, CommandOutput, Dispatcher, Env, EventSink,
    McpCredentials, Reads, SessionEventStore, Sessions, SettingsReader, SignInGate, ThreadViewers,
};
use talia_provider::{AdapterCatalog, NativeSink};
use tokio::signal::unix::{SignalKind, signal};

use crate::manager::{SessionDeps, SessionManager};

/// Provides [`Sessions`]. Register it before the feature that runs turns: the
/// stop hooks run in reverse, and the runs have to stop first.
pub struct SessionsFeature;

impl Feature for SessionsFeature {
    fn name(&self) -> &'static str {
        "sessions"
    }

    fn register(&self, app: &mut Registry) {
        let manager = SessionManager::new(SessionDeps {
            env: app.needs::<Env>(),
            catalog: app.needs::<dyn AdapterCatalog>(),
            sink: app.needs::<dyn EventSink>(),
            reads: app.needs::<dyn Reads>(),
            dispatcher: app.needs::<dyn Dispatcher>(),
            settings: app.wants::<dyn SettingsReader>(),
            session_events: app.wants::<dyn SessionEventStore>(),
            mcp: app.wants::<dyn McpCredentials>(),
            command_output: app.wants::<dyn CommandOutput>(),
            sign_ins: app.wants::<dyn SignInGate>(),
            broken: app.wants::<dyn BrokenRuntimes>(),
            attachment_texts: app.wants::<dyn AttachmentTexts>(),
            scopes: app.wants::<AgentScopes>(),
            agent_servers: app.wants::<dyn AgentServers>(),
            viewers: app.wants::<dyn ThreadViewers>(),
            native_log: app.wants::<dyn NativeSink>(),
        });
        app.provides::<dyn Sessions>(Arc::new(manager.clone()));
        app.stream(
            "orchestration.subscribePromptSuggestion",
            manager.prompt_suggestions(),
        );

        // The agents get a signal of the terminal or the service manager too.
        // What they report then must not be taken for the end of their turns,
        // so this does not wait for the stop hooks.
        let on_signal = manager.clone();
        app.on_start(Phase::Configure, move |stop| {
            let manager = on_signal.clone();
            async move {
                let mut terminate = signal(SignalKind::terminate())?;
                let mut interrupt = signal(SignalKind::interrupt())?;
                tokio::spawn(async move {
                    tokio::select! {
                        _ = terminate.recv() => manager.ignore_events(),
                        _ = interrupt.recv() => manager.ignore_events(),
                        () = stop.cancelled() => {}
                    }
                });
                Ok::<_, HookError>(())
            }
        });
        // Ends the processes of an instance whose settings have changed.
        let on_settings = manager.clone();
        let settings = app.wants::<dyn SettingsReader>();
        app.on_start(Phase::StartWorkers, move |stop| {
            let (manager, settings) = (on_settings.clone(), settings.clone());
            async move {
                if let Some(settings) = settings.get() {
                    let changes = settings.changes();
                    tokio::spawn(async move { manager.follow_settings(changes, stop).await });
                }
                Ok::<_, HookError>(())
            }
        });
        app.on_stop(move || {
            let manager = manager.clone();
            async move {
                manager.shutdown().await;
                Ok(())
            }
        });
    }
}
