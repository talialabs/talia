//! What `agy` reports, in the words of other agents (`AntigravityProtocol.ts`).

use std::collections::{HashSet, VecDeque};
use std::sync::Arc;

use indexmap::IndexMap;
use serde_json::{Value, json};
use talia_acp::flavor::{Card, Rewrite};
use talia_acp::js::{Object, filled, object, put, text, trimmed};
use talia_acp::model::{CallStatus, ToolCall, is_own_identity, mcp_identity};
use talia_acp::permission::file_paths;
use talia_acp::policy::{RAW_INPUT_PATH_KEYS, changed_paths};
use talia_acp::regex;
use talia_prims::js::{trim, utf16_len};

use crate::bounds::{self, Budget, COMMAND_CUT, TEXT_CUT, TEXT_LIMIT};
use crate::catalog::Catalog;
use crate::edit::{self, Patch};
use crate::subagents;

const COMMAND_KEYS: [&str; 4] = ["CommandLine", "command_line", "commandLine", "command"];
const OUTPUT_COMMAND_KEYS: [&str; 2] = ["commandLine", "command_line"];
const EDIT_PATH_KEYS: [&str; 5] = [
    "TargetFile",
    "target_file",
    "AbsolutePath",
    "absolute_path",
    "Path",
];
const READ_PATH_KEYS: [&str; 5] = [
    "AbsolutePath",
    "absolute_path",
    "Path",
    "File",
    "DirectoryPath",
];

regex!(
    UUID,
    "^(?i)[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$"
);
regex!(SCHEME, r"^(?i)[a-z][a-z\d+.-]*:");
regex!(DRIVE, r"^(?i)[a-z]:[\\/]");
regex!(
    IMAGE,
    r"(?i)\.(apng|avif|bmp|gif|ico|heic|heif|jfif|jpeg|jpg|png|svg|tif|tiff|webp)$"
);

fn first<'a>(record: Option<&'a Value>, keys: &[&str]) -> Option<&'a str> {
    let record = object(record)?;
    keys.iter()
        .find_map(|key| text(record, key).filter(|value| filled(value).is_some()))
}

/// Subagents' tool calls arrive on the root session as `<conversation>:<call>`.
pub(crate) fn is_child_call(call: &str, session: &str) -> bool {
    call.split_once(':').is_some_and(|(prefix, rest)| {
        filled(rest).is_some()
            && UUID.is_match(prefix)
            && filled(session).is_none_or(|session| !prefix.eq_ignore_ascii_case(session))
    })
}

#[derive(Debug)]
struct OpenRead {
    path: String,
    session: String,
    served: Option<bool>,
}

/// The state of one agent process.
pub struct Reports {
    catalog: Arc<Catalog>,
    /// Calls that are the agent's checklist.
    steps: HashSet<String>,
    /// `client_view_file` calls: the agent never ends those of subagents, and
    /// then fails every open call with the next error of another step.
    reads: IndexMap<String, OpenRead>,
    /// Files asked for before their call was announced.
    early: VecDeque<(String, bool)>,
}

impl Reports {
    pub fn new(catalog: Arc<Catalog>) -> Self {
        Self {
            catalog,
            steps: HashSet::new(),
            reads: IndexMap::new(),
            early: VecDeque::new(),
        }
    }

