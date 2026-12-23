//! Where the rows of a turn go, and how a tool's row is written. A shell, an
//! image or a subagent that outlasts its turn keeps the place of that turn
//! (`itemBase`, `emitNode` and the row of `emitTool` of `v2/adapter.ts`).

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use serde_json::{Map, Value, json};
use talia_model::*;

use crate::session::Out;
use crate::tool_items::{self, File, Tool};

pub(crate) struct Place {
    pub thread: ThreadId,
    pub run: Option<RunId>,
    pub root: NodeId,
    pub run_ordinal: i64,
    /// What its items name: the record the session holds, which for a fork is
    /// not the one the run planned (`state.providerThread.id`).
    pub provider_thread: ProviderThreadId,
    pub id: ProviderTurnId,
    /// What its items' ids begin with: a subagent's calls are named apart.
    pub scope: String,
    /// The thread it is of, for the threads of its subagents.
    pub app_thread: Box<talia_model::Thread>,
    pub model: String,
    ordinals: Mutex<Ordinals>,
}

struct Ordinals {
    known: HashMap<String, i64>,
    next: i64,
}

/// A tool that was called.
#[derive(Clone)]
pub(crate) struct Running {
    pub name: String,
    pub input: Value,
    /// Not known of one that was found running.
    pub started: Option<Timestamp>,
    /// OpenCode can let it go on beside the turn (`canBackground`).
    pub can_background: bool,
}

/// What a tool's row shows of its result.
pub(crate) struct Shown<'a> {
    pub output: Option<&'a str>,
    pub metadata: &'a Value,
    pub files: &'a [File<'a>],
    /// The shell the row stands for.
    pub task: Option<&'a str>,
}

impl Place {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        thread: ThreadId,
        run: Option<RunId>,
        root: NodeId,
        run_ordinal: i64,
        provider_thread: ProviderThreadId,
        id: ProviderTurnId,
        scope: String,
        app_thread: Box<talia_model::Thread>,
        model: String,
        provider_turn_ordinal: i64,
    ) -> Self {
        Self {
            thread,
            run,
            root,
            run_ordinal,
            provider_thread,
            id,
            scope,
            app_thread,
            model,
            ordinals: Mutex::new(Ordinals {
                known: HashMap::new(),
                next: provider_turn_ordinal * 100 + 1,
            }),
        }
    }

    pub fn ordinal(&self, native: &str) -> i64 {
        let mut ordinals = self.ordinals.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(known) = ordinals.known.get(native) {
            return *known;
        }
        let next = ordinals.next;
        ordinals.next += 1;
        ordinals.known.insert(native.to_owned(), next);
        next
    }

    /// The fields every item of a turn has (`itemBase`).
    pub fn base(
        &self,
        out: &Out,
        native: &str,
        status: &str,
        started: Timestamp,
        completed: Option<Timestamp>,
    ) -> Map<String, Value> {
        let driver = out.driver().clone();
        let value = json!({
            "id": derive::turn_item_from_provider_item(&driver, native),
            "threadId": self.thread,
            "runId": self.run,
            "nodeId": derive::node_from_provider_item(&driver, native),
            "providerThreadId": self.provider_thread,
            "providerTurnId": self.id,
            "nativeItemRef": out.native_ref(native, "strong"),
            "parentItemId": null,
            "ordinal": self.ordinal(native),
            "status": status,
            "title": null,
            "startedAt": started,
            "completedAt": completed,
            "updatedAt": out.now,
        });
        match value {
            Value::Object(fields) => fields,
            _ => Map::new(),
        }
    }

    pub fn node(
        &self,
        out: &mut Out,
        native: &str,
        kind: &str,
        status: &str,
        started: Timestamp,
        completed: Option<Timestamp>,
    ) {
        let driver = out.driver().clone();
        out.node(json!({
            "id": derive::node_from_provider_item(&driver, native),
            "threadId": self.thread,
            "runId": self.run,
            "parentNodeId": self.root,
            "rootNodeId": self.root,
            "kind": kind,
            "status": status,
            "countsForRun": false,
            "providerThreadId": self.provider_thread,
            "providerTurnId": self.id,
            "nativeItemRef": out.native_ref(native, "strong"),
            "runtimeRequestId": null,
            "checkpointScopeId": null,
            "startedAt": started,
            "completedAt": completed,
        }));
    }

    /// The node and the row of the call `id`. The row is returned as it was
    /// sent.
    pub fn tool(
        &self,
        out: &mut Out,
        id: &str,
        tool: &Running,
        status: &str,
        shown: &Shown<'_>,
    ) -> Map<String, Value> {
        let status =
            if status == "completed" && tool_items::command_failed(&tool.name, shown.metadata) {
                "failed"
            } else {
                status
            };
        let native = format!("{}{id}", self.scope);
        let started = tool.started.unwrap_or(out.now);
        let completed = (status != "running").then_some(out.now);
        self.node(out, &native, "tool_call", status, started, completed);
        let mut item = self.base(out, &native, status, started, completed);
        if let Some(task) = shown.task {
            item.insert("nativeItemRef".to_owned(), out.native_ref(task, "strong"));
        }
        tool_items::describe(
            &mut item,
            &Tool {
                name: &tool.name,
                input: &tool.input,
                output: shown.output,
                metadata: shown.metadata,
                files: shown.files,
            },
        );
        out.item(Value::Object(item.clone()));
        item
    }
}
