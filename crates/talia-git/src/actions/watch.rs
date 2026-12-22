//! Hearing what a running git says and which hooks it runs
//! (`createTrace2Monitor` and the line callbacks of `executeGit`).
//!
//! Git writes a hook's start to its trace before it runs it, and its end after.
//! So a line that arrives belongs after every start already written, while an
//! end is taken only once the pipes have been drained.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::Value;

use crate::core::{Exec, Ran};
use crate::driver::GitDriver;
use crate::error::{Error, GitCommandError, Result};
use crate::process::OutputStream;

/// How often the trace is read while git is quiet.
const POLL: Duration = Duration::from_millis(20);
const LONGEST_LINE: usize = 64 * 1024;

/// What a command tells while it runs.
#[derive(Clone, Copy, Debug)]
pub enum GitProgress<'a> {
    /// A line git or one of its hooks printed, empty lines left out.
    Line {
        stream: OutputStream,
        text: &'a str,
    },
    HookStarted(&'a str),
    HookFinished {
        name: &'a str,
        exit_code: Option<i64>,
        duration_ms: i64,
        /// Run by a git that a hook had started.
        nested: bool,
    },
}

pub type ProgressSink<'a> = &'a mut (dyn FnMut(GitProgress<'_>) + Send);

struct Hook {
    name: String,
    started: i64,
    session: Option<String>,
    nested: bool,
}

/// Splits one stream at `\r` and `\n`.
#[derive(Default)]
struct Splitter {
    pending: Vec<u8>,
    overflowed: bool,
}

impl Splitter {
    fn push(&mut self, chunk: &[u8], mut line: impl FnMut(&str)) {
        for &byte in chunk {
            if byte == b'\r' || byte == b'\n' {
                self.finish(&mut line);
            } else if !self.overflowed {
                self.pending.push(byte);
                if self.pending.len() > LONGEST_LINE {
                    self.pending.clear();
                    self.overflowed = true;
                }
            }
        }
    }

    fn finish(&mut self, mut line: impl FnMut(&str)) {
        if !self.pending.is_empty() {
            line(&String::from_utf8_lossy(&self.pending));
            self.pending.clear();
        }
        self.overflowed = false;
    }
}

struct Watched<'a> {
    sink: ProgressSink<'a>,
    trace: File,
    /// Bytes of the trace's last, unfinished line.
    partial: Vec<u8>,
    events: VecDeque<Value>,
    running: HashMap<String, Hook>,
    sessions: HashSet<String>,
    lines: [Splitter; 2],
}

/// A nested git shares the trace file but counts its children from zero.
fn child_key(record: &Value) -> Option<String> {
    let id = match &record["child_id"] {
        Value::Number(id) => Some(id.to_string()),
        Value::String(id) => Some(id.clone()),
        _ => None,
    };
    match id {
        Some(id) => Some(match record["sid"].as_str() {
            Some(session) => format!("{session}\n{id}"),
            None => id,
        }),
        None => record["hook_name"]
            .as_str()
            .map(talia_prims::js::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned),
    }
}

fn starts_a_hook(record: &Value) -> bool {
    record["event"] == "child_start" && record["child_class"] == "hook"
}

impl Watched<'_> {
    fn read_trace(&mut self) {
        if self.trace.read_to_end(&mut self.partial).is_err() {
            return;
        }
        while let Some(end) = self.partial.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.partial.drain(..=end).collect();
            if let Ok(record @ Value::Object(_)) = serde_json::from_slice(&line) {
                self.events.push_back(record);
            }
        }
    }

    /// Up to the last start of a hook, so that no end overtakes output.
    fn take_starts(&mut self, now: i64) {
        self.read_trace();
        let count = self
            .events
            .iter()
            .rposition(starts_a_hook)
            .map_or(0, |last| last + 1);
        for _ in 0..count {
            if let Some(record) = self.events.pop_front() {
                self.take(&record, now);
            }
        }
    }

    fn take_all(&mut self, now: i64) {
        self.read_trace();
        while let Some(record) = self.events.pop_front() {
            self.take(&record, now);
        }
    }

    fn take(&mut self, record: &Value, now: i64) {
        let session = record["sid"].as_str();
        if let Some(session) = session {
            self.sessions.insert(session.to_owned());
        }
        let Some(key) = child_key(record) else {
            return;
        };
        let named = record["hook_name"].as_str().map(talia_prims::js::trim);
        if record["event"] == "child_start" {
            let Some(name) = named.filter(|name| !name.is_empty()) else {
                return;
            };
            if record["child_class"] != "hook" {
                return;
            }
            // Nested when its session descends from one already seen, or when
            // another session's hook is still running.
            let nested = session.is_some_and(|session| {
                self.sessions.iter().any(|seen| {
                    session
                        .strip_prefix(seen.as_str())
                        .is_some_and(|rest| rest.starts_with('/'))
                })
            }) || self
                .running
                .values()
                .any(|hook| hook.session.as_deref() != session);
            (self.sink)(GitProgress::HookStarted(name));
            self.running.insert(
                key,
                Hook {
                    name: name.to_owned(),
                    started: now,
                    session: session.map(str::to_owned),
                    nested,
                },
            );
        } else if record["event"] == "child_exit"
            && let Some(hook) = self.running.remove(&key)
        {
            (self.sink)(GitProgress::HookFinished {
                name: &hook.name,
                exit_code: record["code"].as_i64(),
                duration_ms: (now - hook.started).max(0),
                nested: hook.nested,
            });
        }
    }

    fn output(&mut self, stream: OutputStream, chunk: &[u8], now: i64) {
        self.take_starts(now);
        let sink = &mut self.sink;
        let splitter = &mut self.lines[usize::from(stream == OutputStream::Stderr)];
        splitter.push(chunk, |text| sink(GitProgress::Line { stream, text }));
    }

    fn finish(&mut self, now: i64) {
        self.take_starts(now);
        for (splitter, stream) in self
            .lines
            .iter_mut()
            .zip([OutputStream::Stdout, OutputStream::Stderr])
        {
            let sink = &mut self.sink;
            splitter.finish(|text| sink(GitProgress::Line { stream, text }));
        }
        self.take_all(now);
    }
}

