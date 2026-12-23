//! The terminals an agent of version 2 runs and reports on (`terminal_update`
//! and `terminal_output_chunk`), shown as the calls that name them
//! (`projectAgentTerminalUpdate`, `applyAcpAgentTerminalUpdate`).

use std::collections::HashMap;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use serde_json::{Value, json};
use talia_provider::AdapterEvent;

use super::State;
use crate::flavor::SharedFlavor;
use crate::js::{Object, tail};
use crate::model::{CallStatus, ToolCall};

/// `MAX_AGENT_TERMINAL_OUTPUT_CHARS`
const SHOWN: usize = 320 * 1024;
const KEPT_BYTES: usize = 4 * SHOWN;
const TRIM_BYTES: usize = 256 * 1024;
/// The longest frame of output that is read.
const FRAME_BYTES: usize = 16 * 1024 * 1024;
/// How many calls are remembered with the terminals they name.
const LINKED: usize = 256;

#[derive(Debug, Default, Clone)]
pub(super) struct Terminal {
    pub command: Option<String>,
    output: String,
    /// The start of a character whose end has not come.
    pending: Vec<u8>,
    exit: Option<Value>,
}

impl Terminal {
    pub fn exited(&self) -> bool {
        self.exit.is_some()
    }

    fn append(&mut self, text: &str) {
        self.output.push_str(text);
        let excess = self.output.len().saturating_sub(KEPT_BYTES);
        if excess > 0 {
            let mut start = (excess + TRIM_BYTES).min(self.output.len());
            while !self.output.is_char_boundary(start) {
                start += 1;
            }
            self.output.drain(..start);
        }
    }

    /// Takes the bytes of a frame, keeping an unfinished character for the next.
    fn read(&mut self, data: &str) {
        let Some(frame) = decoded(data) else {
            return;
        };
        let mut bytes = std::mem::take(&mut self.pending);
        bytes.extend(frame);
        let end = whole(&bytes);
        self.append(&String::from_utf8_lossy(&bytes[..end]));
        self.pending = bytes.split_off(end);
    }

    pub fn apply(&mut self, update: &Object) {
        if update.get("sessionUpdate") == Some(&json!("terminal_output_chunk")) {
            if let Some(data) = update.get("data").and_then(Value::as_str) {
                self.read(data);
            }
            return;
        }
        match update.get("command") {
            Some(Value::Null) => self.command = None,
            Some(Value::String(command)) => self.command = Some(command.clone()),
            _ => {}
        }
        match update.get("output") {
            Some(Value::Null) => {
                self.output.clear();
                self.pending.clear();
            }
            Some(output) => {
                if let Some(data) = output["data"].as_str()
                    && decoded(data).is_some()
                {
                    self.output.clear();
                    self.pending.clear();
                    self.read(data);
                }
            }
            None => {}
        }
        match update.get("exitStatus") {
            Some(Value::Null) => self.exit = None,
            Some(status) => {
                let rest = std::mem::take(&mut self.pending);
                self.append(&String::from_utf8_lossy(&rest));
                self.exit = Some(status.clone());
            }
            None => {}
        }
    }
}

/// `decodeBase64TerminalFrame`
fn decoded(data: &str) -> Option<Vec<u8>> {
    if data.len() > FRAME_BYTES.div_ceil(3) * 4 {
        return None;
    }
    let bytes = match data.ends_with('=') {
        true => STANDARD.decode(data),
        false => STANDARD_NO_PAD.decode(data),
    };
    bytes.ok().filter(|bytes| bytes.len() <= FRAME_BYTES)
}

/// Where the last whole character ends.
fn whole(bytes: &[u8]) -> usize {
    let lead = bytes.iter().rposition(|byte| byte & 0xc0 != 0x80);
    let Some(lead) = lead else {
        return bytes.len();
    };
    let length = match bytes[lead] {
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => 1,
    };
    if bytes.len() - lead < length {
        lead
    } else {
        bytes.len()
    }
}