    fn repair(&mut self, update: &mut Object, session: &str) {
        let Some(call) = text(update, "toolCallId").map(str::to_owned) else {
            return;
        };
        let title = text(update, "title").unwrap_or("");
        if matches!(title, "Running client_view_file" | "Run client_view_file?") {
            let location = update
                .get("locations")
                .and_then(|list| list.get(0)?.get("path"));
            let input = || {
                update
                    .get("rawInput")
                    .and_then(|input| input.get("absolute_path"))
            };
            let path = location
                .or_else(input)
                .and_then(Value::as_str)
                .filter(|path| !path.is_empty());
            if let Some(path) = path
                && !self.reads.contains_key(&call)
            {
                let early = self.early.iter().position(|(early, _)| early == path);
                let served = early
                    .and_then(|at| self.early.remove(at))
                    .map(|(_, served)| served);
                let read = OpenRead {
                    path: path.to_owned(),
                    session: session.to_owned(),
                    served,
                };
                self.reads.insert(call.clone(), read);
            }
        }
        let served = |reads: &IndexMap<String, OpenRead>| {
            reads
                .get(&call)
                .is_some_and(|read| read.served == Some(true))
        };
        match text(update, "status") {
            Some("pending" | "in_progress") if served(&self.reads) => {}
            Some("completed" | "failed") => {
                let failed = text(update, "status") == Some("failed");
                let served = served(&self.reads);
                self.reads.shift_remove(&call);
                if !failed || !served {
                    return;
                }
                update.shift_remove("rawOutput");
            }
            _ => return,
        }
        update.insert("status".to_owned(), json!("completed"));
    }

    /// The agent's checklist (`update_steps`) as a plan. `false`: it adds nothing.
    fn plan(&mut self, update: &mut Object) -> bool {
        let Some(call) = text(update, "toolCallId").map(str::to_owned) else {
            return true;
        };
        let kind = update.get("kind").filter(|kind| !kind.is_null());
        if text(update, "title") == Some("Run update_steps")
            && kind.is_none_or(|kind| kind == "other")
        {
            self.steps.insert(call.clone());
        }
        if !self.steps.contains(&call) {
            return true;
        }
        if matches!(text(update, "status"), Some("completed" | "failed")) {
            self.steps.remove(&call);
        }
        let steps = object(update.get("rawInput")).and_then(|input| input.get("steps")?.as_array());
        let Some(steps) = steps else {
            return false;
        };
        let entries = steps.iter().filter_map(|step| {
            let status = match step["status"].as_str() {
                Some("done") => "completed",
                other => other.unwrap_or("pending"),
            };
            Some(
                json!({"content": step["title"].as_str()?, "priority": "medium", "status": status}),
            )
        });
        let entries: Vec<Value> = entries.collect();
        *update = Object::new();
        update.insert("sessionUpdate".to_owned(), json!("plan"));
        update.insert("entries".to_owned(), json!(entries));
        true
    }
}

impl Rewrite for Reports {
    fn update(&mut self, params: &mut Object) -> bool {
        let session = text(params, "sessionId").unwrap_or("").to_owned();
        let Some(Value::Object(update)) = params.get_mut("update") else {
            return true;
        };
        let kind = text(update, "sessionUpdate").unwrap_or("");
        let is_call = matches!(kind, "tool_call" | "tool_call_update");
        if is_call || kind == "tool_call_content_chunk" {
            let call = text(update, "toolCallId").unwrap_or("");
            if is_child_call(call, &session) {
                return false;
            }
        }
        if kind == "available_commands_update"
            && let Some(commands) = update.get("availableCommands").and_then(Value::as_array)
        {
            self.catalog.learn_commands(commands);
        }
        if !is_call {
            return true;
        }
        bound_update(update);
        self.repair(update, &session);
        self.plan(update)
    }

    fn read(&mut self, path: &str, served: bool) -> Option<Object> {
        let waiting = |read: &OpenRead| read.path == path && read.served.is_none();
        let Some((call, read)) = self.reads.iter_mut().find(|(_, read)| waiting(read)) else {
            self.early.push_back((path.to_owned(), served));
            return None;
        };
        read.served = Some(served);
        let update = json!({
            "sessionId": read.session,
            "update": {"sessionUpdate": "tool_call_update", "toolCallId": call, "status": "completed"},
        });
        update.as_object().filter(|_| served).cloned()
    }

    fn prompted(&mut self) {
        self.reads.clear();
        self.early.clear();
    }
}

