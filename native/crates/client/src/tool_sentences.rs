//! The web app's sentences for calls of the server's own tools: "Scheduled a task" instead of the
//! tool's name, and what several such calls say in one line (`resolveWorkEntryToolPresentation`,
//! `summarizeT3ToolCalls`). The sentences are `tool_sentences.json`, which
//! `tests/upstream/tool_sentences.mjs` asks of the web app's own code; here is only which of them a
//! call gets.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::thread_pulls::url;

/// How far a call got, as the sentences tell the states apart (`t3ToolStatusKey`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    InProgress,
    Completed,
    Failed,
    Declined,
    Stopped,
    Other,
}

impl State {
    /// `projectedWorkEntryStatus`: of the status an item has on the wire.
    fn of(status: &str, declined: bool) -> Self {
        match status {
            "pending" | "running" | "waiting" => Self::InProgress,
            "completed" => Self::Completed,
            "failed" => Self::Failed,
            "cancelled" | "interrupted" if declined => Self::Declined,
            "cancelled" | "interrupted" => Self::Stopped,
            _ => Self::Other,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::InProgress => "inProgress",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Declined => "declined",
            Self::Stopped => "stopped",
            Self::Other => "other",
        }
    }
}

/// What stands before a call's row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub enum Icon {
    /// The server's own mark.
    #[serde(rename = "t3-code")]
    Own,
    #[serde(rename = "browser")]
    Browser,
    #[serde(rename = "device")]
    Device,
    #[serde(rename = "pull-request")]
    PullRequest,
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
struct Def {
    action: String,
    icon: Icon,
    row: HashMap<String, String>,
    #[serde(default)]
    numbered: HashMap<String, String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Table {
    aliases: Vec<String>,
    tools: HashMap<String, Def>,
    action_tools: HashMap<String, HashMap<String, String>>,
    priority: HashMap<String, u8>,
    groups: HashMap<String, HashMap<String, String>>,
    forges: HashMap<String, String>,
}

/// A sentence as a person sees it: the server is talia here. Only the sentences of the table are
/// renamed, never what a call brought.
fn renamed(words: &mut String) {
    *words = words.replace("T3 Code", "talia").replace("T3", "talia");
}

static TABLE: LazyLock<Table> = LazyLock::new(|| {
    let table = serde_json::from_str::<Table>(include_str!("tool_sentences.json"));
    // It is part of the program, and a test reads it.
    let mut table = table.unwrap_or_else(|why| unreachable!("tool_sentences.json: {why}"));
    for tool in table.tools.values_mut() {
        tool.row.values_mut().for_each(renamed);
        tool.numbered.values_mut().for_each(renamed);
    }
    for group in table.groups.values_mut() {
        group.values_mut().for_each(renamed);
    }
    table
});

fn pattern(pattern: &str) -> Regex {
    Regex::new(pattern).unwrap_or_else(|why| unreachable!("{why}"))
}

static COMPLETED: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)\s+(?:complete|completed)\s*$"));
static MCP: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)^mcp__(.+?)__(.+)$"));
static NAMESPACE: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"(?i)^(?:t3[-_]code[-_]direct|t3-code|t3_code|t3code)(?:[.:/]|\s*·\s*)(.+)$")
});
static PREFIXED: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?i)^(?:mcp[-_]{1,2})?t3[-_ ]?code(?:__|[-_.:/ ])(.+)$"));

