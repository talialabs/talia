//! The commands the agent has its client run, behind the thread's approval
//! (`guardClientTerminalCreate` and `environmentForSession`, `adapter.ts`).

use std::ffi::OsString;
use std::sync::Arc;

use serde_json::Value;
use talia_model::ThreadId;

use super::{Shared, State};
use crate::error::AcpError;
use crate::js::{Object, text as text_of, trimmed};
use crate::policy::{ChangedPaths, Disposition};
use crate::runtime::Runtime;
use crate::servers;
use crate::terminals::{Epoch, Options, Terminals, needs_approval, not_allowed, resolve_embedded};

/// For how many calls the commands of their terminals are kept.
const SHOWN: usize = 256;

impl State {
    /// A native session was opened for `thread`. One that is known keeps its
    /// thread: reopening a fork's does not make it the first thread's.
    pub(super) fn belongs(&mut self, native: &str, thread: &ThreadId) {
        let known = self.threads.get(native);
        let known = known.and_then(|it| it.app_thread_id.clone());
        let owners = self.owners.entry(native.to_owned());
        owners.or_insert_with(|| known.unwrap_or_else(|| thread.clone()));
    }

    /// Whether the agent may have a command run now. A command itself asks
    /// nobody: the agent asks with `session/request_permission` first, and what
    /// the user allowed there is remembered in the grants.
    fn may_execute(&self, runtime: &Arc<Runtime>) -> Result<(), AcpError> {
        let live = self.runtime.as_ref();
        let live = live.is_some_and(|live| Arc::ptr_eq(live, runtime));
        // After Stop nothing begins, until a turn does.
        let turn = self.turn.as_ref();
        let stopped = self.background.stopped || turn.is_some_and(|turn| turn.interrupted);
        if !live || stopped || self.out.is_none() {
            return Err(not_allowed());
        }
        // Without a turn this is what the last one was allowed.
        let policy = &self.policy;
        match policy.operation(Some("execute"), &ChangedPaths::default()) {
            Disposition::Allow => Ok(()),
            Disposition::Deny => Err(not_allowed()),
            Disposition::Ask => {
                let of_turn = turn.is_some_and(|turn| self.grants.turn.as_ref() == Some(&turn.id));
                match self.grants.session || of_turn {
                    true => Ok(()),
                    false => Err(needs_approval()),
                }
            }
        }
    }
}

impl Shared {
    pub(super) fn offer_terminals(&self, mut options: Options) {
        let host = &self.adapter.host;
        let workspace = &self.input.runtime_policy.environment;
        for (name, value) in workspace {
            talia_claude::settings::set(&mut options.environment, name, value.reveal());
        }
        self.terminals.get_or_init(|| {
            Arc::new(Terminals::new(
                options,
                self.cwd.clone().into(),
                Arc::clone(&host.env.clock),
                Arc::clone(&host.random),
            ))
        });
    }

    /// The terminals, if the agent that runs was offered them. One of version 2
    /// has terminals of its own, with ids of its own.
    fn offered(&self) -> Option<Arc<Terminals>> {
        let offered = self.lock().offered_terminals;
        self.terminals.get().filter(|_| offered).cloned()
    }

    /// Takes up a `terminal/*` request. `false`: the agent was offered none.
    pub(super) fn terminal(
        self: &Arc<Self>,
        runtime: &Arc<Runtime>,
        id: &Value,
        method: &str,
        params: &Object,
    ) -> bool {
        let known = matches!(
            method,
            "terminal/create"
                | "terminal/output"
                | "terminal/wait_for_exit"
                | "terminal/kill"
                | "terminal/release"
        );
        let Some(terminals) = known.then(|| self.offered()).flatten() else {
            return false;
        };
        // Decided as the request comes, and in the order it came: the command
        // begins only if nothing was stopped by then.
        let allowed = (method == "terminal/create").then(|| {
            let state = self.lock();
            let allowed = state.may_execute(runtime).map(|()| terminals.epoch());
            if let Err(error) = &allowed {
                tracing::warn!(%error, "a command of an ACP agent was refused");
            }
            allowed
        });
        let shared = Arc::clone(self);
        let (id, method, params) = (id.clone(), method.to_owned(), params.clone());
        // Held weakly: a session that is given up takes its agent with it.
        let runtime = Arc::downgrade(runtime);
        tokio::spawn(async move {
            let answer = match method.as_str() {
                "terminal/create" => {
                    let allowed = allowed.unwrap_or_else(|| Err(not_allowed()));
                    shared.create_terminal(&terminals, &params, allowed).await
                }
                "terminal/output" => terminals.output(&params),
                "terminal/wait_for_exit" => {
                    drop(shared);
                    terminals.wait_for_exit(&params).await
                }
                "terminal/kill" => terminals.kill(&params).await,
                _ => terminals.release(&params).await,
            };
            if let Some(runtime) = runtime.upgrade() {
                runtime.respond(id, answer);
            }
        });
        true
    }

    async fn create_terminal(
        &self,
        terminals: &Arc<Terminals>,
        params: &Object,
        allowed: Result<Epoch, AcpError>,
    ) -> Result<Value, AcpError> {
        let allowed = allowed?;
        let session = text_of(params, "sessionId").unwrap_or("");
        terminals
            .create(params, self.variables(session), allowed)
            .await
    }

    /// The variables by which a command finds its thread and this server's
    /// tools. A session that is not known to be a thread's, as a subagent's,
    /// gets none: they are credentials.
    fn variables(&self, session: &str) -> Vec<(OsString, OsString)> {
        let owner = self.lock().owners.get(session).cloned();
        let session = owner.and_then(|thread| self.adapter.host.mcp.read(&thread));
        let (Some(session), Some(program)) = (session, servers::program()) else {
            return Vec::new();
        };
        servers::environment(&session, &program)
            .into_iter()
            .map(|(name, value)| (name.into(), value.into()))
            .collect()
    }

    /// Shows what the terminals of a tool call wrote in their place.
    pub(super) fn resolve_terminals(&self, params: &mut Object) {
        let Some(terminals) = self.offered() else {
            return;
        };
        let Some(lines) = resolve_embedded(params, &terminals) else {
            return;
        };
        let call = params.get("update").and_then(|it| it.get("toolCallId"));
        let Some(call) = trimmed(call) else {
            return;
        };
        let mut state = self.lock();
        if let Some(turn) = &mut state.turn {
            turn.terminal_commands
                .insert(call.to_owned(), lines.clone());
        }
        state.terminal_commands.shift_remove(call);
        state.terminal_commands.insert(call.to_owned(), lines);
        if state.terminal_commands.len() > SHOWN {
            state.terminal_commands.shift_remove_index(0);
        }
    }

    /// Stop ends the commands too, without waiting for the agent to do it.
    pub(super) fn stop_terminals(&self) {
        if let Some(terminals) = self.terminals.get() {
            terminals.stop();
        }
    }

    /// It begins with the call; the future waits for its end.
    pub(super) fn end_terminals(&self, for_good: bool) -> impl Future<Output = ()> + Send + use<> {
        let ending = self.terminals.get().map(|it| it.dispose(for_good));
        async move {
            if let Some(ending) = ending {
                ending.await;
            }
        }
    }
}
