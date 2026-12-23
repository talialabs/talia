//! Claude's transcript files, read and copied as the Agent SDK 0.3.321 does:
//! `getSessionMessages`, `getSubagentMessages` and `forkSession`. None of
//! them starts the CLI. `docs/upstream/26-claude-transcript-files.md`
//! describes the files; the names in comments here are the minified ones of
//! the SDK bundle.
//!
//! The SDK reads `process.env`; [`Transcripts`] is given the environment the
//! session runs in, so upstream's history worker has no counterpart here.
//!
//! Not ported: the session-store paths (upstream has none) and Windows path
//! forms.

mod chain;
mod fork;
mod load;
mod locate;
mod rewind;
mod state;
mod view;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Map, Value};
use talia_prims::Clock;

pub use fork::{ForkError, ForkOptions};
pub use state::TranscriptState;

use crate::ids::Ids;
use crate::options::Env;

/// One line of a transcript.
type Entry = Map<String, Value>;

/// The transcripts of one Claude home.
#[derive(Clone)]
pub struct Transcripts {
    env: Arc<Env>,
    home: PathBuf,
}

/// Runs file work off the async workers. A panic in it is passed on.
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    match tokio::task::spawn_blocking(work).await {
        Ok(value) => value,
        // Nothing aborts the task, so this is a panic.
        Err(error) => std::panic::resume_unwind(error.into_panic()),
    }
}

impl Transcripts {
    /// `env` is the environment Claude runs in: `CLAUDE_CONFIG_DIR`,
    /// `CLAUDE_CODE_PROJECT_DIR_NAME`,
    /// `CLAUDE_CODE_DISABLE_PRECOMPACT_SKIP`, `HOME`, and `PATH` for `git`.
    pub fn new(env: Env) -> Self {
        let home = env
            .get(std::ffi::OsStr::new("HOME"))
            .map(PathBuf::from)
            .or_else(std::env::home_dir)
            .unwrap_or_default();
        Self {
            env: Arc::new(env),
            home,
        }
    }

    /// `getSessionMessages(sessionId, {dir})`: the conversation as a resume
    /// would see it, oldest first. Each message has `type`, `uuid`,
    /// `session_id`, `message`, `parent_tool_use_id`, `parent_agent_id`,
    /// `timestamp` and the SDK's optional flags. Empty when there is no
    /// transcript, or it cannot be read.
    pub async fn session_messages(&self, session_id: &str, dir: Option<&Path>) -> Vec<Value> {
        if !locate::is_uuid(session_id) {
            return Vec::new();
        }
        let Some(found) = self.find_session(session_id, dir).await else {
            return Vec::new();
        };
        let env = Arc::clone(&self.env);
        blocking(move || {
            let Some(bytes) = load::read_for_load(&found.file, found.size, &env) else {
                return Vec::new();
            };
            view::session_messages(&load::parse(&bytes))
        })
        .await
    }

    /// `getSubagentMessages(sessionId, agentId, {dir, limit})`. A `limit` of
    /// zero is none.
    pub async fn subagent_messages(
        &self,
        session_id: &str,
        agent_id: &str,
        dir: Option<&Path>,
        limit: Option<usize>,
    ) -> Vec<Value> {
        if !locate::is_uuid(session_id) || agent_id.is_empty() {
            return Vec::new();
        }
        let Some(found) = self.find_session(session_id, dir).await else {
            return Vec::new();
        };
        let agent_id = agent_id.to_owned();
        blocking(move || {
            let mut messages = view::subagent_messages(&found.file, &agent_id);
            if let Some(limit) = limit.filter(|limit| *limit > 0) {
                messages.truncate(limit);
            }
            messages
        })
        .await
    }

    /// `forkSession(sessionId, {dir, upToMessageId, title})`: writes a copy of
    /// the session beside it and returns the copy's session id.
    pub async fn fork_session(
        &self,
        session_id: &str,
        options: ForkOptions,
        ids: Arc<dyn Ids>,
        clock: Arc<dyn Clock>,
    ) -> Result<String, ForkError> {
        fork::fork_session(self, session_id, options, ids, clock).await
    }

    /// Upstream's `claudeTranscriptState`: whether Claude may still resume the
    /// session. `resumeThread` fails on `Empty` and `Missing`. `cwd` is the
    /// session's, against which a relative `CLAUDE_CONFIG_DIR` is read.
    pub async fn state(&self, session_id: &str, cwd: &Path) -> std::io::Result<TranscriptState> {
        let projects = state::projects_dir(&self.env, &self.home, cwd);
        let file = format!("{session_id}.jsonl");
        blocking(move || state::state(&projects, &file)).await
    }

    /// Where the transcript of a session is, the one written last if there are
    /// several (`locateClaudeTranscript`). `cwd` as in [`Self::state`].
    pub async fn locate(&self, session_id: &str, cwd: &Path) -> Option<PathBuf> {
        let projects = state::projects_dir(&self.env, &self.home, cwd);
        let file = format!("{session_id}.jsonl");
        blocking(move || state::newest(&projects, &file)).await
    }

    /// Upstream's `resolveCopiedCursor`: the entry of this session that is
    /// `cursor`, or that a fork copied from it, also through several forks.
    pub async fn copied_cursor(
        &self,
        session_id: &str,
        cwd: &Path,
        cursor: &str,
    ) -> Option<String> {
        let projects = state::projects_dir(&self.env, &self.home, cwd);
        let (session, cursor) = (session_id.to_owned(), cursor.to_owned());
        blocking(move || rewind::copied_cursor(&projects, &session, &cursor, &mut Vec::new())).await
    }

    /// Upstream's `undoRemovedAutoMemoryWrites`: Claude's memory files outlive a
    /// session, so what the turns after `cursor` (all, without one) wrote there
    /// is undone, unless somebody changed the file since. `head` is the last
    /// entry of the conversation if it is not the last one of the transcript.
    pub async fn undo_memory_writes(
        &self,
        session_id: &str,
        cwd: &Path,
        head: Option<&str>,
        cursor: Option<&str>,
    ) -> std::io::Result<()> {
        let projects = state::projects_dir(&self.env, &self.home, cwd);
        let session = session_id.to_owned();
        let (head, cursor) = (head.map(str::to_owned), cursor.map(str::to_owned));
        blocking(move || {
            rewind::undo_memory_writes(&projects, &session, head.as_deref(), cursor.as_deref())
        })
        .await
    }
}