/// The tool of the server a name means, however the agent spells it (`resolveT3McpToolName`).
pub(crate) fn tool_named(value: &str) -> Option<&'static str> {
    let known = |name: &str| {
        // The table holds two more sentences under names of its own.
        let found = TABLE
            .tools
            .get_key_value(name)
            .filter(|_| !name.contains('?'));
        found.map(|(name, _)| name.as_str())
    };
    let label = COMPLETED.replace(value, "");
    let label = label.trim();
    if let Some(found) = MCP.captures(label) {
        let (_, [server, tool]) = found.extract();
        let server = server.to_lowercase();
        return known(tool).filter(|_| TABLE.aliases.contains(&server));
    }
    if let Some(found) = NAMESPACE.captures(label) {
        let (_, [tool]) = found.extract();
        return known(tool);
    }
    let candidate = match PREFIXED.captures(label) {
        Some(found) => found.extract::<1>().1[0],
        None => label,
    };
    if let Some(tool) = known(candidate) {
        return Some(tool);
    }
    // OpenCode's thread prefixes can hold underscores: the longest known name the label ends with.
    let start = label.get(..8)?;
    if !start.eq_ignore_ascii_case("t3-code-") {
        return None;
    }
    let ends = |tool: &&String| {
        let before = label.strip_suffix(tool.as_str());
        !tool.contains('?') && before.is_some_and(|before| before.ends_with('_'))
    };
    let longest = TABLE
        .tools
        .keys()
        .filter(ends)
        .max_by_key(|tool| tool.len());
    longest.map(String::as_str)
}

fn set(value: Option<&Value>) -> Option<&Value> {
    value.filter(|value| !value.is_null())
}

/// Which sentences a call of `name` has: an action tool those of its action
/// (`resolveT3McpToolDefinition`).
fn definition(name: &str, input: &Value) -> Option<&'static Def> {
    let fields = input.as_object();
    let field = |key: &str| fields.and_then(|fields| fields.get(key));
    let mut listed = name;
    if name == "pull_request_list" {
        let query = set(field("query")).or_else(|| set(field("args")?.get("query")));
        if (query.and_then(Value::as_str)).is_some_and(|query| !query.trim().is_empty()) {
            listed = "pull_request_list?query";
        }
    } else if name == "t3_mcp_server_update" && field("server").is_some_and(Value::is_null) {
        listed = "t3_mcp_server_update?remove";
    } else if let Some(actions) = TABLE.action_tools.get(name) {
        let action = field("action").and_then(Value::as_str);
        if let Some(tool) = action.and_then(|action| actions.get(action)) {
            listed = tool;
        }
    }
    TABLE.tools.get(listed)
}

/// What an answer holds, and whether it says that the call failed (`readResult`).
pub(crate) fn result(value: &Value, depth: u8) -> (Option<Map<String, Value>>, bool) {
    if depth > 4 {
        return (None, false);
    }
    match value {
        Value::String(text) => match serde_json::from_str::<Value>(text) {
            Ok(value) => result(&value, depth + 1),
            Err(_) => (None, false),
        },
        Value::Array(blocks) => {
            let (mut data, mut failed) = (None, false);
            for block in blocks {
                let text = set(block.get("text")).or_else(|| block.get("content")?.get("text"));
                let text = text.map(|text| set(text.get("text")).unwrap_or(text));
                let (more, bad) =
                    text.map_or((None, false), |text| result(text, depth.saturating_add(1)));
                data = data.or(more);
                failed |= bad;
            }
            (data, failed)
        }
        Value::Object(record) => {
            let yes = |key: &str| record.get(key) == Some(&Value::Bool(true));
            let tag = record.get("_tag").and_then(Value::as_str);
            let failed = yes("isError")
                || yes("is_error")
                || tag.is_some_and(|tag| tag.ends_with("Error") || tag.ends_with("Failure"))
                || set(record.get("error")).is_some();
            let content = set(record.get("structuredContent")).or_else(|| record.get("content"));
            match content {
                Some(content) => {
                    let (data, bad) = result(content, depth + 1);
                    (data, failed || bad)
                }
                None => (Some(record.clone()), failed),
            }
        }
        _ => (None, false),
    }
}

/// What a call was made with, out of the envelopes some providers put around it (`readInput`).
fn given(input: &Value) -> Option<Map<String, Value>> {
    let input = result(input, 0).0?;
    if input.get("toolName").is_some_and(Value::is_string) {
        return input.get("args").and_then(Value::as_object).cloned();
    }
    Some(input)
}

