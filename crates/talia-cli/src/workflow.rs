//! `talia workflow …` (`cli/workflow.ts`): the runs of the running server's
//! workflows, over its `t3_workflow` tool.

use serde_json::{Map, Value, json};

use crate::Around;
use crate::access_text::plain;
use crate::failure::Failure;
use crate::spec::Line;
use crate::thread::{Tools, items, print_json, text, with_tools};

const LABEL: &str = "talia thread cli";
const TOOL: &str = "t3_workflow";

/// A command's own words, read and checked before the server is asked.
enum Request {
    Start(Map<String, Value>),
    List(Map<String, Value>),
    Show(String),
    Steer {
        action: &'static str,
        run: String,
        reason: Option<String>,
    },
    Signal(Map<String, Value>),
    Withdraw {
        arguments: Map<String, Value>,
        run: String,
        wait: String,
    },
    Questions(Map<String, Value>),
    Hooks,
    Store(Map<String, Value>),
    Set {
        key: String,
        value: Value,
    },
    Delete(String),
}

fn action(name: &str) -> Map<String, Value> {
    let mut arguments = Map::new();
    arguments.insert("action".to_owned(), json!(name));
    arguments
}

/// Adds the flags that were given, under the names the tool knows them by.
fn pass(line: &Line, into: &mut Map<String, Value>, flags: &[(&str, &str)]) {
    for (flag, name) in flags {
        if let Some(value) = line.get(flag) {
            into.insert((*name).to_owned(), json!(value));
        }
    }
}

fn json_argument(argument: &str, what: &str) -> Result<Value, Failure> {
    talia_json::from_str(argument).map_err(|_| Failure::new(format!("{what} is not valid JSON.")))
}

fn request(line: &Line) -> Result<Request, Failure> {
    let first = || line.argument(0).to_owned();
    Ok(
        match (line.path.get(1).copied(), line.path.get(2).copied()) {
            (Some("start"), _) => {
                let input = json_argument(line.get("input").unwrap_or("{}"), "--input")?;
                let key = line.get("key").unwrap_or_default();
                if talia_prims::js::trim(key).is_empty() {
                    return Err(Failure::new("--key cannot be blank."));
                }
                let mut arguments = action("start");
                arguments.insert("workflow".to_owned(), json!(first()));
                arguments.insert("input".to_owned(), input);
                arguments.insert("idempotencyKey".to_owned(), json!(key));
                Request::Start(arguments)
            }
            (Some("list"), _) => {
                let mut arguments = action("list");
                pass(
                    line,
                    &mut arguments,
                    &[("status", "status"), ("tag", "tag"), ("subject", "subject")],
                );
                if let Some(limit) = line
                    .get("limit")
                    .and_then(|limit| talia_prims::js::trim(limit).parse::<u32>().ok())
                {
                    arguments.insert("limit".to_owned(), json!(limit));
                }
                pass(line, &mut arguments, &[("before", "before")]);
                Request::List(arguments)
            }
            (Some("show"), _) => Request::Show(first()),
            (Some("resume"), _) => Request::Steer {
                action: "resume",
                run: first(),
                reason: None,
            },
            (Some("cancel"), _) => Request::Steer {
                action: "cancel",
                run: first(),
                reason: line.get("reason").map(str::to_owned),
            },
            (Some("signal"), _) => Request::Signal(signal(line)?),
            (Some("withdraw"), _) => {
                let mut arguments = action("withdraw");
                pass(
                    line,
                    &mut arguments,
                    &[("run", "runId"), ("wait", "wait"), ("reason", "reason")],
                );
                Request::Withdraw {
                    arguments,
                    run: line.get("run").unwrap_or_default().to_owned(),
                    wait: line.get("wait").unwrap_or_default().to_owned(),
                }
            }
            (Some("questions"), _) => {
                let mut arguments = action("questions");
                pass(line, &mut arguments, &[("kind", "kind")]);
                Request::Questions(arguments)
            }
            (Some("hooks"), _) => Request::Hooks,
            (Some("store"), Some("list")) => {
                let mut arguments = action("store");
                let prefix = line.argument(0);
                if !prefix.is_empty() {
                    arguments.insert("key".to_owned(), json!(prefix));
                }
                Request::Store(arguments)
            }
            (Some("store"), Some("set")) => Request::Set {
                key: first(),
                value: json_argument(line.argument(1), "The value")?,
            },
            (Some("store"), Some("delete")) => Request::Delete(first()),
            _ => return Err(Failure::new("This command is not available yet.")),
        },
    )
}