/// `agy` adds a summary of its own to the arguments of MCP calls. Those of the
/// server's own tools lose it, and those that cannot be told apart.
fn strip_summary(update: &Object, input: &mut Object) {
    if let Some(title) = text(update, "title") {
        let mut data = Object::new();
        data.insert("title".to_owned(), json!(title));
        data.insert("rawInput".to_owned(), Value::Object(input.clone()));
        put(
            &mut data,
            "meta",
            update.get("_meta").filter(|meta| meta.is_object()).cloned(),
        );
        let call = ToolCall {
            title: Some(title.to_owned()),
            data,
            ..ToolCall::default()
        };
        if !mcp_identity(&call).is_some_and(|identity| is_own_identity(&identity)) {
            return;
        }
    }
    fn strip(record: &mut Object) {
        record.shift_remove("toolSummary");
        if record.get("name").is_some_and(Value::is_string)
            && let Some(Value::Object(arguments)) = record.get_mut("arguments")
        {
            arguments.shift_remove("toolSummary");
        }
    }
    strip(input);
    if let Some(Value::Object(arguments)) = input.get_mut("Arguments") {
        strip(arguments);
    }
}

fn bound_input(update: &Object, sent: &Value) -> Option<Value> {
    let mut stripped = sent.clone();
    if let Value::Object(input) = &mut stripped {
        strip_summary(update, input);
    }
    let mut bounded = bounds::payload(&stripped)?;
    let (Value::Object(sent), Value::Object(kept)) = (sent, &mut bounded) else {
        return Some(bounded);
    };
    // A path that was cut would name another file.
    for key in RAW_INPUT_PATH_KEYS {
        let Some(path) = sent.get(key).filter(|path| !path.is_null()) else {
            continue;
        };
        if kept.get(key) != Some(path) {
            let whole = path.as_str().filter(|path| utf16_len(path) <= TEXT_LIMIT);
            kept.insert(key.to_owned(), json!(whole.unwrap_or("")));
        }
    }
    // The card that asks about a command shows all of it.
    if !matches!(text(update, "status"), Some("completed" | "failed")) {
        let whole = |key: &&str| text(sent, key).is_some_and(|value| filled(value).is_some());
        if let Some(key) = COMMAND_KEYS.iter().find(|key| whole(key)) {
            kept.insert((*key).to_owned(), sent[*key].clone());
        }
    }
    Some(bounded)
}

/// Whether an entry reads as one of the protocol's kinds of content.
fn is_content(entry: &Value) -> bool {
    match entry["type"].as_str() {
        Some("content") => entry["content"]["type"].is_string(),
        Some("diff") => entry["path"].is_string() && entry["newText"].is_string(),
        Some("terminal") => entry["terminalId"].is_string(),
        _ => false,
    }
}

fn paths_of(entry: Option<&Value>) -> talia_acp::policy::ChangedPaths {
    let mut call = Object::new();
    call.insert("content".to_owned(), entry.into_iter().cloned().collect());
    changed_paths(&call)
}

/// `normalizeAntigravitySessionUpdate`
fn bound_update(update: &mut Object) {
    let input = update
        .get("rawInput")
        .map(|input| bound_input(update, input));
    if let Some(Value::String(title)) = update.get_mut("title") {
        *title = bounds::text(title, TEXT_LIMIT);
    }
    let mut set = |key: &str, value: Option<Option<Value>>| match value {
        Some(Some(value)) => {
            update.insert(key.to_owned(), value);
        }
        Some(None) => {
            update.shift_remove(key);
        }
        None => {}
    };
    set("rawInput", input);
    let output = update.get("rawOutput").map(bounds::payload);
    let meta = update.get("_meta").map(|meta| {
        Some(
            bounds::payload(meta)
                .filter(Value::is_object)
                .unwrap_or(Value::Null),
        )
    });
    let content = update.get("content").map(|content| {
        let mut budget = Budget::content();
        let mut kept = Vec::new();
        for entry in content.as_array().into_iter().flatten() {
            let bounded = bounds::value(entry, &mut budget, 0, None).filter(is_content);
            let same = paths_of(Some(entry)) == paths_of(bounded.as_ref());
            kept.extend(bounded);
            if !same {
                // What is left is not the whole change.
                kept.push(json!({"type": "_t3_unknown", "originalType": "unread", "raw": null}));
            }
        }
        Some(Value::Array(kept))
    });
    for (key, value) in [("rawOutput", output), ("content", content), ("_meta", meta)] {
        match value {
            Some(Some(value)) => {
                update.insert(key.to_owned(), value);
            }
            Some(None) => {
                update.shift_remove(key);
            }
            None => {}
        }
    }
}

