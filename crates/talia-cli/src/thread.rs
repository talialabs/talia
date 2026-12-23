//! `talia thread …` (`cli/thread.ts`): a client of the running server's MCP
//! endpoint, as an outside agent is.

mod project;
mod read;
mod wait;

use serde_json::{Map, Value, json};
use std::sync::Arc;

use crate::Around;
use crate::failure::Failure;
use crate::mcp::{CallError, Session};
use crate::server::{self, Purpose};
use crate::spec::Line;

/// JSON-RPC's invalid params: the arguments failed the tool's schema.
const INVALID_PARAMS: i64 = -32602;
const TITLE_MAX_CHARS: usize = 80;

/// The server's tools, called for a command.
pub(crate) struct Tools<'a> {
    session: Session,
    around: &'a Around,
}

fn detail_of(result: &Value) -> String {
    let text = result
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find_map(|part| part.get("text").and_then(Value::as_str))
        .unwrap_or_default();
    let failure = serde_json::from_str::<Value>(text).ok();
    let message = failure
        .as_ref()
        .and_then(|failure| failure.get("message"))
        .and_then(Value::as_str);
    match message {
        Some(message) => message.to_owned(),
        None if !text.is_empty() => text.to_owned(),
        None => "The tool call failed.".to_owned(),
    }
}

impl Tools<'_> {
    fn call_failed(&self, tool: &str, error: CallError) -> Failure {
        let Some((code, message)) = error.rpc else {
            return Failure::new(format!(
                "Could not reach the talia server at {}. {}",
                self.session.origin, error.message
            ));
        };
        if code == INVALID_PARAMS && message == CallError::unknown_words(tool) {
            return Failure::new(format!(
                "This talia server has no {tool} tool. Update talia, then retry."
            ));
        }
        let message = message
            .split('\n')
            .map(str::trim)
            .collect::<Vec<_>>()
            .join(" ");
        Failure::new(if code == INVALID_PARAMS {
            format!("The server refused the arguments: {message}")
        } else {
            format!("The server refused the request: {message}")
        })
    }

    /// [`Self::call`], with `None` for a server that lists no such tool: it
    /// predates it, or hides it from this session.
    pub(crate) async fn call_if_listed(
        &mut self,
        tool: &str,
        arguments: Value,
    ) -> Result<Option<Value>, Failure> {
        let missing = self.call_failed(tool, CallError::unknown(tool));
        match self.call(tool, arguments).await {
            Err(failure) if failure.message == missing.message => Ok(None),
            done => done.map(Some),
        }
    }

    /// The structured content of a tool's answer.
    pub(crate) async fn call(&mut self, tool: &str, arguments: Value) -> Result<Value, Failure> {
        let mut result = match self.session.call(tool, arguments).await {
            Ok(result) => result,
            Err(error) => return Err(self.call_failed(tool, error)),
        };
        if result.get("isError").and_then(Value::as_bool) == Some(true) {
            return Err(Failure::new(detail_of(&result)));
        }
        match result.get_mut("structuredContent").map(Value::take) {
            Some(content) if content.is_object() => Ok(content),
            _ => Err(Failure::new(format!(
                "The server sent an unexpected {tool} result. Update talia to match the server."
            ))),
        }
    }

    pub(crate) async fn sleep(&self, millis: u64) {
        let time = std::time::Duration::from_millis(millis);
        self.around.env.clock.sleep(time).await;
    }
}

pub(crate) fn text<'a>(value: &'a Value, name: &str) -> &'a str {
    value.get(name).and_then(Value::as_str).unwrap_or_default()
}

pub(crate) fn items<'a>(value: &'a Value, name: &str) -> &'a [Value] {
    value
        .get(name)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

pub(crate) fn print_json(value: &Value) -> Result<(), Failure> {
    let written = talia_json::to_string(value).map_err(|error| Failure::new(error.to_string()))?;
    crate::print(&written);
    Ok(())
}

/// A command's own flags, read and checked before the server is asked.
enum Request {
    List {
        project: String,
    },
    Start(Start),
    Send(Send),
    Show {
        thread: String,
        messages: usize,
    },
    Configure {
        thread: String,
        model: Option<Value>,
    },
}

struct Start {
    project: String,
    /// The arguments of `t3_thread_launch` after `projectId`.
    launch: Map<String, Value>,
}

