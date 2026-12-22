//! The files the event translation asks about.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::Value;
use talia_claude_events::{ListedTask, Lookup, TranscriptCursor, TranscriptRead};
use talia_prims::js;

use crate::settings::{Instance, var};
use crate::{launch, workflow_files};

/// For one session. Upstream passes the turn's folder and thread along; here
/// the session sets the folder and the name of the thread's task list when a turn
/// starts.
pub struct Files {
    instance: Arc<Instance>,
    turn: Mutex<(String, Option<String>)>,
}

impl Files {
    pub fn new(instance: Arc<Instance>, list: &str) -> Self {
        Self {
            instance,
            turn: Mutex::new((list.to_owned(), None)),
        }
    }

    pub fn set_turn(&self, list: &str, cwd: Option<&str>) {
        *self.turn.lock().unwrap_or_else(PoisonError::into_inner) =
            (list.to_owned(), cwd.map(str::to_owned));
    }
}

/// `claudeTaskListDirectory`.
pub fn task_list_directory(instance: &Instance, cwd: Option<&str>, list: &str) -> PathBuf {
    let name: String = list
        .chars()
        .flat_map(|ch| {
            let plain = ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-');
            let ch = if plain { ch } else { '-' };
            std::iter::repeat_n(ch, if plain { 1 } else { ch.len_utf16() })
        })
        .collect();
    instance.config_dir_in(cwd).join("tasks").join(name)
}

/// `CLAUDE_CODE_TASK_LIST_ID`, where the instance sets one.
pub fn task_list_id(instance: &Instance) -> Option<&str> {
    var(&instance.env, "CLAUDE_CODE_TASK_LIST_ID")
        .map(js::trim)
        .filter(|id| !id.is_empty())
}

/// `adoptClaudeSessionTaskList`: sessions of before the variable was set keep
/// their tasks under the session's id. The first of `sources` that is there is
/// copied to `list`. Failing costs only the old list.
pub fn adopt_task_list(instance: &Instance, cwd: Option<&str>, list: &str, sources: &[&str]) {
    if task_list_id(instance).is_some() {
        return;
    }
    let target = task_list_directory(instance, cwd, list);
    if target.exists() {
        return;
    }
    let mut sources = sources
        .iter()
        .map(|name| task_list_directory(instance, cwd, name));
    let Some(source) = sources.find(|source| source.exists()) else {
        return;
    };
    if let Err(error) = copy(&source, &target, &mut HashSet::new()) {
        tracing::debug!(%error, "Could not copy Claude's task list");
    }
}

fn copy(from: &PathBuf, to: &PathBuf, seen: &mut HashSet<PathBuf>) -> std::io::Result<()> {
    if !from.is_dir() {
        return std::fs::copy(from, to).map(drop);
    }
    if !seen.insert(from.canonicalize()?) {
        return Ok(());
    }
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        copy(&entry.path(), &to.join(entry.file_name()), seen)?;
    }
    Ok(())
}

impl Lookup for Files {
    fn custom_api_host(&self, cwd: Option<&str>) -> Option<String> {
        let base = self
            .instance
            .own_settings_env(cwd, "ANTHROPIC_BASE_URL")
            .or_else(|| var(&self.instance.env, "ANTHROPIC_BASE_URL").map(str::to_owned))?;
        let url = url::Url::parse(js::trim(&base)).ok()?;
        let host = url.host_str().filter(|host| !host.is_empty())?;
        (matches!(url.scheme(), "http" | "https") && host != "api.anthropic.com")
            .then(|| host.to_owned())
    }

    fn signed_out_message(&self) -> Option<String> {
        let quoted = |text: &str| talia_json::stringify(&Value::from(text));
        let configuration = match var(&self.instance.env, "CLAUDE_CONFIG_DIR") {
            Some(dir) => {
                let turn = self.turn.lock().unwrap_or_else(PoisonError::into_inner);
                let cwd = launch::resolve(None, turn.1.as_deref().unwrap_or("."));
                format!(
                    " from {}, with CLAUDE_CONFIG_DIR set to {}",
                    quoted(&cwd.display().to_string()),
                    quoted(dir)
                )
            }
            None => String::new(),
        };
        Some(format!(
            "Claude could not authenticate. Sign in to Claude Code in this provider's settings, or run `claude auth login` on this environment's machine{configuration}, then start a new thread. For API-key authentication, check this instance's configured credentials."
        ))
    }

