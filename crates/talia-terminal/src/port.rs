//! The terminals another crate types a project's script into.

use std::path::PathBuf;

use async_trait::async_trait;
use futures_util::StreamExt as _;
use futures_util::stream::BoxStream;
use talia_contracts::NonBlankString;
use talia_kernel::{
    Cause, MayWrite, RunningShell, ScriptShell, ScriptTerminal, ScriptTerminals, ShellEvent,
    TerminalActivity, cause,
};
use talia_model::ThreadId;

use crate::feature::Shared;
use crate::manager::{CloseRequest, OpenRequest, Terminals, WriteRequest};

pub(crate) struct Port(pub Shared);

#[async_trait]
impl TerminalActivity for Port {
    async fn has_active_subprocess(&self, thread_id: &ThreadId) -> bool {
        let terminals = &self.0.get().terminals;
        terminals.has_active_subprocess(thread_id.as_str()).await
    }

    async fn is_open_in(&self, folders: &[PathBuf]) -> bool {
        self.0.get().terminals.is_open_in(folders).await
    }

    async fn close_on_settle(&self, thread_id: &ThreadId) {
        let terminals = &self.0.get().terminals;
        terminals.close_on_settle(thread_id.as_str()).await;
    }

    fn running_shells(&self) -> Vec<RunningShell> {
        self.0.get().terminals.running_shells()
    }
}

#[async_trait]
impl ScriptTerminals for Port {
    async fn open(&self, terminal: ScriptTerminal) -> Result<Option<ScriptShell>, Cause> {
        self.0.get().terminals.open_script(terminal).await
    }

    fn watch(&self, thread_id: &str, terminal_id: &str) -> BoxStream<'static, ShellEvent> {
        self.0.get().terminals.watch(thread_id, terminal_id).boxed()
    }

    async fn write(
        &self,
        thread_id: &str,
        terminal_id: &str,
        data: String,
        pid: Option<i32>,
        may_write: Option<MayWrite>,
    ) -> Result<bool, Cause> {
        let request = WriteRequest {
            thread_id: thread_id.into(),
            terminal_id: terminal_id.into(),
            data,
            expected_pid: pid,
            ..WriteRequest::default()
        };
        let written = self.0.get().terminals.write(request, None, may_write).await;
        written.map_err(cause)
    }

    async fn close(
        &self,
        thread_id: &str,
        terminal_id: &str,
        pid: Option<i32>,
    ) -> Result<(), Cause> {
        let request = CloseRequest {
            thread_id: thread_id.into(),
            terminal_id: Some(terminal_id.into()),
            expected_pid: pid,
            delete_history: false,
        };
        let closed = self.0.get().terminals.close(request).await;
        closed.map_err(cause)
    }

    async fn delete(&self, thread_id: &str, terminal_id: &str) -> Result<(), Cause> {
        let request = CloseRequest {
            thread_id: thread_id.into(),
            terminal_id: Some(terminal_id.into()),
            expected_pid: None,
            delete_history: true,
        };
        let closed = self.0.get().terminals.close(request).await;
        closed.map_err(cause)
    }

    async fn close_idle(&self, thread_id: &str, terminal_id: &str, pid: Option<i32>) {
        let terminals = &self.0.get().terminals;
        terminals
            .close_idle(thread_id, Some(terminal_id), pid)
            .await;
    }
}

impl Terminals {
    /// [`Terminals::open`] as the port asks for it.
    pub async fn open_script(
        &self,
        terminal: ScriptTerminal,
    ) -> Result<Option<ScriptShell>, Cause> {
        let worktree = terminal.worktree_path.map(NonBlankString::new);
        let thread_id = terminal.thread_id.clone();
        let terminal_id = terminal.terminal_id.clone();
        let request = OpenRequest {
            thread_id: terminal.thread_id,
            terminal_id: terminal.terminal_id,
            cwd: terminal.cwd,
            worktree_path: Some(worktree.transpose().map_err(cause)?),
            env: terminal.env,
            stop_on_settle: Some(terminal.stop_on_settle),
            ..OpenRequest::default()
        };
        self.open(request).await.map_err(cause)?;
        Ok(self.shell(&thread_id, &terminal_id))
    }
}