/// A signal is addressed by its run and wait, or by workflow and channel.
fn signal(line: &Line) -> Result<Map<String, Value>, Failure> {
    let value = json_argument(line.argument(0), "The value")?;
    let has = |flag| line.get(flag).is_some();
    let by_run = has("run") || has("wait");
    let by_channel = has("workflow") || has("channel");
    if by_run && by_channel {
        return Err(Failure::new(
            "Address a signal with --run and --wait, or with --workflow and --channel, not both.",
        ));
    }
    if !(has("run") && has("wait")) && !(has("workflow") && has("channel")) {
        return Err(Failure::new(
            "Address a signal with --run and --wait, or with --workflow and --channel.",
        ));
    }
    let mut arguments = action("signal");
    arguments.insert("value".to_owned(), value);
    pass(
        line,
        &mut arguments,
        &[
            ("run", "runId"),
            ("wait", "wait"),
            ("workflow", "workflow"),
            ("channel", "channel"),
            ("id", "signalId"),
        ],
    );
    Ok(arguments)
}

pub(crate) async fn run(line: &Line, around: &Around) -> Result<(), Failure> {
    let request = request(line)?;
    let base_dir = line.get("base-dir");
    let json = line.switch("json");
    // An agent answers through this command, so its answer is named after its
    // thread.
    let mut label = LABEL.to_owned();
    if let Request::Signal(_) = request {
        let thread = around.thread.as_deref().map(talia_prims::js::trim);
        let title = match thread.filter(|thread| !thread.is_empty()) {
            Some(thread) => with_tools(around, base_dir, LABEL, async |tools| {
                let arguments = json!({ "threadId": thread, "limit": 1, "runLimit": 1 });
                tools.call("t3_thread_read", arguments).await
            })
            .await
            .ok()
            .and_then(|read| {
                let title = read.pointer("/thread/title")?.as_str()?;
                Some(talia_prims::js::trim(title).to_owned())
            }),
            None => None,
        };
        label = title
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| "talia workflow signal".to_owned());
    }
    with_tools(around, base_dir, &label, async |tools| {
        answer(tools, request, json).await
    })
    .await
    .map_err(|mut failure| {
        // A refusal can quote what the workflow wrote.
        let message = with_our_folder(&failure.message);
        let lines: Vec<String> = message.split('\n').map(plain).collect();
        failure.message = lines.join("\n");
        failure
    })
}

/// The server says upstream's words, whose folder is not talia's: who follows
/// them here would edit the settings of T3 Code.
fn with_our_folder(message: &str) -> String {
    message
        .replace(
            "in its T3 home (~/.t3 by default)",
            "in its data directory (~/.talia by default)",
        )
        .replace("of its T3 home", "of its data directory")
}

/// [`text`], safe for a terminal: workflows and agents write these.
fn shown(value: &Value, name: &str) -> String {
    plain(text(value, name))
}

/// JSON in the text output. The writer leaves DEL and the C1 controls as they
/// are; escaped, the value is the same and the terminal is safe.
fn safe_json(value: &Value) -> Result<String, Failure> {
    let written = talia_json::to_string(value).map_err(|error| Failure::new(error.to_string()))?;
    let mut safe = String::with_capacity(written.len());
    for c in written.chars() {
        if c.is_control() {
            safe.push_str(&format!("\\u{:04x}", u32::from(c)));
        } else {
            safe.push(c);
        }
    }
    Ok(safe)
}

fn print_safe_json(value: &Value) -> Result<(), Failure> {
    crate::print(&safe_json(value)?);
    Ok(())
}

async fn call(tools: &mut Tools<'_>, arguments: Map<String, Value>) -> Result<Value, Failure> {
    tools.call(TOOL, Value::Object(arguments)).await
}