/// One call of a tool of the server.
#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    tool: &'static Def,
    /// Under which sentences of several calls it counts.
    action: &'static str,
    state: State,
    input: Value,
    output: Option<Map<String, Value>>,
    /// The answer says that it failed, whatever the call's status says.
    refused: bool,
    /// Of a delegation that is under way or done: the task it made.
    task: Option<String>,
}

/// The call, if `name` is one of the server's own tools. `status` is the item's, as on the wire.
#[must_use]
pub fn read(
    name: &str,
    status: &str,
    declined: bool,
    input: &Value,
    output: &Value,
) -> Option<Box<Call>> {
    let name = tool_named(name)?;
    let tool = definition(name, input)?;
    let field = |key: &str| input.as_object().map(|input| input.contains_key(key));
    let action = match name {
        "t3_thread_configure" => field("modelSelection").map(|chosen| match chosen {
            true => "thread-configure",
            false => "thread-configuration",
        }),
        "schedule_task" => field("scheduledTaskId").map(|known| match known {
            true => "schedule-update",
            false => "schedule-create",
        }),
        _ => None,
    };
    let (output, refused) = result(output, 0);
    let made = tool.action == "delegate" && matches!(status, "running" | "completed") && !refused;
    let task = output.as_ref().filter(|_| made);
    let task = task.and_then(|output| id(output.get("taskId")).map(str::to_owned));
    Some(Box::new(Call {
        tool,
        action: action.unwrap_or(&tool.action),
        state: State::of(status, declined),
        input: input.clone(),
        output,
        refused,
        task,
    }))
}

/// The number of the pull request a call names, and the word its forge has for one.
fn numbered(input: &Value) -> Option<(u64, &'static str)> {
    let input = input.as_object()?;
    let address = input.get("url").and_then(Value::as_str);
    let named = address.and_then(url::parse);
    let forge = named.as_ref().map_or("", |named| named.forge);
    let number = match &named {
        Some(named) => named.number,
        None => {
            let number = input.get("number")?.as_f64()?;
            let whole = number.fract() == 0.0 && number > 0.0 && number <= 9_007_199_254_740_991.0;
            // Whole, positive and no larger than a number can be exactly.
            #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            whole.then_some(number as u64)?
        }
    };
    let word = TABLE.forges.get(forge).or_else(|| TABLE.forges.get(""))?;
    Some((number, word))
}

impl Call {
    #[must_use]
    pub fn icon(&self) -> Icon {
        self.tool.icon
    }