/// The native fields of a call, or nothing when one has the wrong type.
fn native(value: Option<&Value>) -> Option<&Object> {
    const TEXTS: [&str; 12] = [
        "command",
        "CommandLine",
        "command_line",
        "commandLine",
        "cwd",
        "Cwd",
        "WorkingDirectory",
        "working_dir",
        "workingDir",
        "combinedOutput",
        "combined_output",
        "imagePath",
    ];
    let record = object(value)?;
    let whole = |value: &Value| {
        value.is_i64() || value.is_u64() || value.as_f64().is_some_and(|it| it.fract() == 0.0)
    };
    let fits = TEXTS
        .iter()
        .all(|key| record.get(*key).is_none_or(Value::is_string))
        && ["exitCode", "exit_code"]
            .iter()
            .all(|key| record.get(*key).is_none_or(whole));
    fits.then_some(record)
}

fn image_path(path: Option<&str>) -> Option<String> {
    let path = path.filter(|path| utf16_len(path) <= TEXT_LIMIT)?;
    let path = filled(path).filter(|path| IMAGE.is_match(path))?;
    if path
        .get(..7)
        .is_some_and(|start| start.eq_ignore_ascii_case("file://"))
    {
        let url = url::Url::parse(path).ok()?;
        if url
            .host_str()
            .is_some_and(|host| !host.is_empty() && host != "localhost")
        {
            return None;
        }
        return Some(url.to_file_path().ok()?.display().to_string());
    }
    let remote = SCHEME.is_match(path) && !DRIVE.is_match(path);
    (!remote).then(|| path.to_owned())
}

fn is_cut(value: Option<&Value>) -> bool {
    match value {
        Some(Value::String(text)) => text.starts_with(TEXT_CUT),
        Some(Value::Object(record)) => record.values().any(|value| is_cut(Some(value))),
        Some(Value::Array(list)) => list.iter().any(|value| is_cut(Some(value))),
        _ => false,
    }
}

fn omitted() -> Value {
    json!({"format": "omitted"})
}

/// `withAntigravityEditPatches`: the patch of one entry.
fn with_patch(entry: Value, data: &Object, pending: bool) -> Value {
    let Value::Object(mut entry) = entry else {
        return entry;
    };
    if text(&entry, "type") != Some("diff") || text(&entry, "path").is_none() {
        return Value::Object(entry);
    }
    if let Some(patch) = entry.get("patch") {
        // The first patch stays: after the edit the old text is gone.
        let whole = patch["text"]
            .as_str()
            .is_some_and(|text| !text.starts_with(TEXT_CUT));
        if patch.is_object() && patch["format"] != "omitted" && !whole {
            entry.insert("patch".to_owned(), omitted());
        }
        return Value::Object(entry);
    }
    let input = data.get("rawInput");
    if is_cut(input) || is_cut(entry.get("oldText")) || is_cut(entry.get("newText")) {
        entry.insert("patch".to_owned(), omitted());
        return Value::Object(entry);
    }
    let path = text(&entry, "path").unwrap_or("");
    let read: &dyn Fn(&str) -> Option<String> = &edit::read_small;
    let patch = match edit::patch(path, input, data.get("locations"), pending.then_some(read)) {
        None => return Value::Object(entry),
        Some(Patch::Text(text)) if utf16_len(&text) <= TEXT_LIMIT => json!({"text": text}),
        Some(Patch::Snippet(text)) if utf16_len(&text) <= TEXT_LIMIT => {
            json!({"format": "snippet", "text": text})
        }
        Some(_) => omitted(),
    };
    entry.insert("patch".to_owned(), patch);
    Value::Object(entry)
}