struct Send {
    thread: String,
    message: String,
    output_schema: Option<Value>,
}

fn read_message(argument: &str) -> Result<String, Failure> {
    let message = if argument == "-" {
        std::io::read_to_string(std::io::stdin())
            .map_err(|error| Failure::new(format!("Could not read the message: {error}")))?
    } else {
        argument.to_owned()
    };
    if talia_prims::js::trim(&message).is_empty() {
        return Err(Failure::new("The message is empty."));
    }
    Ok(message)
}

fn thread_id(value: &str) -> Result<String, Failure> {
    let id = talia_prims::js::trim(value);
    if id.is_empty() {
        return Err(Failure::new(format!("'{value}' is not a thread id.")));
    }
    Ok(id.to_owned())
}

fn output_schema(line: &Line, around: &Around) -> Result<Option<Value>, Failure> {
    let Some(path) = line.get("output-schema") else {
        return Ok(None);
    };
    let refused = || Failure::new(format!("{path} does not hold a JSON Schema object."));
    let file = around
        .cwd
        .join(crate::paths::expand_home(path, around.home.as_deref()));
    let text = std::fs::read_to_string(file).map_err(|_| refused())?;
    let schema: Value = serde_json::from_str(&text).map_err(|_| refused())?;
    if !schema.is_object() {
        return Err(refused());
    }
    Ok(Some(schema))
}

/// Options are model specific, so they need an explicit model. `true` and
/// `false` become booleans because boolean options such as fastMode only match
/// a boolean.
fn model_selection(line: &Line) -> Result<Option<Value>, Failure> {
    let (provider, model) = (line.get("provider"), line.get("model"));
    if provider.is_some() != model.is_some() {
        return Err(Failure::new("--provider and --model go together."));
    }
    let (Some(provider), Some(model)) = (provider, model) else {
        if line.all("option").next().is_some() {
            return Err(Failure::new("--option needs --provider and --model."));
        }
        return Ok(None);
    };
    let mut ids = Vec::new();
    let mut options = Vec::new();
    for entry in line.all("option") {
        let (id, value) = entry.split_once('=').unwrap_or(("", ""));
        let (id, value) = (talia_prims::js::trim(id), talia_prims::js::trim(value));
        if id.is_empty() || value.is_empty() {
            return Err(Failure::new(format!("--option '{entry}' is not id=value.")));
        }
        if ids.contains(&id) {
            return Err(Failure::new(format!(
                "--option {id} is given more than once."
            )));
        }
        ids.push(id);
        let value = match value {
            "true" => Value::Bool(true),
            "false" => Value::Bool(false),
            value => Value::from(value),
        };
        options.push(json!({ "id": id, "value": value }));
    }
    let mut selection = json!({ "instanceId": provider, "model": model });
    if !options.is_empty()
        && let Some(selection) = selection.as_object_mut()
    {
        selection.insert("options".to_owned(), Value::Array(options));
    }
    Ok(Some(selection))
}

/// The first line of a message, cut at a grapheme to at most 80 UTF-16 units.
fn title_from(message: &str) -> String {
    use unicode_segmentation::UnicodeSegmentation as _;
    let trimmed = talia_prims::js::trim(message);
    let first = trimmed
        .split(['\r', '\n', '\u{2028}', '\u{2029}'])
        .next()
        .unwrap_or_default();
    let first = talia_prims::js::trim(first);
    let units = |text: &str| text.encode_utf16().count();
    if units(first) <= TITLE_MAX_CHARS {
        return first.to_owned();
    }
    let mut kept: Vec<&str> = Vec::new();
    let mut length = 0;
    let mut next = "";
    for segment in first.graphemes(true) {
        if length + units(segment) > TITLE_MAX_CHARS - 1 {
            next = segment;
            break;
        }
        kept.push(segment);
        length += units(segment);
    }
    // Some marks, such as Myanmar vowel signs, start their own grapheme; never
    // cut one off its letter.
    let mark = regex::Regex::new(r"^\p{M}").ok();
    let marked = |text: &str| mark.as_ref().is_some_and(|mark| mark.is_match(text));
    while !kept.is_empty() && marked(next) {
        next = kept.pop().unwrap_or_default();
    }
    format!("{}…", kept.concat().trim_end())
}

