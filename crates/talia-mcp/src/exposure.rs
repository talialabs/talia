//! Agents that load tools as they need them (`McpToolExposure.ts`): they are
//! listed a few, and find the others with `tool_search`. Codex and agents that
//! speak ACP do this; Claude defers tools itself and is listed all of them.

use std::cmp::Reverse;
use std::collections::HashSet;
use std::sync::{Mutex, MutexGuard, PoisonError};

use axum::http::HeaderMap;
use indexmap::IndexMap;
use serde::Serialize;
use serde_json::{Value, json};

use crate::catalogue::{Definition, View};

pub const TOOL_SEARCH: &str = "tool_search";
pub const TOOL_CALL: &str = "tool_call";

const DIRECT_TOOLS: [&str; 4] = [
    "orchestrator_capabilities",
    "delegate_task",
    "task_status",
    TOOL_SEARCH,
];
/// The only tools Codex lists when it runs the others from code
/// (`CODEX_DIRECT_ONLY_T3_TOOLS`).
const CODEX_DIRECT_ONLY: [&str; 2] = ["t3_thread_wait", "delegate_task"];

const MAX_RESULTS: usize = 10;
/// Antigravity cuts longer results.
const MAX_PROXY_SCHEMA_BYTES: usize = 8_000;
/// Nobody says here that a session ended, so only the newest are kept.
const MAX_SESSIONS: usize = 256;

/// `T3-Tool-Exposure`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Tools the agent finds are listed to it from then on.
    Deferred,
    /// The agent's list never changes: it calls what it finds with `tool_call`.
    Proxy,
}

/// What a request's headers say about the tools it wants listed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Exposure {
    pub mode: Option<Mode>,
    direct_only: bool,
}

impl Exposure {
    pub fn read(headers: &HeaderMap) -> Self {
        let value = |name| {
            let value = headers.get(name).and_then(|value| value.to_str().ok());
            value.map(str::trim)
        };
        Self {
            mode: match value("t3-tool-exposure") {
                Some("deferred") => Some(Mode::Deferred),
                Some("deferred-proxy") => Some(Mode::Proxy),
                _ => None,
            },
            direct_only: value("t3-direct-tools") == Some("1"),
        }
    }
}

/// A tool as `tool_search` shows it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Found {
    name: String,
    description: String,
    #[serde(rename = "inputSchema", skip_serializing_if = "Option::is_none")]
    input_schema: Option<Value>,
}

/// The tools each credential's agent has found.
#[derive(Default)]
pub struct Loaded(Mutex<IndexMap<String, HashSet<String>>>);

fn score(tool: &View, terms: &[&str]) -> usize {
    let name = tool.name.to_lowercase();
    let description = tool.description.to_lowercase();
    let score = |term: &&str| match *term {
        term if term == name => 100,
        term if name.contains(term) => 3,
        term if description.contains(term) => 1,
        _ => 0,
    };
    terms.iter().map(score).sum()
}

fn fits(found: &[Found]) -> bool {
    talia_json::to_string(&json!({ "tools": found }))
        .is_ok_and(|text| text.len() <= MAX_PROXY_SCHEMA_BYTES)
}

/// The results with their schemas, as far as they fit into one answer.
fn with_schemas<'a>(tools: impl Iterator<Item = &'a View>) -> Vec<Found> {
    let mut found = Vec::new();
    for tool in tools {
        for input_schema in [Some(tool.input_schema.clone()), None] {
            found.push(Found {
                name: tool.name.clone(),
                description: tool.description.clone(),
                input_schema,
            });
            if fits(&found) {
                break;
            }
            found.pop();
        }
        if found.last().is_some_and(|last| last.name == tool.name) {
            continue;
        }
        if found.is_empty() {
            let start = talia_prims::js::slice(&tool.description, 0, Some(200));
            found.push(Found {
                name: tool.name.clone(),
                description: format!("{start} (Truncated: exceeds response budget.)"),
                input_schema: None,
            });
        }
        break;
    }
    found
}

impl Loaded {
    fn sessions(&self) -> MutexGuard<'_, IndexMap<String, HashSet<String>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn is_listed(&self, credential_id: &str, exposure: Exposure, tool: &str) -> bool {
        if exposure.direct_only && !CODEX_DIRECT_ONLY.contains(&tool) {
            return false;
        }
        match exposure.mode {
            None => tool != TOOL_SEARCH && tool != TOOL_CALL,
            Some(Mode::Proxy) => tool == TOOL_CALL || DIRECT_TOOLS.contains(&tool),
            Some(Mode::Deferred) => {
                let sessions = self.sessions();
                let loaded = sessions.get(credential_id);
                DIRECT_TOOLS.contains(&tool) || loaded.is_some_and(|it| it.contains(tool))
            }
        }
    }

    /// Finds tools by name or purpose. Unless the agent uses `tool_call`, they
    /// are listed to it from now on. `talias`: the agent knows them by talia's
    /// names; one it has from before the renaming is found too.
    pub fn search<'a>(
        &self,
        credential_id: &str,
        mode: Option<Mode>,
        query: &str,
        talias: bool,
        tools: impl Iterator<Item = &'a Definition>,
    ) -> Vec<Found> {
        let query = query.to_lowercase();
        let separates = |c: char| !matches!(c, 'a'..='z' | '0'..='9' | '_');
        let mut terms: Vec<&str> = query.split(separates).filter(|it| !it.is_empty()).collect();
        let proxy = mode == Some(Mode::Proxy);
        let about_reminders = |term: &&str| matches!(*term, "remind" | "reminder" | "reminders");
        if proxy && terms.iter().any(about_reminders) {
            terms.push("schedule_task");
        }
        if talias {
            terms
                .iter_mut()
                .for_each(|term| *term = talia_agent_names::shown(term));
        }
        let mut matches: Vec<(usize, &Definition)> = tools
            .filter(|tool| tool.name != TOOL_SEARCH && tool.name != TOOL_CALL)
            .map(|tool| (score(tool.view(talias), &terms), tool))
            .filter(|(score, _)| *score > 0)
            .collect();
        matches.sort_by_key(|(score, _)| Reverse(*score));
        let matches = matches.into_iter().take(MAX_RESULTS).map(|(_, tool)| tool);
        if proxy {
            return with_schemas(matches.map(|tool| tool.view(talias)));
        }
        let matches: Vec<&Definition> = matches.collect();
        let views = matches.iter().map(|tool| tool.view(talias));
        let found: Vec<Found> = views
            .map(|tool| Found {
                name: tool.name.clone(),
                description: tool.description.clone(),
                input_schema: None,
            })
            .collect();
        if !found.is_empty() {
            let mut sessions = self.sessions();
            let mut loaded = sessions.shift_remove(credential_id).unwrap_or_default();
            loaded.extend(matches.iter().map(|tool| tool.name.clone()));
            sessions.insert(credential_id.to_owned(), loaded);
            while sessions.len() > MAX_SESSIONS {
                sessions.shift_remove_index(0);
            }
        }
        found
    }
}
