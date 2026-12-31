//! Agent steps in a linked environment: starting, seeing out and stopping a
//! turn there with that environment's own T3 tools. Upstream:
//! `WorkflowAgentLinks.ts`.
//!
//! SECURITY: everything an agent step does on another machine is in this file.
//! It calls `t3_project_list`, `t3_project_create`, `t3_thread_launch`,
//! `t3_thread_send`, `t3_thread_wait`, `t3_thread_read` and
//! `t3_thread_interrupt` there, over the user's link and no other way.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value, json};
use talia_contracts::{ProviderInteractionMode, RuntimeMode};
use talia_kernel::{AgentToolFailure, Env, LinkedCall, LinkedEnvironments};

use crate::turns::is_project_path;

/// T3 Connect drops a request that is idle for about 100 s, and
/// `t3_thread_wait` takes 45 s at most.
const WAIT_PIECE_MS: i64 = 45_000;
/// Another machine asleep or a dropped route is worth a few more tries.
const RETRIES: [u64; 5] = [2, 4, 8, 16, 32];
/// A wait that answered for a turn that has not ended is not asked again at
/// once.
const NOT_OVER: Duration = Duration::from_secs(5);

/// The link is gone or the thread is: asking again cannot help.
fn is_final(error: &AgentToolFailure) -> bool {
    matches!(
        error.code,
        "capability_denied" | "thread_not_found" | "run_not_found" | "invalid_request"
    )
}

/// Whether a stop that fails is asked again at once, with the waits of
/// [`RETRIES`].
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tries {
    Once,
    Again,
}

/// A turn that was not stopped. With `is_final`, asking again cannot help.
#[derive(Debug)]
pub(crate) struct Unstopped {
    pub(crate) reason: String,
    pub(crate) is_final: bool,
}

/// A turn whose result could not be read.
#[derive(Debug)]
pub(crate) struct Unread {
    pub(crate) reason: String,
    pub(crate) is_final: bool,
    /// The turn was seen at work first, so this goes on from no earlier
    /// failure.
    pub(crate) reached: bool,
}

impl Unread {
    /// What failed on this machine, which asking again does not help.
    pub(crate) fn here(reason: String) -> Self {
        Self {
            reason,
            is_final: true,
            reached: false,
        }
    }
}

/// What an answer that lacks what it is asked for is refused with
/// (`PeerMcpClient`).
const NOT_THIS_VERSION: &str =
    "The linked environment's answer did not match this version. Update both environments.";

/// Whether the answer of `tool` holds what is read from it, so that no blank
/// id is kept and waited on.
fn fits(tool: &str, answer: &Value) -> bool {
    let text = |value: &Value| value.as_str().is_some_and(|text| !text.trim().is_empty());
    let text_or_null = |value: &Value| value.is_null() || text(value);
    let list = |value: &Value, each: &dyn Fn(&Value) -> bool| {
        value.as_array().is_some_and(|all| all.iter().all(each))
    };
    match tool {
        "t3_project_list" => {
            let next = &answer["nextCursor"];
            (next.is_null() || next.is_u64())
                && list(&answer["projects"], &|project| {
                    text(&project["id"]) && project["workspaceRoot"].is_string()
                })
        }
        "t3_project_create" => text(&answer["id"]),
        "t3_thread_send" => text(&answer["threadId"]) && text(&answer["runId"]),
        "t3_thread_launch" => text(&answer["threadId"]) && text_or_null(&answer["runId"]),
        "t3_thread_wait" => {
            answer["timedOut"].is_boolean()
                && text(&answer["status"])
                && text_or_null(&answer["runId"])
        }
        "t3_thread_read" => {
            let runs = &answer["recentRuns"];
            answer["items"].is_array()
                && (runs.is_null()
                    || list(runs, &|run| text(&run["runId"]) && text(&run["status"])))
        }
        "t3_thread_interrupt" => text(&answer["status"]),
        _ => true,
    }
}

/// How a turn there ended.
pub(crate) struct LinkedResult {
    pub(crate) ending: &'static str,
    pub(crate) detail: String,
    pub(crate) reply: String,
    pub(crate) output: Option<Value>,
}

/// `normalizeProjectPathForComparison`.
fn compared(path: &str) -> String {
    let path = path.trim();
    let drive = path.as_bytes().get(1) == Some(&b':');
    let trimmed = if path.starts_with('/') {
        path.trim_end_matches('/')
    } else {
        path.trim_end_matches(['/', '\\'])
    };
    let trimmed = if trimmed.is_empty() { path } else { trimmed };
    if drive || path.starts_with("\\\\") {
        trimmed.replace('/', "\\").to_lowercase()
    } else {
        trimmed.to_owned()
    }
}