async fn answer(tools: &mut Tools<'_>, request: Request, json: bool) -> Result<(), Failure> {
    match request {
        Request::Start(arguments) => {
            let started = call(tools, arguments).await?;
            print_run(&started, json)
        }
        Request::List(arguments) => {
            let every = arguments.contains_key("status");
            let found = call(tools, arguments).await?;
            print_runs(&found, every, json)
        }
        Request::Show(run) => print_run(&read(tools, &run).await?, json),
        Request::Steer {
            action: name,
            run,
            reason,
        } => {
            let before = read(tools, &run).await?;
            if let Some(why) = no_change(name, &before) {
                // Stderr, so `--json` output stays the run alone.
                crate::complain(&why);
                return print_run(&before, json);
            }
            let mut arguments = action(name);
            arguments.insert("runId".to_owned(), json!(run));
            if let Some(reason) = reason {
                arguments.insert("reason".to_owned(), json!(reason));
            }
            let after = call(tools, arguments).await?;
            print_run(&after, json)
        }
        Request::Signal(arguments) => {
            let sent = call(tools, arguments).await?;
            crate::print(if sent["alreadyDelivered"] == true {
                "Already delivered."
            } else if sent["delivery"] == "delivered" {
                "Delivered."
            } else {
                "Kept until a run waits for it."
            });
            Ok(())
        }
        Request::Withdraw {
            arguments,
            run,
            wait,
        } => {
            let mut found = call(tools, arguments).await?;
            let withdrawal = found
                .as_object_mut()
                .and_then(|found| found.shift_remove("withdrawal"));
            if withdrawal.is_some_and(|withdrawal| withdrawal == "not_open") {
                crate::complain(&format!(
                    "Run {run} has no open question \"{wait}\"; nothing to withdraw."
                ));
            }
            print_run(&found, json)
        }
        Request::Questions(arguments) => {
            let found = call(tools, arguments).await?;
            if json {
                return print_json(&found["questions"]);
            }
            for question in items(&found, "questions") {
                let line = [
                    shown(question, "runId"),
                    shown(question, "name"),
                    shown(question, "kind"),
                ];
                crate::print(talia_prims::js::trim_end(&line.join("  ")));
                print_safe_json(&question["request"])?;
            }
            Ok(())
        }
        Request::Hooks => {
            let found = call(tools, action("hooks")).await?;
            if json {
                return print_json(&found["hooks"]);
            }
            for hook in items(&found, "hooks") {
                crate::print(&format!(
                    "{}  {}  {}",
                    shown(hook, "workflow"),
                    shown(hook, "name"),
                    shown(hook, "path")
                ));
            }
            Ok(())
        }
        Request::Store(arguments) => {
            let found = call(tools, arguments).await?;
            if json {
                return print_json(&found["entries"]);
            }
            for entry in items(&found, "entries") {
                crate::print(&shown(entry, "key"));
                print_safe_json(&entry["value"])?;
            }
            Ok(())
        }
        Request::Set { key, value } => {
            let mut arguments = action("store_set");
            arguments.insert("key".to_owned(), json!(key));
            arguments.insert("value".to_owned(), value);
            call(tools, arguments).await?;
            crate::print(&format!("Set {key}."));
            Ok(())
        }
        Request::Delete(key) => {
            let mut arguments = action("store_delete");
            arguments.insert("key".to_owned(), json!(key));
            call(tools, arguments).await?;
            crate::print(&format!("Deleted {key}."));
            Ok(())
        }
    }
}

async fn read(tools: &mut Tools<'_>, run: &str) -> Result<Value, Failure> {
    let mut arguments = action("read");
    arguments.insert("runId".to_owned(), json!(run));
    call(tools, arguments).await
}

/// Why `action` would leave the run as it is.
fn no_change(action: &str, found: &Value) -> Option<String> {
    let run = &found["run"];
    let (id, status) = (shown(run, "runId"), shown(run, "status"));
    if action == "cancel" {
        let ended = !run["endedAt"].is_null();
        return ended.then(|| format!("Run {id} is {status}; nothing to cancel."));
    }
    (status != "paused").then(|| format!("Run {id} is {status}; nothing to resume."))
}

/// `runId  status  workflow  title  detail`.
fn run_line(run: &Value) -> String {
    let line = format!(
        "{}  {:<9}  {}  {}  {}",
        shown(run, "runId"),
        shown(run, "status"),
        shown(run, "workflow"),
        shown(run, "title"),
        shown(run, "detail")
    );
    talia_prims::js::trim_end(&line).to_owned()
}

