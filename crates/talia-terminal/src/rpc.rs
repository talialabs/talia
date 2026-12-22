//! The methods, as `ws.ts` answers them.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use async_trait::async_trait;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use talia_app::{Registry, RpcError, RpcRequest, RpcSink, Streaming};
use talia_contracts::ProviderInstanceId;
use talia_contracts_rpc as wire;
use talia_model::ThreadId;

use crate::error::TerminalError;
use crate::feature::{Services, Shared};
use crate::manager::{
    AttachRequest, CloseRequest, Cursor, ObserveRequest, OpenRequest, OutputStream, WritePhase,
    WriteRequest,
};
use crate::provider;

fn die(error: impl std::fmt::Display) -> RpcError {
    RpcError::Die(error.to_string())
}

fn decode<T: DeserializeOwned>(payload: Value) -> Result<T, RpcError> {
    serde_json::from_value(payload).map_err(die)
}

fn encode(value: impl Serialize) -> Result<Value, RpcError> {
    serde_json::to_value(value).map_err(die)
}

/// A column or row count; the schema keeps them in range.
fn size(value: u64) -> u16 {
    u16::try_from(value).unwrap_or(u16::MAX)
}

fn cursor(
    after_sequence: Option<Option<u64>>,
    generation: Option<Option<talia_contracts::TrimmedNonEmptyString>>,
    max_history_bytes: Option<Option<u64>>,
    supports: Option<Option<bool>>,
) -> Cursor {
    Cursor {
        after_sequence: after_sequence.flatten(),
        generation: generation.flatten().map(Into::into),
        max_history_bytes: max_history_bytes
            .flatten()
            .map(|max| usize::try_from(max).unwrap_or(usize::MAX)),
        supports_sequence_state: supports.flatten() == Some(true),
    }
}

impl Services {
    /// What a terminal's environment is made of: what the client sent, and what
    /// its provider instance adds.
    fn launch_environment(
        &self,
        env: Option<Option<wire::TerminalOpenInputEnv>>,
        instance: Option<Option<ProviderInstanceId>>,
    ) -> Result<(BTreeMap<String, String>, BTreeSet<String>), RpcError> {
        let mut env: BTreeMap<String, String> = env.flatten().into_iter().flatten().collect();
        let mut unset = BTreeSet::new();
        if let Some(id) = instance.flatten() {
            let settings = self.settings.current();
            let host = provider::Host {
                home: &self.home,
                path: self.path.as_deref(),
            };
            provider::apply(&settings, &id, host, &mut env, &mut unset)?;
        }
        Ok((env, unset))
    }

    /// Brings the thread's worktree back when the terminal's folder is missing
    /// in it (`makePrepareTerminalLaunch`). Its setup runs with the next turn.
    async fn restored(&self, thread_id: &str, error: &TerminalError) -> bool {
        let (TerminalError::CwdNotFound { cwd }, Some(reads), Some(worktrees)) =
            (error, self.reads.get(), self.worktrees.get())
        else {
            return false;
        };
        let Ok(id) = ThreadId::try_from(thread_id.to_owned()) else {
            return false;
        };
        let Ok(Some(thread)) = reads.find_thread(&id).await else {
            return false;
        };
        let worktree = thread.worktree_path.as_ref();
        if !worktree.is_some_and(|worktree| Path::new(cwd).starts_with(worktree.as_str())) {
            return false;
        }
        let restored = worktrees.restore(&thread).await;
        if let Err(error) = &restored {
            tracing::warn!(%error, thread = thread_id, "could not recreate a worktree");
        }
        restored.is_ok()
    }

    async fn open(&self, input: wire::TerminalOpenInput) -> Result<Value, RpcError> {
        let (env, unset_env) = self.launch_environment(input.env, input.provider_instance_id)?;
        let request = OpenRequest {
            thread_id: input.thread_id.into(),
            terminal_id: input.terminal_id.into(),
            cwd: input.cwd.into(),
            worktree_path: input.worktree_path,
            cols: input.cols.flatten().map(size),
            rows: input.rows.flatten().map(size),
            env,
            unset_env,
            stop_on_settle: input.stop_on_settle.flatten(),
        };
        let opened = match self.terminals.open(request.clone()).await {
            Err(error) if self.restored(&request.thread_id, &error).await => {
                self.terminals.open(request).await
            }
            opened => opened,
        };
        encode(opened?)
    }

    async fn attach(
        &self,
        input: wire::TerminalAttachInput,
        viewer: &str,
    ) -> Result<OutputStream, RpcError> {
        // The provider's variables only matter if the attach starts a shell.
        let (env, unset_env) = self.launch_environment(input.env, input.provider_instance_id)?;
        let request = AttachRequest {
            thread_id: input.thread_id.into(),
            terminal_id: input.terminal_id.into(),
            cwd: input.cwd.flatten().map(Into::into),
            worktree_path: input.worktree_path,
            cols: input.cols.flatten().map(size),
            rows: input.rows.flatten().map(size),
            env,
            unset_env,
            stop_on_settle: input.stop_on_settle.flatten(),
            restart_if_not_running: input.restart_if_not_running.flatten() == Some(true),
            resume: input.resume.flatten() == Some(true),
            cursor: cursor(
                input.after_sequence,
                input.session_generation,
                input.max_history_bytes,
                input.supports_snapshot_sequence_state,
            ),
        };
        let attached = match self.terminals.attach(request.clone(), viewer).await {
            Err(error) if self.restored(&request.thread_id, &error).await => {
                self.terminals.attach(request, viewer).await
            }
            attached => attached,
        };
        Ok(attached?)
    }