impl GitDriver {
    /// Runs `exec`, telling `sink` its lines and hooks.
    pub(super) async fn run_watched(&self, exec: Exec<'_>, sink: ProgressSink<'_>) -> Result<Ran> {
        let (operation, cwd) = (exec.operation, exec.cwd);
        let untraced = |error: std::io::Error| -> Error {
            GitCommandError {
                cause: Some(Box::new(("PlatformError", error.to_string()))),
                ..GitCommandError::new(operation, "git", cwd, "Failed to create Git trace monitor.")
            }
            .into()
        };
        let folder = self
            .scratch_in(&self.temp_folder(), "git-trace2")
            .map_err(untraced)?;
        let path = folder.path().join("events.json");
        std::fs::write(&path, b"").map_err(untraced)?;
        let watched = Mutex::new(Watched {
            sink,
            trace: File::open(&path).map_err(untraced)?,
            partial: Vec::new(),
            events: VecDeque::new(),
            running: HashMap::new(),
            sessions: HashSet::new(),
            lines: Default::default(),
        });
        let ran = self.run_traced(exec, &path, &watched).await;
        lock(&watched).finish(self.clock.now_millis());
        ran
    }

    async fn run_traced(
        &self,
        exec: Exec<'_>,
        trace: &Path,
        watched: &Mutex<Watched<'_>>,
    ) -> Result<Ran> {
        let clock = self.clock.as_ref();
        let mut stdout = |chunk: &[u8]| {
            lock(watched).output(OutputStream::Stdout, chunk, clock.now_millis());
        };
        let mut stderr = |chunk: &[u8]| {
            lock(watched).output(OutputStream::Stderr, chunk, clock.now_millis());
        };
        let exec = exec.var("GIT_TRACE2_EVENT", trace);
        let run = self.run_git(exec.hearing(&mut stdout, &mut stderr));
        tokio::pin!(run);
        loop {
            tokio::select! {
                // Output that is ready goes first, ahead of the ends it precedes.
                biased;
                ran = &mut run => return ran,
                () = clock.sleep(POLL) => lock(watched).take_all(clock.now_millis()),
            }
        }
    }
}

fn lock<'a, 'b>(watched: &'b Mutex<Watched<'a>>) -> MutexGuard<'b, Watched<'a>> {
    watched.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::{Splitter, child_key};

    #[test]
    fn splits_lines_across_chunks() {
        let mut splitter = Splitter::default();
        let mut lines = Vec::new();
        for chunk in ["a\r\nb", "c\rd\n\n", "e"] {
            splitter.push(chunk.as_bytes(), |line| lines.push(line.to_owned()));
        }
        splitter.finish(|line| lines.push(line.to_owned()));
        assert_eq!(lines, ["a", "bc", "d", "e"]);
    }

    #[test]
    fn keys_a_child_by_its_session() {
        let record = serde_json::json!({ "child_id": 0, "sid": "a/b" });
        assert_eq!(child_key(&record).as_deref(), Some("a/b\n0"));
    }
}