fn step_line(step: &Value) -> String {
    let mut line = format!(
        "  {:<9}  {:<5}  {}",
        shown(step, "status"),
        shown(step, "kind"),
        shown(step, "name")
    );
    let attempts = step["attempts"].as_i64().unwrap_or_default();
    if attempts > 1 {
        line.push_str(&format!("  ({attempts} tries)"));
    }
    if let Some(environment) = step["environmentId"].as_str() {
        line.push_str(&format!("  in {}", plain(environment)));
    }
    if let Some(detail) = step["detail"].as_str() {
        line.push_str(&format!("  {}", plain(detail)));
    }
    line
}

fn print_run(found: &Value, json: bool) -> Result<(), Failure> {
    if json {
        return print_json(found);
    }
    crate::print(&run_line(&found["run"]));
    for step in items(found, "steps") {
        crate::print(&step_line(step));
    }
    let result = &found["run"]["result"];
    if result.is_null() {
        Ok(())
    } else {
        print_safe_json(result)
    }
}

/// `every` is true when a status was asked for.
fn print_runs(found: &Value, every: bool, json: bool) -> Result<(), Failure> {
    let runs = items(found, "runs");
    if found["more"] == true
        && let Some(last) = runs.last()
    {
        crate::complain(&format!(
            "More runs follow: pass --before {} for the next page.",
            shown(last, "runId")
        ));
    }
    // A workflow skips what was never its to do, and that is most of what a
    // trigger brings.
    let listed: Vec<&Value> = runs
        .iter()
        .filter(|run| every || run["status"] != "skipped" || !run["parentRunId"].is_null())
        .collect();
    if json {
        let listed = Value::Array(listed.into_iter().cloned().collect());
        return print_json(&listed);
    }
    for run in listed {
        crate::print(&run_line(run));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With the server's own source, so that a sentence that changes there is
    /// not printed with the wrong folder again.
    #[test]
    fn a_refusal_names_the_folder_of_talia() {
        let sentences = include_str!("../../talia-workflows/src/error.rs");
        let shown = with_our_folder(sentences);
        assert!(
            shown.contains("userdata/settings.json in its data directory (~/.talia by default).")
        );
        assert!(shown.contains("to the workflows folder of its data directory."));
        assert!(!shown.contains("T3 home") && !shown.contains("~/.t3"));
    }

    #[test]
    fn what_a_workflow_wrote_cannot_steer_the_terminal() {
        let run = json!({
            "runId": "r", "status": "paused", "workflow": "ship",
            "title": "Ship\u{1b}[2J", "detail": "one\nr2  completed"
        });
        assert_eq!(
            run_line(&run),
            "r  paused     ship  Ship\u{fffd}[2J  one\u{fffd}r2  completed"
        );
        let step = json!({ "status": "failed", "kind": "step", "name": "a\rb" });
        assert_eq!(step_line(&step), "  failed     step   a\u{fffd}b");
        let value = json!({ "answer": "\u{9b}2J\u{7f}\n" });
        let written = safe_json(&value).expect("JSON");
        assert_eq!(written, r#"{"answer":"\u009b2J\u007f\n"}"#);
        assert_eq!(talia_json::from_str::<Value>(&written).ok(), Some(value));
    }

    #[test]
    fn a_run_and_its_steps_are_one_line_each() {
        let run = json!({
            "runId": "run-1", "status": "paused", "workflow": "ship", "title": "Ship it",
            "detail": null
        });
        assert_eq!(run_line(&run), "run-1  paused     ship  Ship it");
        let step = json!({
            "status": "failed", "kind": "step", "name": "build", "attempts": 2,
            "environmentId": "box", "detail": "exit 1"
        });
        assert_eq!(
            step_line(&step),
            "  failed     step   build  (2 tries)  in box  exit 1"
        );
        let found = json!({ "run": run });
        assert_eq!(no_change("resume", &found), None);
        assert_eq!(
            no_change(
                "cancel",
                &json!({ "run": { "runId": "r", "status": "stopped", "endedAt": "x" } })
            ),
            Some("Run r is stopped; nothing to cancel.".to_owned())
        );
    }
}