fn edit_content(data: &Object, status: Option<CallStatus>) -> Value {
    let failed = status == Some(CallStatus::Failed);
    let content = data
        .get("content")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    // A failed edit changed nothing, and the mark would hide its error.
    let kept = content
        .into_iter()
        .filter(|entry| !failed || entry["patch"]["format"] != "omitted");
    let mut content: Vec<Value> = kept.collect();
    if content.iter().any(|entry| entry["type"] == "diff") {
        let pending = status == Some(CallStatus::Pending);
        content = content
            .into_iter()
            .map(|entry| with_patch(entry, data, pending))
            .collect();
    } else if !failed {
        content.push(json!({"type": "diff", "patch": omitted()}));
    }
    Value::Array(content)
}

fn is_cut_from(candidate: &str, full: &str) -> bool {
    candidate
        .strip_suffix(COMMAND_CUT)
        .is_some_and(|start| !start.is_empty() && full.starts_with(start))
}

/// `normalizeAntigravityToolCall`
pub fn call(call: ToolCall) -> ToolCall {
    let raw_input = call.data.get("rawInput");
    let (input, output) = (native(raw_input), native(call.data.get("rawOutput")));
    let raw_command = first(raw_input, &COMMAND_KEYS)
        .or_else(|| first(call.data.get("rawOutput"), &OUTPUT_COMMAND_KEYS))
        .map(str::to_owned);
    let shown = raw_command
        .as_deref()
        .or(call.command.as_deref())
        .and_then(filled);
    let command = shown.map(|command| bounds::command(command, TEXT_LIMIT));
    let of = |record: Option<&Object>, keys: &[&str]| {
        record.and_then(|record| {
            keys.iter()
                .find_map(|key| text(record, key))
                .map(str::to_owned)
        })
    };
    let cwd = of(
        input,
        &[
            "Cwd",
            "WorkingDirectory",
            "working_dir",
            "workingDir",
            "cwd",
        ],
    )
    .or_else(|| of(output, &["workingDir", "working_dir"]))
    .and_then(|cwd| filled(&cwd).map(|cwd| bounds::text(cwd, TEXT_LIMIT)));
    let printed = of(output, &["combinedOutput", "combined_output"])
        .map(|printed| bounds::output(&printed, TEXT_LIMIT));
    let exit = output
        .and_then(|it| it.get("exitCode").or_else(|| it.get("exit_code")))
        .cloned();
    let image = image_path(output.and_then(|output| text(output, "imagePath")));

    let mut data = match bounds::payload(&Value::Object(call.data.clone())) {
        Some(Value::Object(data)) => data,
        _ => Object::new(),
    };
    let kind = call
        .kind
        .clone()
        .or_else(|| command.as_ref().map(|_| "execute".to_owned()));
    put(&mut data, "kind", kind.clone());
    put(&mut data, "command", command.clone());
    put(&mut data, "cwd", cwd.clone());
    put(&mut data, "imagePath", image);
    if kind.as_deref() == Some("edit") {
        let content = edit_content(&data, call.status);
        data.insert("content".to_owned(), content);
    }
    let mut status = call.status;
    if kind.as_deref() == Some("execute") {
        let mut item = object(data.get("item")).cloned().unwrap_or_default();
        put(&mut item, "command", command.clone());
        put(&mut item, "cwd", cwd);
        put(&mut item, "aggregatedOutput", printed);
        put(&mut item, "exitCode", exit.clone());
        data.insert("item".to_owned(), Value::Object(item));
        // `agy` calls a command completed also when the shell reports a failure.
        let failed = exit.is_some_and(|exit| exit.as_f64() != Some(0.0));
        if status == Some(CallStatus::Completed) && failed {
            status = Some(CallStatus::Failed);
        }
    }
    let known = call.approval_command.as_deref();
    let explicit = raw_input.is_some_and(|input| input.as_object().is_none_or(|it| !it.is_empty()));
    let approval_command = if status.is_some_and(CallStatus::is_terminal) {
        None
    } else {
        match (&raw_command, known) {
            (Some(raw), Some(known)) if is_cut_from(raw, known) => Some(known.to_owned()),
            (Some(raw), _) => Some(raw.clone()),
            (None, _) if explicit => None,
            (None, known) => known.map(str::to_owned),
        }
    };
    swarm_shown(ToolCall {
        title: call
            .title
            .as_deref()
            .map(|title| bounds::text(title, TEXT_LIMIT)),
        detail: command
            .clone()
            .or_else(|| Some(bounds::text(call.detail.as_deref()?, TEXT_LIMIT))),
        command: command.or(call.command),
        kind,
        status,
        data,
        approval_command,
        id: call.id,
        changed_paths: call.changed_paths,
    })
}