fn start(line: &Line, around: &Around) -> Result<Start, Failure> {
    let message = read_message(line.argument(1))?;
    let output_schema = output_schema(line, around)?;
    let worktree = match (line.get("worktree"), line.get("branch")) {
        (None, Some(_)) => {
            return Err(Failure::new("--branch needs --worktree <base-ref>."));
        }
        (None, None) => None,
        (Some(base), branch) => {
            let mut strategy = json!({ "type": "worktree", "baseRef": base });
            if let (Some(branch), Some(strategy)) = (branch, strategy.as_object_mut()) {
                strategy.insert("branch".to_owned(), branch.into());
            }
            Some(strategy)
        }
    };
    let model = model_selection(line)?;
    let title = line.get("title");
    // A title read off a `/compact` message was not chosen, so the next real
    // message names the thread.
    let maintenance =
        ["/compact", "/logout"].contains(&talia_prims::js::trim(&message).to_lowercase().as_str());
    let generate = line.switch("generate-title") || title.is_none() && maintenance;
    let title = title.map_or_else(|| title_from(&message), str::to_owned);
    let title = talia_prims::js::trim(&title);
    if title.is_empty() {
        return Err(Failure::new("The title is empty."));
    }
    let mut launch = Map::new();
    launch.insert("title".to_owned(), title.into());
    if generate {
        launch.insert("generateTitle".to_owned(), true.into());
    }
    launch.insert("message".to_owned(), message.into());
    if let Some(schema) = output_schema {
        launch.insert("outputSchema".to_owned(), schema);
    }
    if let Some(strategy) = worktree {
        launch.insert("workspaceStrategy".to_owned(), strategy);
    }
    if let Some(model) = model {
        launch.insert("modelSelection".to_owned(), model);
    }
    Ok(Start {
        project: line.argument(0).to_owned(),
        launch,
    })
}

fn request(line: &Line, around: &Around) -> Result<Request, Failure> {
    Ok(match line.path.get(1).copied() {
        Some("list") => Request::List {
            project: line.get("project").unwrap_or(".").to_owned(),
        },
        Some("start") => Request::Start(start(line, around)?),
        Some("send") => {
            let thread = thread_id(line.argument(0))?;
            let message = read_message(line.argument(1))?;
            Request::Send(Send {
                thread,
                message,
                output_schema: output_schema(line, around)?,
            })
        }
        Some("show") => Request::Show {
            thread: thread_id(line.argument(0))?,
            messages: line
                .get("messages")
                .and_then(|count| count.trim().parse().ok())
                .unwrap_or(10),
        },
        Some("configure") => Request::Configure {
            thread: thread_id(line.argument(0))?,
            model: model_selection(line)?,
        },
        _ => return Err(Failure::new("This command is not available yet.")),
    })
}