/// By session and terminal id.
#[derive(Debug, Default)]
pub(super) struct Terminals {
    known: HashMap<(String, String), Terminal>,
    /// The calls that name a terminal in their content, with its session.
    linked: Vec<(String, String, String)>,
}

impl Terminals {
    pub fn get(&self, session: &str, id: &str) -> Option<&Terminal> {
        self.known.get(&(session.to_owned(), id.to_owned()))
    }

    /// Remembers which terminals a call names (`rememberEmbeddedTerminals`).
    pub fn link(&mut self, session: &str, call: &ToolCall) {
        let content = call.data.get("content").and_then(Value::as_array);
        for entry in content.into_iter().flatten() {
            let Some(id) = entry["terminalId"]
                .as_str()
                .filter(|_| entry["type"] == "terminal")
            else {
                continue;
            };
            let link = (session.to_owned(), id.to_owned(), call.id.clone());
            if !self.linked.contains(&link) {
                if self.linked.len() == LINKED {
                    self.linked.remove(0);
                }
                self.linked.push(link);
            }
        }
    }

    fn calls<'a>(&'a self, session: &'a str, id: &'a str) -> impl Iterator<Item = &'a str> {
        let linked = self.linked.iter();
        linked
            .filter(move |(of, terminal, _)| of == session && terminal == id)
            .map(|(_, _, call)| call.as_str())
    }
}

impl State {
    /// One report on a terminal of `session`.
    pub(super) fn terminal(
        &mut self,
        flavor: &SharedFlavor,
        session: &str,
        update: &Object,
        out: &mut Vec<AdapterEvent>,
        now: talia_model::Timestamp,
    ) {
        let Some(id) = update.get("terminalId").and_then(Value::as_str) else {
            return;
        };
        let key = (session.to_owned(), id.to_owned());
        let terminal = self.work.terminals.known.entry(key).or_default();
        terminal.apply(update);
        let terminal = terminal.clone();
        if terminal.exited() && self.work.has_listed() {
            self.refresh_roster(session, out, now);
        }
        let running = self.turn.as_ref().filter(|turn| turn.session == session);
        if running.is_none() {
            return;
        }
        let status = match &terminal.exit {
            None => CallStatus::InProgress,
            Some(exit) if exit["exitCode"] == 0 => CallStatus::Completed,
            Some(_) => CallStatus::Failed,
        };
        let linked: Vec<String> = self
            .work
            .terminals
            .calls(session, id)
            .map(str::to_owned)
            .collect();
        let synthetic = linked.is_empty();
        let calls = match synthetic {
            true => vec![format!("acp-agent-terminal:{id}")],
            false => linked,
        };
        let output = tail(&terminal.output, SHOWN);
        self.with_turn(out, now, |_, turn, emit| {
            for id in calls {
                let known = turn.tools.get(&id);
                let mut call = known.cloned().unwrap_or_else(|| {
                    let mut data = Object::new();
                    data.insert("toolCallId".to_owned(), json!(id));
                    ToolCall {
                        id: id.clone(),
                        kind: Some("execute".to_owned()),
                        title: Some(
                            terminal
                                .command
                                .clone()
                                .unwrap_or_else(|| "Terminal".to_owned()),
                        ),
                        status: Some(status),
                        data,
                        ..ToolCall::default()
                    }
                });
                // A call the agent reports keeps its own state.
                let own = known.and_then(|call| call.status).filter(|_| !synthetic);
                call.status = Some(own.unwrap_or(status));
                if let Some(command) = &terminal.command {
                    call.command = Some(command.clone());
                }
                let written = json!({"type": "Text", "text": output});
                call.data.insert("rawOutput".to_owned(), written);
                let normalize = |call| flavor.normalize_call(call);
                turn.tool(emit, &call, None, normalize, |_| None, &mut None);
            }
        });
    }
}