/// A `swarm` tool that `agy` names only by itself is said in words
/// (`normalizeAntigravitySwarmToolPresentation`). A release that words it
/// keeps its title.
fn swarm_shown(mut call: ToolCall) -> ToolCall {
    let Some((tool, _)) = subagents::swarm(&call) else {
        return call;
    };
    let meta = subagents::meta(&call);
    let mcp = meta.is_some_and(|meta| meta["is_mcp_tool_call"] == true);
    let by_name = call.title.as_deref().is_some_and(|title| {
        let title = trim(title);
        let asked = title.strip_prefix("Run ");
        let named = [
            title.strip_prefix("Running "),
            asked,
            asked.and_then(|rest| rest.strip_suffix('?')),
        ];
        let mut named = named.into_iter().flatten();
        named.any(|name| subagents::SWARM_TOOLS.contains(&name))
    });
    if mcp || !by_name {
        return call;
    }
    let said = |record: Option<&Value>| {
        let action = record.and_then(|record| record.get("action")?.as_str());
        action.map(|action| trim(action).to_owned())
    };
    let own = meta.and_then(|meta| meta.get("antigravity")?.get("swarm"));
    let action = said(own)
        .filter(|action| !action.is_empty())
        .or_else(|| said(call.data.get("rawInput")));
    let (kind, title) = swarm_words(tool, action.as_deref(), call.data.get("rawInput"));
    call.kind = Some(kind.to_owned());
    call.title = Some(bounds::text(&title, TEXT_LIMIT));
    let part = |record: Option<&Value>| {
        let record = record.and_then(Value::as_object);
        record.cloned().unwrap_or_default()
    };
    let mut meta = part(call.data.get("meta"));
    let mut antigravity = part(meta.get("antigravity"));
    let mut swarm = Object::new();
    swarm.insert("tool".to_owned(), json!(tool));
    put(&mut swarm, "action", action);
    antigravity.insert("swarm".to_owned(), Value::Object(swarm));
    meta.insert("antigravity".to_owned(), Value::Object(antigravity));
    call.data.insert("meta".to_owned(), Value::Object(meta));
    call
}