/// `withThreadTools`: `work` with the tools of the server that runs on the
/// data, in a session that names itself `label` and ends afterwards.
pub(crate) async fn with_tools<T>(
    around: &Around,
    base_dir: Option<&str>,
    label: &str,
    work: impl AsyncFnOnce(&mut Tools<'_>) -> Result<T, Failure>,
) -> Result<T, Failure> {
    let base_dir = server::data_dir(around, base_dir)?;
    let Some(running) = server::running(&base_dir) else {
        return Err(Failure::new(format!(
            "No running talia server uses {}. Start talia, then retry.",
            base_dir.display()
        )));
    };
    let origin = running.origin;
    let purpose = Purpose::Agent(label);
    server::signed_in(around, &base_dir, purpose, |token, mut stop| async move {
        let clock = Arc::clone(&around.env.clock);
        let opened = Session::open(clock, origin.clone(), &token, "talia-thread-cli");
        let opened = async {
            opened.await.map_err(|error| {
                Failure::new(format!(
                    "Could not reach the talia server at {origin}. {}",
                    error.message
                ))
            })
        };
        let session = stop.or(opened).await?;
        let mut tools = Tools { session, around };
        // The session is closed also after a signal.
        let outcome = stop.or(work(&mut tools)).await;
        tools.session.end().await;
        outcome
    })
    .await
}

pub(crate) async fn run(line: &Line, around: &Around) -> Result<(), Failure> {
    let request = request(line, around)?;
    let label = "talia thread cli";
    with_tools(around, line.get("base-dir"), label, async |tools| {
        answer(tools, line, request).await
    })
    .await
}

async fn answer(tools: &mut Tools<'_>, line: &Line, request: Request) -> Result<(), Failure> {
    let as_json = line.switch("json");
    let wait = line.switch("wait");
    match request {
        Request::List { project } => read::list(tools, &project, as_json).await,
        Request::Start(start) => start_thread(tools, start, wait, as_json).await,
        Request::Send(send) => send_message(tools, send, wait, as_json).await,
        Request::Show { thread, messages } => read::show(tools, &thread, messages, as_json).await,
        Request::Configure { thread, model } => configure(tools, &thread, model, as_json).await,
    }
}

async fn start_thread(
    tools: &mut Tools<'_>,
    start: Start,
    wait_for_it: bool,
    as_json: bool,
) -> Result<(), Failure> {
    let project = project::resolve(tools, &start.project).await?;
    let mut arguments = Map::from_iter([("projectId".to_owned(), Value::from(project.id))]);
    arguments.extend(start.launch);
    let launched = tools
        .call("t3_thread_launch", Value::Object(arguments))
        .await?;
    let thread = text(&launched, "threadId").to_owned();
    let run = launched.get("runId").and_then(Value::as_str);
    if let Some(run) = run.filter(|_| wait_for_it) {
        if !as_json {
            crate::complain(&format!("Thread {thread}"));
        }
        return wait::finish(tools, &thread, run, as_json, true).await;
    }
    if as_json {
        // Upstream prints the three fields it reads of the answer.
        let kept: Map<String, Value> = ["threadId", "projectId", "runId"]
            .into_iter()
            .filter_map(|name| Some((name.to_owned(), launched.get(name)?.clone())))
            .collect();
        return print_json(&Value::Object(kept));
    }
    crate::print(&thread);
    Ok(())
}

async fn send_message(
    tools: &mut Tools<'_>,
    send: Send,
    wait_for_it: bool,
    as_json: bool,
) -> Result<(), Failure> {
    let thread = send.thread;
    // Work already running when this is sent is not this message's to wait for.
    let follow_wakes = wait_for_it && wait::idle(tools, &thread).await?;
    if let Some(request_id) = answer_question(tools, &thread, &send.message).await? {
        if wait_for_it {
            let read = tools
                .call(
                    "t3_thread_read",
                    json!({ "threadId": thread, "limit": 1, "runLimit": 1 }),
                )
                .await?;
            let detail = read.get("thread").cloned().unwrap_or_default();
            let run = detail
                .get("activeRunId")
                .and_then(Value::as_str)
                .or_else(|| detail.get("latestRunId").and_then(Value::as_str));
            if let Some(run) = run {
                return wait::finish(tools, &thread, run, as_json, follow_wakes).await;
            }
        }
        if as_json {
            return print_json(&json!({
                "threadId": thread,
                "requestId": request_id,
                "delivery": "answered",
            }));
        }
        crate::print("Answered.");
        return Ok(());
    }
    let mut arguments = json!({ "threadId": thread, "message": send.message, "mode": "queue" });
    if let (Some(schema), Some(arguments)) = (send.output_schema, arguments.as_object_mut()) {
        arguments.insert("outputSchema".to_owned(), schema);
    }
    let sent = tools.call("t3_thread_send", arguments).await?;
    if wait_for_it {
        let run = text(&sent, "runId").to_owned();
        return wait::finish(tools, &thread, &run, as_json, follow_wakes).await;
    }
    if as_json {
        return print_json(&sent);
    }
    crate::print(if text(&sent, "delivery") == "queued" {
        "Queued."
    } else {
        "Sent."
    });
    Ok(())
}

/// A fixed choice or checkbox named by the message, or the message itself when
/// the question takes any answer. A checkbox must be sent as a list so ACP
/// forms don't treat it as "Other".
fn message_answer(question: &Value, message: &str) -> Option<Value> {
    let multiple = question.get("multiSelect").and_then(Value::as_bool) == Some(true);
    let least = question.get("minSelections").and_then(Value::as_f64);
    if multiple && least.unwrap_or(1.0) > 1.0 {
        return None;
    }
    let custom = question.get("allowCustomAnswer").and_then(Value::as_bool) != Some(false);
    if custom && !multiple {
        return Some(message.into());
    }
    let options: Vec<(&str, &str)> = items(question, "options")
        .iter()
        .map(|option| {
            let label = text(option, "label");
            let value = option.get("value").and_then(Value::as_str);
            (label, value.unwrap_or(label))
        })
        .collect();
    // Provider values are exact: two options can differ only in whitespace.
    let exact = options.iter().any(|(_, value)| *value == message);
    let trimmed = talia_prims::js::trim(message);
    let mut named: Vec<&str> = Vec::new();
    if exact {
        named.push(message);
    } else {
        for (label, value) in &options {
            let names =
                talia_prims::js::trim(label) == trimmed || talia_prims::js::trim(value) == trimmed;
            if names && !named.contains(value) {
                named.push(value);
            }
        }
    }
    let unnamed = || custom.then(|| message.into());
    match named.as_slice() {
        [value] if multiple => Some(json!([value])),
        [value] => Some(Value::from(*value)),
        _ => unnamed(),
    }
}

/// A run waiting on a question never reaches a message queued behind it, so the
/// message answers the question instead, as the app's composer does.
async fn answer_question(
    tools: &mut Tools<'_>,
    thread: &str,
    message: &str,
) -> Result<Option<String>, Failure> {
    let listed = tools
        .call(
            "t3_pending_request",
            json!({ "action": "list", "threadId": thread }),
        )
        .await?;
    let requests = items(&listed, "requestIds");
    let Some(request) = requests.first().and_then(Value::as_str) else {
        return Ok(None);
    };
    let too_many = |count: usize| {
        Failure::new(format!(
            "Thread {thread} is waiting on {count} questions. Answer them in talia."
        ))
    };
    if requests.len() > 1 {
        return Err(too_many(requests.len()));
    }
    let read = tools
        .call(
            "t3_pending_request",
            json!({ "action": "read", "threadId": thread, "requestId": request }),
        )
        .await?;
    let questions = items(&read, "questions");
    if questions.len() > 1 {
        return Err(too_many(questions.len()));
    }
    let mut answers = Map::new();
    for question in questions {
        let Some(answer) = message_answer(question, message) else {
            return Err(Failure::new(format!(
                "Thread {thread} is waiting on a question this message does not answer. Answer it in talia."
            )));
        };
        answers.insert(text(question, "id").to_owned(), answer);
    }
    tools
        .call(
            "t3_pending_request",
            json!({
                "action": "respond",
                "threadId": thread,
                "requestId": request,
                "answers": answers,
            }),
        )
        .await?;
    Ok(Some(request.to_owned()))
}

async fn configure(
    tools: &mut Tools<'_>,
    thread: &str,
    model: Option<Value>,
    as_json: bool,
) -> Result<(), Failure> {
    if let Some(model) = model {
        tools
            .call(
                "t3_thread_configure",
                json!({ "threadId": thread, "modelSelection": model }),
            )
            .await?;
    }
    let configured = tools
        .call("t3_thread_configure", json!({ "threadId": thread }))
        .await?;
    let selection = configured
        .get("modelSelection")
        .cloned()
        .unwrap_or_default();
    if as_json {
        return print_json(&selection);
    }
    let mut parts = vec![format!(
        "{}/{}",
        text(&selection, "instanceId"),
        text(&selection, "model")
    )];
    for option in items(&selection, "options") {
        let value = match option.get("value") {
            Some(Value::String(value)) => value.clone(),
            Some(value) => value.to_string(),
            None => String::new(),
        };
        parts.push(format!("{}={value}", text(option, "id")));
    }
    crate::print(&parts.join("  "));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_first_line_is_cut_at_a_grapheme() {
        assert_eq!(title_from("  Fix it \nand more"), "Fix it");
        let long = "x".repeat(81);
        assert_eq!(title_from(&long), format!("{}…", "x".repeat(79)));
        // A family is one grapheme of 11 units: it does not fit after 70.
        let family = "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}\u{200d}\u{1f466}";
        let message = format!("{} {family}tail", "y".repeat(70));
        assert_eq!(title_from(&message), format!("{}…", "y".repeat(70)));
    }

    #[test]
    fn a_fixed_choice_is_named_by_its_label_or_value() {
        let question = json!({
            "id": "q",
            "options": [{ "label": "Yes, do it", "value": "yes" }, { "label": "no" }],
            "allowCustomAnswer": false,
        });
        assert_eq!(
            message_answer(&question, " Yes, do it "),
            Some(json!("yes"))
        );
        assert_eq!(message_answer(&question, "no"), Some(json!("no")));
        assert_eq!(message_answer(&question, "maybe"), None);
    }
}
