//! A project action that was run: a terminal of the server's, opened in the thread's folder, the
//! command typed into it, and what it prints (`runProjectScript`).

use std::sync::Arc;

use serde::Deserialize;
use serde_json::value::RawValue;
use serde_json::{Value, json};

use super::{Ended, Link};
use crate::output::{Detail, Frame, Tail};
use crate::rpc::RequestId;

/// The action that runs or ran, and what its terminal shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunView {
    pub thread: String,
    pub terminal: String,
    pub name: String,
    pub detail: Arc<Detail>,
    /// The [`Script::tag`], once the server has taken the command.
    pub typed: Option<u64>,
}

/// What it takes to run one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Script {
    pub thread: String,
    /// The id of the terminal it runs in.
    pub terminal: String,
    /// It is one of the thread's that is idle, not a new one: it keeps its size.
    pub reused: bool,
    pub name: String,
    pub command: String,
    /// The folder it runs in: the thread's.
    pub cwd: String,
    /// The project's folder, and the worktree's where the thread has one.
    pub root: String,
    pub worktree: bool,
    /// The server ends it when the thread settles.
    pub stop_on_settle: bool,
    /// Who asked for this run can know it again by this.
    pub tag: u64,
}

pub(super) struct Run {
    script: Script,
    pub(super) terminal: String,
    /// The attach stream of the open socket.
    pub(super) request: Option<RequestId>,
    /// The terminal is open: it can be attached to again.
    pub(super) opened: bool,
    tail: Tail,
    pub(super) view: RunView,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum Event {
    Snapshot {
        snapshot: Snapshot,
    },
    Restarted {
        snapshot: Snapshot,
    },
    Output {
        data: String,
    },
    Exited {},
    Closed {},
    Error {
        message: String,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
struct Snapshot {
    history: String,
}

impl Run {
    pub(super) fn new(script: Script) -> Self {
        let view = RunView {
            thread: script.thread.clone(),
            terminal: script.terminal.clone(),
            name: script.name.clone(),
            detail: Arc::new(Detail::loading()),
            typed: None,
        };
        Self {
            terminal: script.terminal.clone(),
            script,
            request: None,
            opened: false,
            tail: Tail::default(),
            view,
        }
    }

    /// `terminal.open`, with the variables the web app gives an action.
    pub(super) fn open(&self) -> Value {
        let script = &self.script;
        let mut env = json!({"T3CODE_PROJECT_ROOT": script.root});
        if script.worktree {
            env["T3CODE_WORKTREE_PATH"] = script.cwd.as_str().into();
        }
        let mut payload = json!({
            "threadId": script.thread, "terminalId": self.terminal, "cwd": script.cwd,
            "worktreePath": script.worktree.then_some(&script.cwd),
            "env": env, "stopOnSettle": script.stop_on_settle,
        });
        if !script.reused {
            payload["cols"] = 120.into();
            payload["rows"] = 30.into();
        }
        payload
    }

    /// The command as it is typed, kept out of the shell's history (`projectScriptTerminalInput`).
    pub(super) fn input(&self) -> Value {
        let command = self
            .script
            .command
            .replace("\r\n", "\r")
            .replace('\n', "\r");
        json!({
            "threadId": self.script.thread, "terminalId": self.terminal,
            "data": format!(" {command}\r"),
        })
    }

    pub(super) fn typed(&mut self) {
        self.view.typed = Some(self.script.tag);
    }

    pub(super) async fn attach(&mut self, link: &mut Link) -> Result<(), Ended> {
        if !self.opened || self.request.is_some() {
            return Ok(());
        }
        let payload = json!({"threadId": self.script.thread, "terminalId": self.terminal});
        self.request = Some(link.request("terminal.attach", &payload).await?);
        Ok(())
    }

    fn show(&mut self, kind: &str, text: &str, running: bool) {
        let frame = Frame {
            kind: kind.to_owned(),
            text: text.to_owned(),
            truncated: false,
            running,
        };
        self.view.detail = Arc::new(self.tail.apply(&frame));
    }

    pub(super) fn events(&mut self, values: &[Box<RawValue>]) {
        for value in values {
            match serde_json::from_str::<Event>(value.get()) {
                Ok(Event::Snapshot { snapshot } | Event::Restarted { snapshot }) => {
                    self.show("replace", &snapshot.history, true);
                }
                Ok(Event::Output { data }) => self.show("append", &data, true),
                Ok(Event::Exited {} | Event::Closed {}) => self.show("append", "", false),
                Ok(Event::Error { message }) => self.failed(&message),
                Ok(Event::Other) | Err(_) => {}
            }
        }
    }

    pub(super) fn failed(&mut self, reason: &str) {
        self.show("append", &format!("\r\n{reason}\r\n"), false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run() -> Run {
        Run::new(Script {
            thread: "t".to_owned(),
            terminal: "term-1".to_owned(),
            reused: false,
            name: "Test".to_owned(),
            command: "cargo test\necho done".to_owned(),
            cwd: "/repo/wt".to_owned(),
            root: "/repo".to_owned(),
            worktree: true,
            stop_on_settle: true,
            tag: 1,
        })
    }

    #[test]
    fn the_command_is_typed_as_the_web_app_types_it() {
        assert_eq!(run().input()["data"], " cargo test\recho done\r");
        let open = run().open();
        assert_eq!(open["env"]["T3CODE_PROJECT_ROOT"], "/repo");
        assert_eq!(open["env"]["T3CODE_WORKTREE_PATH"], "/repo/wt");
        assert_eq!(open["stopOnSettle"], true);
        assert_eq!((&open["cols"], &open["rows"]), (&json!(120), &json!(30)));
    }

    #[test]
    fn a_terminal_that_is_used_again_keeps_its_size() {
        let mut again = run();
        again.script.reused = true;
        let open = again.open();
        assert!(open.get("cols").is_none() && open.get("rows").is_none());
    }

    #[test]
    fn the_events_of_the_terminal_build_what_it_shows() {
        let mut run = run();
        let value = |text: &str| RawValue::from_string(text.to_owned()).unwrap();
        run.events(&[
            value(r#"{"type":"snapshot","snapshot":{"history":"$ \r\n"}}"#),
            value(r#"{"type":"activity","hasRunningSubprocess":true}"#),
            value(r#"{"type":"output","data":"ok\r\n"}"#),
        ]);
        assert_eq!(run.view.detail.output.text, "$ \nok\n");
        assert!(run.view.detail.running);
        run.events(&[value(r#"{"type":"exited","exitCode":0,"exitSignal":null}"#)]);
        assert!(!run.view.detail.running);
    }
}