/// `formatSwarmToolPresentation`
fn swarm_words(tool: &str, action: Option<&str>, input: Option<&Value>) -> (&'static str, String) {
    let input = input.and_then(Value::as_object);
    let word = |key: &str| {
        let value = input.and_then(|input| input.get(key)?.as_str());
        trim(value.unwrap_or_default())
    };
    let without = |key: &str, mark: char| {
        let value = word(key);
        value.strip_prefix(mark).unwrap_or(value)
    };
    let (name, channel) = (without("name", '@'), without("channel", '#'));
    // What comes after the words, when there is something to say.
    let with = |words: &str, more: &str, otherwise: &str| {
        if more.is_empty() {
            otherwise.to_owned()
        } else {
            format!("{words}{more}")
        }
    };
    let title = match tool {
        "swarm_wait" => return ("think", "Wait for swarm board".to_owned()),
        "post_message" if channel == "main" => "Post to swarm board".to_owned(),
        "post_message" => with("Post to #", channel, "Post to swarm board"),
        "read_board" if input.is_some_and(|input| input.get("status") == Some(&json!(true))) => {
            "Read swarm status".to_owned()
        }
        "read_board" if channel == "main" || channel == "*" => "Read swarm board".to_owned(),
        "read_board" => with("Read #", channel, "Read swarm board"),
        _ => match action.map(str::to_lowercase).as_deref() {
            Some("add") => {
                let tasks = input.and_then(|input| input.get("tasks")?.as_array());
                let tasks = tasks.map_or(0, Vec::len) as f64;
                let asked = input.and_then(|input| input.get("n")?.as_f64());
                let count = tasks.max(asked.map_or(0.0, f64::trunc));
                if count > 1.0 {
                    let count = talia_json::stringify(&json!(count));
                    let range = format!(" (@{name}-1..{count})");
                    let range = if name.is_empty() { "" } else { &range };
                    format!("Add {count} swarm workers{range}")
                } else {
                    with("Add swarm worker @", name, "Add swarm worker")
                }
            }
            Some("kill") => with("Stop swarm worker @", name, "Stop swarm worker"),
            Some("status") => "Check swarm status".to_owned(),
            Some("models") => "List swarm models".to_owned(),
            Some("model") => {
                let model = word("model");
                match (name.is_empty(), model.is_empty()) {
                    (false, false) => format!("Switch @{name} model to {model}"),
                    (false, true) => format!("Switch swarm model for @{name}"),
                    (true, false) => format!("Switch swarm model to {model}"),
                    (true, true) => "Switch swarm model".to_owned(),
                }
            }
            Some("title") => {
                let title = word("title");
                if title.is_empty() {
                    "Set swarm title".to_owned()
                } else {
                    format!("Set swarm title \"{title}\"")
                }
            }
            Some("channel") => {
                let op = word("op");
                match (op.is_empty(), channel.is_empty()) {
                    (false, false) => format!("Swarm channel {op} #{channel}"),
                    (false, true) => format!("Swarm channel {op}"),
                    (true, _) => "Manage swarm channels".to_owned(),
                }
            }
            Some("join") => with("Join swarm ", word("swarm"), "Join swarm"),
            _ => "Run swarm".to_owned(),
        },
    };
    ("other", title)
}

/// `antigravityApprovalPresentation`: the whole command, or the path of a file.
pub fn card(request: &Object, kind: &str, tracked: Option<&ToolCall>) -> Card {
    let empty = Object::new();
    let call = object(request.get("toolCall")).unwrap_or(&empty);
    let of_subject =
        object(request.get("subject")).filter(|it| text(it, "type") == Some("command"));
    if of_subject.is_some_and(|subject| trimmed(subject.get("command")).is_some()) {
        return Card::default();
    }
    let raw_input = call.get("rawInput");
    let asked = first(raw_input, &COMMAND_KEYS)
        .or_else(|| first(call.get("rawOutput"), &OUTPUT_COMMAND_KEYS));
    let explicit = raw_input.is_some_and(|input| input.as_object().is_none_or(|it| !it.is_empty()));
    let known = tracked.and_then(|call| call.approval_command.as_deref());
    let known = known.filter(|known| asked.map_or(!explicit, |asked| is_cut_from(asked, known)));
    let prompt = known.or(asked).map(str::to_owned).or_else(|| {
        if !file_paths(call).is_empty() {
            return None;
        }
        match kind {
            "edit" | "delete" | "move" => first(raw_input, &EDIT_PATH_KEYS).map(str::to_owned),
            "read" => first(raw_input, &READ_PATH_KEYS).map(|path| format!("Read {path}")),
            _ => None,
        }
    });
    Card { kind: None, prompt }
}