    fn auto_mode_disabled_by(&self, cwd: Option<&str>) -> Option<String> {
        self.instance.availability(cwd)?.auto_disabled_by
    }

    /// `readClaudeTaskList`.
    fn subagent_transcripts(
        &self,
        cwd: Option<&str>,
        native_thread_id: &str,
        agent: &str,
    ) -> Option<String> {
        let root = self.instance.config_dir_in(cwd).join("projects");
        let found = workflow_files::find_subagent_transcripts(&root, native_thread_id, agent);
        found.map(|folder| folder.to_string_lossy().into_owned())
    }

    fn agent_launch_call(&self, cwd: Option<&str>, folder: &str, agent: &str) -> Option<String> {
        let root = self.instance.config_dir_in(cwd).join("projects");
        workflow_files::read_agent_launch_call(folder, agent, &root)
    }

    fn agent_transcript(
        &self,
        cwd: Option<&str>,
        folder: &str,
        agent: &str,
        from: TranscriptCursor,
    ) -> Option<TranscriptRead> {
        let root = self.instance.config_dir_in(cwd).join("projects");
        let read = workflow_files::read_agent_transcript(folder, agent, from, &root);
        read.inspect_err(|refused| {
            tracing::debug!(
                reason = ?refused.reason,
                path = %refused.path,
                "Could not read an agent's transcript"
            );
        })
        .ok()
    }

    fn task_list(&self, cwd: Option<&str>, _native_thread_id: &str) -> Option<Vec<ListedTask>> {
        let own = {
            let turn = self.turn.lock().unwrap_or_else(PoisonError::into_inner);
            turn.0.clone()
        };
        let list = task_list_id(&self.instance).unwrap_or(&own);
        let directory = task_list_directory(&self.instance, cwd, list);
        let mut files: Vec<(f64, PathBuf)> = std::fs::read_dir(directory)
            .ok()?
            .filter_map(|entry| {
                let path = entry.ok()?.path();
                let stem = path.file_name()?.to_str()?.strip_suffix(".json")?;
                let digits = !stem.is_empty() && stem.bytes().all(|byte| byte.is_ascii_digit());
                digits.then(|| Some((stem.parse().ok()?, path.clone())))?
            })
            .collect();
        files.sort_by(|left, right| left.0.total_cmp(&right.0));
        let mut tasks: Vec<ListedTask> = Vec::new();
        for (_, path) in files {
            let Some(task) = std::fs::read(path).ok().and_then(|text| listed(&text)) else {
                continue;
            };
            // A map upstream: a repeated id replaces the one before it.
            match tasks.iter_mut().find(|known| known.id == task.id) {
                Some(known) => *known = task,
                None => tasks.push(task),
            }
        }
        Some(tasks)
    }
}

fn listed(json: &[u8]) -> Option<ListedTask> {
    let task: Value = serde_json::from_slice(json).ok()?;
    let text = |key: &str| {
        let text = js::trim(task.get(key)?.as_str()?);
        (!text.is_empty()).then(|| text.to_owned())
    };
    let status = match task.get("status")?.as_str()? {
        "in_progress" => "running",
        status @ ("pending" | "completed") => status,
        _ => return None,
    };
    let internal = match task.get("metadata") {
        None => None,
        Some(Value::Object(metadata)) => metadata.get("_internal"),
        Some(_) => return None,
    };
    let hidden = internal.is_some_and(|internal| match internal {
        Value::Null | Value::Bool(false) => false,
        Value::String(text) => !text.is_empty(),
        Value::Number(number) => number.as_f64() != Some(0.0),
        _ => true,
    });
    (!hidden).then_some(ListedTask {
        id: text("id")?,
        text: text("subject")?,
        status: status.to_owned(),
    })
}