fn status_of<'a>(runs: &'a Value, run: &str) -> Option<&'a str> {
    let runs = runs.as_array()?;
    runs.iter().find(|held| held["runId"] == run)?["status"].as_str()
}

fn is_over(status: &str) -> bool {
    matches!(
        status,
        "completed" | "failed" | "interrupted" | "cancelled" | "rolled_back"
    )
}

/// One linked environment.
pub(crate) struct There<'a> {
    pub(crate) links: &'a Arc<dyn LinkedEnvironments>,
    pub(crate) env: &'a Env,
    pub(crate) environment: &'a str,
}

impl There<'_> {
    async fn once(&self, tool: &str, arguments: Value) -> Result<Value, AgentToolFailure> {
        let Value::Object(arguments) = arguments else {
            return Ok(Value::Null);
        };
        // A run acts for whoever owns this environment, not for an agent with
        // modes of its own, so the only ceiling there is the link's access.
        let answer = self
            .links
            .call(LinkedCall {
                environment_id: self.environment.to_owned(),
                tool: tool.to_owned(),
                arguments,
                runtime_mode: RuntimeMode::FullAccess,
                interaction_mode: ProviderInteractionMode::Default,
                sender: None,
                request_namespace: "workflow".to_owned(),
                follower: None,
            })
            .await?;
        if !fits(tool, &answer) {
            return Err(AgentToolFailure {
                code: "orchestration_error",
                message: NOT_THIS_VERSION.to_owned(),
            });
        }
        Ok(answer)
    }

    async fn retried(&self, tool: &str, arguments: Value) -> Result<Value, AgentToolFailure> {
        for delay in RETRIES {
            match self.once(tool, arguments.clone()).await {
                Err(error) if !is_final(&error) => {
                    self.env.clock.sleep(Duration::from_secs(delay)).await;
                }
                done => return done,
            }
        }
        self.once(tool, arguments).await
    }

    fn refused(&self, tool: &str, error: &AgentToolFailure) -> String {
        format!(
            "Environment {} refused {tool}: {}",
            self.environment, error.message
        )
    }

    async fn call(&self, tool: &str, arguments: Value) -> Result<Value, String> {
        let read = self.read(tool, arguments).await;
        read.map_err(|unread| unread.reason)
    }

    /// One call about a turn's result.
    async fn read(&self, tool: &str, arguments: Value) -> Result<Value, Unread> {
        let done = self.retried(tool, arguments).await;
        done.map_err(|error| Unread {
            reason: self.refused(tool, &error),
            is_final: is_final(&error),
            reached: false,
        })
    }

    async fn listed(&self, path: &str) -> Result<Option<String>, String> {
        let target = compared(path);
        let mut cursor = json!(0);
        while !cursor.is_null() {
            let arguments = json!({ "cursor": cursor, "limit": 100 });
            let mut page = self.call("t3_project_list", arguments).await?;
            let found = page["projects"].as_array().and_then(|projects| {
                projects.iter().find(|project| {
                    project["workspaceRoot"]
                        .as_str()
                        .is_some_and(|root| compared(root) == target)
                })
            });
            if let Some(found) = found {
                return Ok(found["id"].as_str().map(str::to_owned));
            }
            cursor = page["nextCursor"].take();
        }
        Ok(None)
    }

    /// The project at a folder there. A machine made for one run has the folder
    /// and no project yet, so a folder that is not one is registered. Two steps
    /// may do that at once; the one that is refused finds the other's.
    async fn project_at(&self, path: &str) -> Result<String, String> {
        if let Some(known) = self.listed(path).await? {
            return Ok(known);
        }
        let windows = path.as_bytes().get(1) == Some(&b':');
        let separators: &[char] = if windows { &['/', '\\'] } else { &['/'] };
        let title = path
            .split(separators)
            .rfind(|part| !part.is_empty())
            .unwrap_or(path);
        let arguments = json!({ "title": title, "workspaceRoot": path });
        match self.call("t3_project_create", arguments).await {
            Ok(created) => Ok(created["id"].as_str().unwrap_or_default().to_owned()),
            Err(error) => self.listed(path).await?.ok_or(error),
        }
    }

    /// Sends `message` to a thread there: its thread and the turn it became.
    pub(crate) async fn send(
        &self,
        thread: &str,
        message: &Value,
        output_schema: &Value,
        request: &str,
    ) -> Result<(String, String), String> {
        let mut arguments = json!({
            "threadId": thread,
            "message": message,
            "mode": "queue",
            "clientRequestId": request,
        });
        if !output_schema.is_null() {
            arguments["outputSchema"] = output_schema.clone();
        }
        let sent = self.call("t3_thread_send", arguments).await?;
        let text = |key: &str| sent[key].as_str().unwrap_or_default().to_owned();
        Ok((text("threadId"), text("runId")))
    }

    /// Starts a thread there for a step with `fields`, in the project it names.
    pub(crate) async fn launch(
        &self,
        fields: &Value,
        origin: Value,
        request: &str,
    ) -> Result<(String, String), String> {
        let named = fields["project"].as_str().unwrap_or_default();
        if named.is_empty() {
            return Err(
                "An agent step needs a `project` to start in, or a `thread` to continue."
                    .to_owned(),
            );
        }
        let project = if is_project_path(named) {
            self.project_at(named).await?
        } else {
            named.to_owned()
        };
        let mut arguments = Map::new();
        arguments.insert("projectId".into(), project.into());
        for (there, here) in [
            ("title", "title"),
            ("modelSelection", "model"),
            ("runtimeMode", "runtimeMode"),
            ("interactionMode", "interactionMode"),
            ("workspaceStrategy", "workspace"),
            ("message", "prompt"),
            ("outputSchema", "outputSchema"),
        ] {
            if !fields[here].is_null() {
                arguments.insert(there.into(), fields[here].clone());
            }
        }
        arguments.insert("clientRequestId".into(), request.into());
        // The thread there says which run it is a step of, and where that lives.
        arguments.insert("workflowRun".into(), origin);
        let launched = self
            .call("t3_thread_launch", Value::Object(arguments))
            .await?;
        let thread = launched["threadId"].as_str().unwrap_or_default().to_owned();
        match launched["runId"].as_str() {
            Some(turn) => Ok((thread, turn.to_owned())),
            None => Err(format!(
                "Thread {thread} in {} started without a turn for its first message.",
                self.environment
            )),
        }
    }

    /// The whole text of the turn's last assistant message.
    async fn reply(&self, thread: &str, turn: &str) -> Result<String, Unread> {
        let mut last: Option<Value> = None;
        let (mut before, mut after): (Option<i64>, Option<i64>) = (None, None);
        loop {
            let mut arguments = json!({ "threadId": thread, "view": "messages", "limit": 100 });
            if let Some(before) = before {
                arguments["beforePosition"] = before.into();
            }
            if let Some(after) = after {
                arguments["afterPosition"] = after.into();
            }
            let read = self.read("t3_thread_read", arguments).await?;
            if let Some(found) = read["items"].as_array().and_then(|items| {
                items
                    .iter()
                    .rfind(|item| item["type"] == "assistant_message" && item["runId"] == turn)
            }) {
                last = Some(found.clone());
            }
            // Backward pages are chronological too, and `hasMore` points to
            // newer items.
            if after.is_none()
                && let Some(earlier) = read["earlierPosition"].as_i64()
            {
                if last.is_some() || before.is_some_and(|before| earlier >= before) {
                    break;
                }
                before = Some(earlier);
                continue;
            }
            let next = read["nextPosition"].as_i64();
            match next {
                Some(next)
                    if before.is_none()
                        && read["hasMore"] == true
                        && next > after.unwrap_or(-1) =>
                {
                    after = Some(next);
                }
                _ => break,
            }
        }
        let Some(last) = last else {
            return Ok(String::new());
        };
        let mut text = last["text"].as_str().unwrap_or_default().to_owned();
        let more = |item: &Value| {
            (item["textTruncated"] == true)
                .then(|| item["nextTextOffset"].as_i64())
                .flatten()
        };
        let mut offset = more(&last);
        while let Some(from) = offset {
            let arguments = json!({
                "threadId": thread,
                "itemId": last["itemId"],
                "textOffset": from,
                "maxCharsPerItem": 50_000,
                "runLimit": 1,
            });
            let rest = self.read("t3_thread_read", arguments).await?;
            let Some(part) = rest["items"].get(0) else {
                break;
            };
            text.push_str(part["text"].as_str().unwrap_or_default());
            offset = more(part);
        }
        Ok(text)
    }

    /// The result a later turn submits, or nothing once the thread has been
    /// quiet for `quiet_ms`.
    async fn owed(&self, thread: &str, turn: &str, quiet_ms: i64) -> Result<Option<Value>, Unread> {
        let mut left = quiet_ms;
        // The newest turn already seen to end without the result, so it does
        // not start the quiet again.
        let mut counted = turn.to_owned();
        loop {
            let piece = left.min(WAIT_PIECE_MS);
            let arguments = json!({
                "threadId": thread,
                "runId": turn,
                "untilOutput": true,
                "timeoutMs": piece,
            });
            let mut waited = self.read("t3_thread_wait", arguments).await?;
            if waited.get("output").is_some() {
                return Ok(Some(waited["output"].take()));
            }
            // An environment that does not know `untilOutput` answers at once.
            if waited["timedOut"] != true {
                return Ok(None);
            }
            left -= piece;
            if left > 0 {
                continue;
            }
            let arguments = json!({ "threadId": thread, "limit": 1, "runLimit": 1 });
            let read = self.read("t3_thread_read", arguments).await?;
            let latest = &read["recentRuns"][0];
            let Some(run) = latest["runId"].as_str().filter(|run| *run != counted) else {
                return Ok(None);
            };
            if latest["status"].as_str().is_some_and(is_over) {
                run.clone_into(&mut counted);
            }
            left = quiet_ms;
        }
    }

    /// Waits until the turn is over. Dropping the future leaves the turn as it
    /// is, so it may be raced against the step's time.
    pub(crate) async fn result(
        &self,
        thread: &str,
        turn: &str,
        quiet_ms: Option<i64>,
    ) -> Result<LinkedResult, Unread> {
        let mut reached = false;
        let ended = self.ended(thread, turn, quiet_ms, &mut reached).await;
        ended.map_err(|unread| Unread { reached, ..unread })
    }

    async fn ended(
        &self,
        thread: &str,
        turn: &str,
        quiet_ms: Option<i64>,
        reached: &mut bool,
    ) -> Result<LinkedResult, Unread> {
        loop {
            let arguments =
                json!({ "threadId": thread, "runId": turn, "timeoutMs": WAIT_PIECE_MS });
            let mut waited = self.read("t3_thread_wait", arguments).await?;
            if waited["timedOut"] == true {
                *reached = true;
                continue;
            }
            // The wait follows restart continuations, so the run it names may
            // be a later one.
            let ran = waited["runId"].as_str().unwrap_or(turn).to_owned();
            // The newest activity carries a turn's error.
            let arguments =
                json!({ "threadId": thread, "view": "activity", "limit": 10, "runLimit": 50 });
            let read = self.read("t3_thread_read", arguments).await?;
            let status = status_of(&read["recentRuns"], &ran)
                .or_else(|| waited["status"].as_str())
                .unwrap_or_default()
                .to_owned();
            if status == "completed" {
                let output = match (waited.get_mut("output").map(Value::take), quiet_ms) {
                    (None, Some(quiet)) => self.owed(thread, &ran, quiet).await?,
                    (output, _) => output,
                };
                return Ok(LinkedResult {
                    ending: "completed",
                    detail: String::new(),
                    reply: self.reply(thread, &ran).await?,
                    output,
                });
            }
            if is_over(&status) {
                let error = read["items"].as_array().and_then(|items| {
                    items
                        .iter()
                        .rfind(|item| item["type"] == "error" && item["runId"] == ran.as_str())?
                        ["text"]
                        .as_str()
                });
                return Ok(LinkedResult {
                    ending: if status == "failed" {
                        "failed"
                    } else {
                        "stopped"
                    },
                    detail: match error.filter(|error| !error.is_empty()) {
                        Some(error) => format!("{status}: {error}"),
                        None => status,
                    },
                    reply: String::new(),
                    output: None,
                });
            }
            *reached = true;
            self.env.clock.sleep(NOT_OVER).await;
        }
    }

    /// Stops the turn there: `false` when it had ended. With [`Tries::Again`],
    /// a failure is tried again only when asking again can help.
    pub(crate) async fn interrupt(
        &self,
        thread: &str,
        turn: &str,
        tries: Tries,
    ) -> Result<bool, Unstopped> {
        let tool = "t3_thread_interrupt";
        let mut arguments =
            json!({ "threadId": thread, "reason": "Its workflow run was cancelled" });
        if !turn.is_empty() {
            arguments["runId"] = turn.into();
        }
        let stopped = match tries {
            Tries::Once => self.once(tool, arguments).await,
            Tries::Again => self.retried(tool, arguments).await,
        };
        match stopped {
            Ok(stopped) => Ok(stopped["status"] == "interrupt_requested"),
            Err(error) if matches!(error.code, "thread_not_found" | "run_not_found") => Ok(false),
            Err(error) => Err(Unstopped {
                reason: self.refused(tool, &error),
                is_final: is_final(&error),
            }),
        }
    }
}