    /// Calls of one action are told together.
    #[must_use]
    pub fn action(&self) -> &'static str {
        self.action
    }

    /// The child task a delegation made, whose card says it in the call's place.
    #[must_use]
    pub fn task(&self) -> Option<&str> {
        self.task.as_deref()
    }

    /// Where its line stands among several: 0 changes something, 2 matters least.
    #[must_use]
    pub fn rank(&self) -> u8 {
        TABLE.priority.get(self.action).copied().unwrap_or(1)
    }

    /// Whether the row is marked as gone wrong.
    #[must_use]
    pub fn failed(&self) -> bool {
        self.refused || matches!(self.state, State::Failed | State::Declined)
    }

    /// The row's sentence (`resolveWorkEntryToolPresentation`).
    #[must_use]
    pub fn sentence(&self) -> String {
        let state = match self.refused {
            true => State::Failed,
            false => self.state,
        };
        // "Opened a pull request" is wrong where the answer says that one was there already.
        if state == State::Completed && self.contradicted() {
            return summary(&self.tool.action, &[self]).0;
        }
        if let Some(words) = self.tool.numbered.get(state.key())
            && let Some((number, forge)) = numbered(&self.input)
        {
            let words = words.replace("{forge}", forge);
            return words.replace("{number}", &number.to_string());
        }
        self.tool.row.get(state.key()).cloned().unwrap_or_default()
    }

    /// The thread it reads, and its title where the answer has that (`threadReadTarget`).
    #[must_use]
    pub fn thread_read(&self) -> Option<(String, Option<&str>)> {
        if self.tool.action != "thread-read" {
            return None;
        }
        let output = self.output.as_ref().filter(|_| !self.refused);
        let thread = output.and_then(|output| output.get("thread")?.as_object());
        let answered = thread.and_then(|thread| id(thread.get("threadId")));
        let given = given(&self.input);
        let meant = given.as_ref().and_then(|given| id(given.get("threadId")));
        let read = meant.map(str::trim).or(answered)?.to_owned();
        let title = thread.filter(|_| answered == Some(&*read));
        let title = title.and_then(|thread| thread.get("title")?.as_str());
        Some((read, title.filter(|title| !title.trim().is_empty())))
    }

    /// The row's sentence about a thread of that title (`threadReadLabel`).
    #[must_use]
    pub fn thread_sentence(&self, title: &str) -> String {
        let verb = match self.state {
            _ if self.refused => "Failed to read",
            State::Failed => "Failed to read",
            State::Completed => "Read",
            State::Declined => "Declined to read",
            State::Stopped => "Stopped reading",
            State::InProgress | State::Other => "Reading",
        };
        format!("{verb} thread “{title}”")
    }

    /// `t3ToolOutcomeLabel`: whether the answer tells of another outcome than the verb does.
    fn contradicted(&self) -> bool {
        let output = |key: &str| self.output.as_ref().and_then(|output| output.get(key));
        let list = |key: &str| output(key).and_then(Value::as_array);
        match self.tool.action.as_str() {
            "create-pr" => output("created") == Some(&Value::Bool(false)),
            "merge-pr" => queued(output("state"), given(&self.input).as_ref()),
            "write-pr-guides" => list("guides")
                .is_some_and(|guides| guides.iter().any(|guide| guide["outcome"] == "failed")),
            "ci-rerun" => list("checks").is_some_and(|checks| {
                checks.is_empty()
                    || checks
                        .iter()
                        .any(|check| check["rerun"] != Value::Bool(true))
            }),
            _ => false,
        }
    }
}

/// Whether a merge only waits its turn: the pull request stays open until it lands.
fn queued(state: Option<&Value>, input: Option<&Map<String, Value>>) -> bool {
    match state {
        Some(state) => state != "merged",
        None => input.and_then(|input| input.get("auto")) == Some(&Value::Bool(true)),
    }
}

/// A call as a line of several reads it.
struct Read<'a> {
    input: Option<Map<String, Value>>,
    output: Option<&'a Map<String, Value>>,
    done: bool,
}

fn id(value: Option<&Value>) -> Option<&str> {
    value?.as_str().filter(|id| !id.trim().is_empty())
}

impl<'a> Read<'a> {
    fn of_call(call: &'a Call) -> Self {
        Self {
            input: given(&call.input),
            output: call.output.as_ref(),
            done: !call.refused && call.state == State::Completed,
        }
    }

    fn out(&self, key: &str) -> Option<&Value> {
        self.output?.get(key)
    }

    fn given(&self, key: &str) -> Option<&Value> {
        self.input.as_ref()?.get(key)
    }

    /// What the call was about, by the answer or else the input.
    fn of(&self, key: &str) -> Option<&str> {
        id(self.out(key)).or_else(|| id(self.given(key)))
    }

    fn thread(&self) -> Option<&str> {
        id(self.out("threadId"))
            .or_else(|| id(self.out("thread")?.get("threadId")))
            .or_else(|| id(self.given("threadId")))
    }
}

/// How many different things the calls were about; one that names none counts for itself.
fn entities<T: std::hash::Hash + Eq>(ids: impl Iterator<Item = Option<T>>) -> usize {
    let mut known = HashSet::new();
    let unknown = ids.filter_map(|id| match id {
        Some(id) => {
            known.insert(id);
            None
        }
        None => Some(()),
    });
    let unknown = unknown.count();
    unknown + known.len()
}