    async fn observe(
        &self,
        input: wire::TerminalObserveInput,
        viewer: &str,
    ) -> Result<OutputStream, RpcError> {
        let request = ObserveRequest {
            thread_id: input.thread_id.into(),
            terminal_id: input.terminal_id.into(),
            cursor: cursor(
                input.after_sequence,
                input.session_generation,
                input.max_history_bytes,
                input.supports_snapshot_sequence_state,
            ),
        };
        Ok(self.terminals.observe(request, viewer).await?)
    }

    async fn write(&self, request: RpcRequest) -> Result<Value, RpcError> {
        let input: wire::TerminalWriteInput = decode(request.payload)?;
        let phase = |phase: &str| match phase {
            "start" => WritePhase::Start,
            "continue" => WritePhase::Continue,
            "end" => WritePhase::End,
            _ => WritePhase::Abort,
        };
        let write = WriteRequest {
            thread_id: input.thread_id.into(),
            terminal_id: input.terminal_id.into(),
            data: input.data,
            bracketed_paste: input.bracketed_paste.map(|p| phase(p.as_str())),
            plain_write: input.plain_write.map(|p| phase(p.as_str())),
            binary: input.binary == Some(true),
            reply: input.reply == Some(true),
            // A number no process can have never matches one.
            expected_pid: input
                .expected_pid
                .map(|pid| i32::try_from(pid).unwrap_or(-1)),
        };
        let viewer = &request.session.client_id;
        self.terminals.write(write, Some(viewer), None).await?;
        Ok(Value::Null)
    }

    async fn resize(&self, request: RpcRequest) -> Result<Value, RpcError> {
        let input: wire::TerminalResizeInput = decode(request.payload)?;
        let grid = (size(input.cols), size(input.rows));
        let viewer = &request.session.client_id;
        self.terminals
            .resize(&input.thread_id, &input.terminal_id, grid, Some(viewer))
            .await?;
        Ok(Value::Null)
    }

    async fn clear(&self, request: RpcRequest) -> Result<Value, RpcError> {
        let input: wire::TerminalClearInput = decode(request.payload)?;
        self.terminals
            .clear(&input.thread_id, &input.terminal_id)
            .await?;
        Ok(Value::Null)
    }

    async fn close(&self, request: RpcRequest) -> Result<Value, RpcError> {
        let input: wire::TerminalCloseInput = decode(request.payload)?;
        self.terminals
            .close(CloseRequest {
                thread_id: input.thread_id.into(),
                terminal_id: input.terminal_id.flatten().map(Into::into),
                expected_pid: None,
                delete_history: input.delete_history.flatten() == Some(true),
            })
            .await?;
        Ok(Value::Null)
    }
}

async fn pump(mut stream: OutputStream, sink: &mut dyn RpcSink) -> Result<(), RpcError> {
    loop {
        let batch = stream.next_batch().await;
        let items: Vec<Value> = batch.into_iter().map(encode).collect::<Result<_, _>>()?;
        sink.send(items).await?;
    }
}

struct Attach(Shared);

#[async_trait]
impl Streaming for Attach {
    async fn run(&self, request: RpcRequest, sink: &mut dyn RpcSink) -> Result<(), RpcError> {
        let input = decode(request.payload)?;
        let viewer = &request.session.client_id;
        let follow = async { pump(self.0.get().attach(input, viewer).await?, sink).await };
        tokio::select! {
            done = follow => done,
            () = request.cancelled.cancelled() => Ok(()),
        }
    }
}

struct Observe(Shared);

#[async_trait]
impl Streaming for Observe {
    async fn run(&self, request: RpcRequest, sink: &mut dyn RpcSink) -> Result<(), RpcError> {
        let input = decode(request.payload)?;
        let viewer = &request.session.client_id;
        let follow = async { pump(self.0.get().observe(input, viewer).await?, sink).await };
        tokio::select! {
            done = follow => done,
            () = request.cancelled.cancelled() => Ok(()),
        }
    }
}

struct Metadata(Shared);

#[async_trait]
impl Streaming for Metadata {
    async fn run(&self, request: RpcRequest, sink: &mut dyn RpcSink) -> Result<(), RpcError> {
        let follow = async {
            let mut events = self.0.get().terminals.watch_metadata();
            loop {
                let event = events.next().await;
                sink.send(vec![encode(event)?]).await?;
            }
        };
        tokio::select! {
            done = follow => done,
            () = request.cancelled.cancelled() => Ok(()),
        }
    }
}

macro_rules! unary {
    ($app:expr, $services:expr, $method:literal, $handler:ident) => {{
        let services = $services.clone();
        $app.unary($method, move |request: RpcRequest| {
            let services = services.clone();
            async move { services.get().$handler(request).await }
        });
    }};
}

pub(crate) fn register(app: &mut Registry, services: &Shared) {
    let open = services.clone();
    app.unary("terminal.open", move |request: RpcRequest| {
        let services = open.clone();
        async move { services.get().open(decode(request.payload)?).await }
    });
    app.stream("terminal.attach", Attach(services.clone()));
    app.stream("terminal.observe", Observe(services.clone()));
    app.stream("subscribeTerminalMetadata", Metadata(services.clone()));
    unary!(app, services, "terminal.write", write);
    unary!(app, services, "terminal.resize", resize);
    unary!(app, services, "terminal.clear", clear);
    unary!(app, services, "terminal.close", close);
}