/// One sentence of the table: of this action and branch, with these numbers.
fn said(action: &str, branch: &str, numbers: &[usize]) -> String {
    let forms = numbers.iter().map(|&n| if n == 1 { '1' } else { 'n' });
    let key = format!("{branch}:{}", forms.collect::<String>());
    let group = TABLE.groups.get(action);
    let mut words = group
        .and_then(|group| group.get(&key))
        .cloned()
        .unwrap_or_default();
    for (at, number) in numbers.iter().enumerate() {
        words = words.replace(&format!("{{{at}}}"), &number.to_string());
    }
    words
}

/// The line for several calls of one action, and whether any of them failed
/// (`summarizeT3ToolCalls`).
#[must_use]
pub fn summary(action: &str, calls: &[&Call]) -> (String, bool) {
    let results: Vec<Read<'_>> = calls.iter().map(|call| Read::of_call(call)).collect();
    let mut failed = (calls.iter())
        .any(|call| call.refused || matches!(call.state, State::Failed | State::Declined));
    let done = results.iter().any(|call| call.done);
    // What was done is counted; where nothing was, what was tried.
    let of: Vec<&Read<'_>> = results.iter().filter(|call| call.done || !done).collect();
    let tense = if done { "done" } else { "tried" };
    let branch = |name: &str| format!("{tense}.{name}");
    let by = |key: &str| entities(of.iter().map(|call| call.of(key)));
    let all_threads: Option<HashSet<&str>> = of.iter().map(|call| call.thread()).collect();
    let count = of.len();
    let line = |branch: &str, numbers: &[usize]| said(action, branch, numbers);
    let words = match action {
        "delegate" | "task-cancel" => line(tense, &[by("taskId")]),
        "workflow-stop" => line(tense, &[by("subagentId")]),
        "thread-interrupt" | "thread-update" => {
            line(tense, &[entities(of.iter().map(|call| call.thread()))])
        }
        "schedule-create" | "schedule-update" | "schedule-delete" => {
            line(tense, &[by("scheduledTaskId")])
        }
        "queue-read" | "queue-edit" | "queue-cancel" | "queue-reorder" | "queue-steer" => {
            line(tense, &[by("queuedRunId")])
        }
        "question-read" | "question-respond" => line(tense, &[by("requestId")]),
        "worktree-handoff" => line(tense, &[by("worktreePath")]),
        "project-read" | "project-create" | "project-update" | "project-delete" => {
            let project = of.iter().map(|call| {
                id(call.out("id"))
                    .or_else(|| id(call.out("projectId")))
                    .or_else(|| id(call.given("projectId")))
            });
            line(tense, &[entities(project)])
        }
        "project-clone" => line(tense, &[by("cwd")]),
        "environment-unlink" => line(tense, &[by("environmentId")]),
        "attachment-prepare" | "attachment-discard" => line(tense, &[by("attachmentId")]),
        // A name means one server per environment and project.
        "mcp-server-update" | "mcp-server-remove" => {
            let server = of.iter().map(|call| {
                let part = |key: &str| id(call.given(key)).unwrap_or_default().to_owned();
                id(call.given("name"))
                    .map(|name| (part("environmentId"), part("projectId"), name.to_owned()))
            });
            line(tense, &[entities(server)])
        }
        "thread-read" | "thread-wait" => match &all_threads {
            Some(threads) => line(tense, &[threads.len()]),
            None => line(&branch("unknown"), &[count]),
        },
        "thread-send" => {
            let messages = entities(of.iter().map(|call| id(call.out("messageId"))));
            match &all_threads {
                None => line(tense, &[messages]),
                Some(threads) if messages == threads.len() && messages > 1 => {
                    line(&branch("same"), &[threads.len()])
                }
                Some(threads) => line(&branch("to"), &[messages, threads.len()]),
            }
        }
        "thread-create" => {
            let mut created = HashSet::new();
            let mut known = done;
            for call in of.iter().filter(|_| done) {
                let answer = call.output;
                let threads = answer.and_then(|answer| answer.get("threads")?.as_array());
                let threads: Vec<Option<&Map<String, Value>>> = match threads {
                    Some(threads) => threads.iter().map(Value::as_object).collect(),
                    None => vec![answer],
                };
                for thread in threads {
                    let field = |key: &str| thread.and_then(|thread| thread.get(key));
                    if field("status").is_some_and(|status| status == "rolled_back") {
                        continue;
                    }
                    match id(field("threadId")) {
                        Some(id) => {
                            created.insert(id);
                        }
                        None => known = false,
                    }
                }
            }
            match known {
                true => line("known", &[created.len()]),
                false => line("requested", &[count]),
            }
        }
        "attachment-send" => {
            let mut messages: HashMap<String, &Read<'_>> = HashMap::new();
            for (at, call) in of.iter().copied().enumerate() {
                let message = id(call.out("messageId")).map(str::to_owned);
                messages.insert(message.unwrap_or_else(|| format!("call-{at}")), call);
            }
            let files = |call: &&Read<'_>| {
                let files = call.given("attachments").and_then(Value::as_array);
                files.map_or(0, Vec::len)
            };
            let attachments = messages.values().map(files).sum();
            let counted = messages.values().all(|call| files(call) > 0);
            match (&all_threads, counted) {
                (Some(threads), true) => line(&branch("to"), &[attachments, threads.len()]),
                (Some(threads), false) => line(&branch("times"), &[count, threads.len()]),
                (None, true) => line(tense, &[attachments]),
                (None, false) => line(&branch("unknown"), &[count]),
            }
        }
        "link-pr" | "unlink-pr" => {
            let key = match action {
                "link-pr" => "linkedCount",
                _ => "unlinkedCount",
            };
            // One pull request per single call; a batch counts what its answer reports.
            let each = of.iter().map(|call| {
                let reported = call.out(key).and_then(Value::as_u64);
                let single = call.given("url").is_some() || call.given("number").is_some();
                reported.map_or(single.then_some(1), |n| usize::try_from(n).ok())
            });
            match each.sum::<Option<usize>>() {
                Some(linked) => line(tense, &[linked]),
                None => line(&branch("some"), &[]),
            }
        }
        "write-pr-guides" => {
            let outcomes: Vec<bool> = of
                .iter()
                .filter_map(|call| call.out("guides")?.as_array())
                .flatten()
                .map(|guide| guide["outcome"] != "failed")
                .collect();
            let started = outcomes.iter().filter(|started| **started).count();
            let refused = outcomes.len() - started;
            failed |= refused > 0;
            match (started, refused) {
                (0, 0) => line(tense, &[count]),
                (0, _) => line(&branch("none"), &[refused]),
                (_, 0) => line(&branch("started"), &[started]),
                _ => line(&branch("mixed"), &[started, refused]),
            }
        }
        "create-pr" => {
            let there = |call: &&&Read<'_>| call.out("created") == Some(&Value::Bool(false));
            let existing = of.iter().filter(there).count();
            match (done, count - existing, existing) {
                (false, ..) => line("tried", &[count]),
                (true, 0, _) => line("found", &[existing]),
                (true, opened, 0) => line("done", &[opened]),
                (true, opened, _) => line("both", &[opened, existing]),
            }
        }
        "merge-pr" => {
            let waits = |call: &&&Read<'_>| queued(call.out("state"), call.input.as_ref());
            let waiting = of.iter().filter(waits).count();
            match (done, count - waiting, waiting) {
                (false, ..) => line("tried", &[count]),
                (true, 0, _) => line("queued", &[waiting]),
                (true, merged, 0) => line("done", &[merged]),
                (true, merged, _) => line("both", &[merged, waiting]),
            }
        }
        "ci-rerun" => {
            let lists: Vec<&Vec<Value>> = of
                .iter()
                .filter_map(|call| call.out("checks")?.as_array())
                .collect();
            let checks = || lists.iter().copied().flatten();
            let rerun = checks()
                .filter(|check| check["rerun"] == Value::Bool(true))
                .count();
            let refused = checks().count() - rerun;
            failed |= refused > 0;
            match (done, rerun, refused) {
                (false, ..) => line("tried", &[count]),
                (true, 0, 0) if !lists.is_empty() => line("nothing", &[]),
                (true, 0, 0) => line("done", &[count]),
                (true, 0, _) => line("refused", &[refused]),
                (true, _, 0) => line("rerun", &[rerun]),
                _ => line("both", &[rerun, refused]),
            }
        }
        _ => line(tense, &[count]),
    };
    (words, failed)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;

    use super::*;
    use crate::other_tools;
    use crate::thread::agent::Agent;
    use crate::thread::{Item, Kind, Status, Tool, ToolKind};
    use crate::timeline::without_delegation_rows;
    use crate::work;

    /// What a person sees in talia where the web app says "T3 Code" (or "T3").
    fn as_talia(words: &Value) -> String {
        let words = words.as_str().unwrap_or_default();
        words.replace("T3 Code", "talia").replace("T3", "talia")
    }

    /// A call as a thread holds it, from what was asked of the web app.
    fn item(asked: &Value) -> Arc<Item> {
        let status = asked["status"].as_str().unwrap_or("completed");
        let name = name_of(asked);
        let declined = asked["declined"] == true;
        let input = asked.get("input").cloned().unwrap_or_else(|| json!({}));
        let own = read(name, status, declined, &input, &asked["output"]);
        let own_none = own.is_none();
        let tool = Tool {
            kind: ToolKind::Other,
            title: name.to_owned(),
            subject: String::new(),
            output: String::new(),
            lines: None,
            exit_code: None,
            args: Vec::new(),
            omitted: false,
            description: String::new(),
            declined,
            pictures: 0,
            viewed: None,
            changes: Vec::new(),
            found: Vec::new(),
            own,
            other: other_tools::read(
                name_of(asked),
                asked["title"].as_str(),
                &asked["toolSource"],
            )
            .filter(|_| own_none),
        };
        Arc::new(Item {
            id: "call".into(),
            // The script asks for turn "r" where it names none.
            run: Some(asked["run"].as_str().unwrap_or("r").to_owned()),
            status: match status {
                "completed" => Status::Done,
                "failed" => Status::Failed,
                "cancelled" | "interrupted" => Status::Cancelled,
                _ => Status::Running,
            },
            ending: None,
            started: None,
            completed: None,
            kind: Kind::Tool(tool),
            message: None,
        })
    }

    fn name_of(asked: &Value) -> &str {
        let name = asked["name"].as_str().filter(|name| !name.is_empty());
        name.or_else(|| asked["title"].as_str()).unwrap_or("Tool")
    }

    fn recorded() -> Value {
        let recorded = include_str!("../tests/upstream/expected/tool_sentences.json");
        serde_json::from_str(recorded).unwrap()
    }

    #[test]
    fn each_call_is_worded_as_in_the_web_app() {
        let recorded = recorded();
        let mut wrong = Vec::new();
        for case in recorded["rows"].as_array().unwrap() {
            let item = item(case);
            let Kind::Tool(tool) = &item.kind else {
                panic!("a tool")
            };
            let want = &case["want"];
            let got = tool.own.as_ref().map(|call| {
                let icon = match call.icon() {
                    Icon::Own => "t3-code",
                    Icon::Browser => "browser",
                    Icon::Device => "device",
                    Icon::PullRequest => "pull-request",
                };
                (call.sentence(), icon, work::failed(&item))
            });
            let want = (!want.is_null()).then(|| {
                let icon = want["icon"].as_str().unwrap();
                (as_talia(&want["words"]), icon, want["failed"] == true)
            });
            if got != want {
                wrong.push(format!("{case}\n    here: {got:?}"));
            }
        }
        assert!(
            wrong.is_empty(),
            "{} of the calls:\n{}",
            wrong.len(),
            wrong
                .iter()
                .take(20)
                .cloned()
                .collect::<Vec<_>>()
                .join("\n")
        );
    }

    #[test]
    fn a_tool_of_another_server_is_said_as_in_the_web_app() {
        let recorded = recorded();
        for case in recorded["others"].as_array().unwrap() {
            let got = work::line(&item(case), None);
            assert_eq!(Some(got.as_str()), case["want"].as_str(), "{case}");
        }
        for case in recorded["otherGroups"].as_array().unwrap() {
            let calls = case["calls"].as_array().unwrap();
            let items: Vec<Arc<Item>> = calls.iter().map(item).collect();
            let want = as_talia(&case["want"]["words"]);
            assert_eq!(work::summary(&items), want, "{case}");
            // The web app's hammer, for one sort as for several.
            assert_eq!(work::group_sign(&items), work::Sign::Mixed, "{case}");
        }
    }

    #[test]
    fn a_delegation_is_left_out_beside_its_childs_card() {
        let recorded = recorded();
        for case in recorded["delegations"].as_array().unwrap() {
            let given = case["given"].as_array().unwrap();
            let items = given.iter().enumerate().map(|(at, asked)| {
                let agent = &asked["agent"];
                let mut made = Item::clone(&item(if agent.is_object() {
                    &Value::Null
                } else {
                    asked
                }));
                made.id = at.to_string();
                if agent.is_object() {
                    made.run = agent["run"].as_str().map(str::to_owned);
                    made.kind = Kind::Agent(Box::new(Agent {
                        id: agent["id"].as_str().unwrap().to_owned(),
                        app_owned: agent["origin"] == "app_owned",
                        ..Agent::default()
                    }));
                }
                Arc::new(made)
            });
            let shown = without_delegation_rows(items.collect());
            let shown: Vec<&str> = shown.iter().map(|item| item.id.as_str()).collect();
            let hidden: Vec<usize> = (0..given.len())
                .filter(|at| !shown.contains(&at.to_string().as_str()))
                .collect();
            assert_eq!(
                serde_json::to_value(hidden).unwrap(),
                case["hidden"],
                "{case}"
            );
        }
    }

    #[test]
    fn several_calls_are_told_as_in_the_web_app() {
        let recorded = recorded();
        let mut wrong = Vec::new();
        for case in recorded["groups"].as_array().unwrap() {
            let items: Vec<Arc<Item>> =
                case["calls"].as_array().unwrap().iter().map(item).collect();
            let got = work::summary(&items);
            let want = as_talia(&case["want"]["words"]);
            // The sign of a group of pull requests, the browser or the device; else one for all.
            let kind = match work::group_sign(&items) {
                work::Sign::One(work::Action::Own(Icon::PullRequest)) => "pull-request",
                work::Sign::One(work::Action::Own(Icon::Browser)) => "browser",
                work::Sign::One(work::Action::Own(Icon::Device)) => "device",
                _ => "",
            };
            let theirs = case["want"]["kind"].as_str().unwrap();
            let theirs = match theirs {
                "pull-request" | "browser" | "device" => theirs,
                _ => "",
            };
            if got != want || kind != theirs {
                wrong.push(format!("{case}\n    here: {got:?} {kind:?}"));
            }
        }
        assert!(
            wrong.is_empty(),
            "{} of the groups:\n{}",
            wrong.len(),
            wrong
                .iter()
                .take(20)
                .cloned()
                .collect::<Vec<_>>()
                .join("\n")
        );
    }
}
