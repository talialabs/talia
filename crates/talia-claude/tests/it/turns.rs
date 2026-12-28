//! Whole turns, compared with `tests/fixtures/turns.json`: how the CLI is
//! started, every line it is sent, and the order of the events.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use indexmap::IndexMap;
use serde_json::{Map, Value, json};
use talia_agent_scope::AgentScopes;
use talia_agent_scope::scripted::{Scripted, Unit};
use talia_claude::ClaudeModels;
use talia_claude::models::Place;
use talia_claude::online::ManifestSource;
use talia_claude_cli::fake::{Script, Step};
use talia_kernel::{ReadError, Reads, RecordFilter};
use talia_model::{
    ProviderThread, RecordField, Thread, ThreadId, ThreadRecords, TurnItem, TurnItemId,
};
use talia_prims::{ManualClock, SystemClock, SystemRandom, Uuids};
use talia_provider::{
    AdapterError, AwaitTasks, PreparedCompaction, ResumeThread, USER_ACTION_INSTRUCTIONS,
    UnmatchedTasks,
};

use crate::session::{ENDED, SHOWN, Scripts, Session, Setup, read, soon, summaries, summary};

/// Opened once what happens during a turn has happened.
const ACTED: &str = "acted";
/// Opened when the server has started the turn that Claude began by itself.
const STARTED: &str = "started";

/// Answers as the oracle's fake did, in the order upstream asked.
fn script(run: &Value, play: &Value) -> Script {
    let mut prompts = play.as_array().into_iter().flatten();
    // The pin does not ask what fills the window; the redesign does.
    let mut script = Script::new().answering("get_context_usage", json!({}));
    let mut asked = 0;
    let mut after_interrupt: Option<&Value> = None;
    let mut after_move: Option<&Value> = None;
    // What follows each sleep, until the line that the fake wrote on waking,
    // and what the test waits for in its place.
    let mut after_sleep: VecDeque<(&str, Vec<Step>)> = VecDeque::new();
    let mut refused: Vec<&str> = Vec::new();
    // `precomputeCompactionEnabled`, as `get_settings` tells it once it was set.
    let mut precompute = Value::Null;
    for (index, line) in run["lines"].as_array().unwrap().iter().enumerate() {
        if line["type"] == "control_request" {
            let name = format!("request {index}");
            let subtype = line["request"]["subtype"].as_str().unwrap();
            script = script.expect_request(subtype, &name);
            let set = &line["request"]["settings"]["precomputeCompactionEnabled"];
            if !set.is_null() {
                precompute = set.clone();
            }
            script = if refused.contains(&subtype) {
                let error = "Refused".to_owned();
                script.step(Step::ReplyError { to: name, error })
            } else if subtype == "get_settings" {
                let effective = json!({ "precomputeCompactionEnabled": precompute });
                script.reply(&name, json!({ "effective": effective }))
            } else {
                script.reply(&name, json!({}))
            };
            let said = match subtype {
                "interrupt" => after_interrupt.take(),
                "background_tasks" => after_move.take(),
                _ => None,
            };
            if let Some(said) = said {
                let said = said.as_array();
                for message in said.into_iter().flatten() {
                    script = script.send(message.clone());
                }
            }
            continue;
        }
        if line["type"] == "control_response" {
            continue;
        }
        if line["type"] == "woke" {
            let (gate, mut steps) = after_sleep.pop_front().unwrap();
            script = script.step(Step::Wait(gate.to_owned()));
            script.steps.append(&mut steps);
            continue;
        }
        script = script.step(Step::Expect {
            pattern: json!({"type": "user"}),
            save: Some("prompt".to_owned()),
        });
        let mut sleeps = false;
        for step in prompts
            .next()
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if step.get("sleep").is_some() {
                // A second sleep in one answer gives the server the time to
                // start the turn that Claude began.
                let gate = if sleeps { STARTED } else { ACTED };
                sleeps = true;
                after_sleep.push_back((gate, Vec::new()));
                continue;
            }
            if let Some(messages) = step.get("moved") {
                after_move = Some(messages);
                continue;
            }
            if let Some(subtype) = step.get("refuse") {
                refused.push(subtype.as_str().unwrap());
                continue;
            }
            if let Some(messages) = step.get("interrupted") {
                after_interrupt = Some(messages);
                continue;
            }
            let steps = match after_sleep.back_mut() {
                Some((_, segment)) if sleeps => segment,
                _ => &mut script.steps,
            };
            let next = if let Some(request) = step.get("ask") {
                // A question is answered beside the messages, which may not
                // have ended the turn yet. Claude takes a moment here.
                if sleeps {
                    steps.push(Step::Wait(ENDED.to_owned()));
                }
                let id = format!("ask-{asked}");
                asked += 1;
                steps.extend(Script::new().ask(&id, request.clone()).steps);
                if step["wait"] == false {
                    Script::new().step(Step::Wait(SHOWN.to_owned()))
                } else {
                    Script::new().expect_answer(&id)
                }
            } else if let Some(number) = step.get("withdraw") {
                let id = format!("ask-{number}");
                Script::new().send(json!({"type": "control_cancel_request", "request_id": id}))
            } else if let Some(code) = step.get("exit") {
                Script::new().step(Step::Exit(i32::try_from(code.as_i64().unwrap()).unwrap()))
            } else if step.get("kill").is_some() {
                Script::new().step(Step::Crash(9))
            } else if let Some(text) = step.get("stderr") {
                Script::new().step(Step::Stderr(text.as_str().unwrap().to_owned()))
            } else {
                Script::new().send(step.clone())
            };
            steps.extend(next.steps);
        }
    }
    script
}

/// Replaces the case's directory, and each random id by its number.
struct Stable {
    dir: String,
    ids: Vec<String>,
    uuid: regex::Regex,
}

impl Stable {
    fn walk(&mut self, value: &Value) -> Value {
        match value {
            Value::String(text) => {
                let text = text.replace(&self.dir, "<dir>");
                let ids = &mut self.ids;
                let numbered = self.uuid.replace_all(&text, |found: &regex::Captures<'_>| {
                    let at = ids.iter().position(|id| *id == found[0]);
                    let at = at.unwrap_or_else(|| {
                        ids.push(found[0].to_owned());
                        ids.len() - 1
                    });
                    format!("<id {at}>")
                });
                json!(numbered)
            }
            Value::Array(items) => items.iter().map(|item| self.walk(item)).collect(),
            Value::Object(fields) => {
                let fields = fields.iter();
                let fields = fields.map(|(key, item)| (key.clone(), self.walk(item)));
                Value::Object(fields.collect::<Map<_, _>>())
            }
            other => other.clone(),
        }
    }
}

/// The recording, with what upstream tells its agent in talia's names. What
/// is shown and stored stays as it is.
fn recorded_turns() -> Vec<Value> {
    let turns = include_str!("../fixtures/turns.json");
    let mut cases: Vec<Value> = serde_json::from_str(turns).unwrap();
    for run in cases
        .iter_mut()
        .flat_map(|case| case["runs"].as_array_mut().unwrap())
    {
        talia_agent_names::texts(&mut run["argv"]);
        for line in run["lines"].as_array_mut().unwrap() {
            if let Some(prompt) = line.pointer_mut("/request/appendSystemPrompt") {
                talia_agent_names::texts(prompt);
            }
            if let Some(Value::Object(servers)) = line.pointer_mut("/request/servers")
                && let Some(own) = servers.shift_remove("t3-code")
            {
                servers.insert("talia".to_owned(), own);
            }
        }
    }
    cases
}

/// The arguments without what talia forbids beside upstream: whoever took the
/// old name of its server.
fn without_own_settings<A: AsRef<std::ffi::OsStr>>(args: &[A]) -> Vec<String> {
    let own = json!({ "serverName": "t3-code" });
    let mut kept: Vec<String> = Vec::new();
    for arg in args {
        let arg = arg.as_ref().to_str().unwrap();
        if kept.last().is_none_or(|flag| flag != "--settings") {
            kept.push(arg.to_owned());
            continue;
        }
        let mut settings: Map<String, Value> = serde_json::from_str(arg).unwrap();
        if let Some(Value::Array(denied)) = settings.get_mut("deniedMcpServers") {
            denied.retain(|server| *server != own);
            if denied.is_empty() {
                settings.shift_remove("deniedMcpServers");
            }
        }
        match settings.is_empty() {
            true => drop(kept.pop()),
            false => kept.push(talia_json::stringify(&Value::Object(settings))),
        }
    }
    kept
}

/// The lines as text, because the order of the keys counts too.
fn readable(run: &Value) -> String {
    let mut text = String::new();
    for part in ["argv", "lines"] {
        let items = run[part].as_array().unwrap().iter();
        for item in items.filter(|item| item["type"] != "woke") {
            text += &format!("{part} {item}\n");
        }
    }
    format!("{text}cwd {}\nenv {:#}\n", run["cwd"], run["env"])
}

/// What a person is asked and what became of it, and how a compaction went.
fn is_card(event: &Value) -> bool {
    let kind = [&event["turnItem"]["type"], &event["node"]["kind"]];
    let kind = kind.into_iter().find_map(Value::as_str);
    event["type"] == "runtime_request.updated"
        || matches!(
            kind,
            Some("approval_request" | "user_input_request" | "compaction")
        )
}

/// With the keys in order and without the times.
fn timeless(value: &Value) -> Value {
    let time = regex::Regex::new(r"^\d{4}-\d\d-\d\dT[\d:.]+Z$").unwrap();
    match value {
        Value::String(text) if time.is_match(text) => json!("<time>"),
        Value::Array(items) => items.iter().map(timeless).collect(),
        Value::Object(fields) => {
            let sorted: std::collections::BTreeMap<_, _> = fields
                .iter()
                .map(|(key, item)| (key.clone(), timeless(item)))
                .collect();
            json!(sorted)
        }
        other => other.clone(),
    }
}

fn events_of(outcome: &Value) -> String {
    let mut text = String::new();
    for (at, step) in outcome.as_array().unwrap().iter().enumerate() {
        for event in step["events"].as_array().unwrap() {
            text += &format!("step {at} {event}\n");
        }
        for card in step["cards"].as_array().into_iter().flatten() {
            text += &format!("step {at} card {}\n", timeless(card));
        }
        if step["offer"].is_object() {
            text += &format!("step {at} offer {}\n", timeless(&step["offer"]));
        }
        if let Some(prepared) = step.get("prepared") {
            text += &format!("step {at} prepared {}\n", timeless(prepared));
        }
        if let Some(applied) = step.get("applied") {
            for (key, value) in timeless(applied).as_object().into_iter().flatten() {
                if !value.is_null() && *value != json!([]) {
                    text += &format!("step {at} applied {key} {value}\n");
                }
            }
            text += &format!("step {at} applied is {}\n", !applied.is_null());
        }
        for row in step["rows"].as_array().into_iter().flatten() {
            text += &format!("step {at} row {}\n", timeless(row));
        }
        if let Some(copies) = step.get("copies") {
            text += &format!("step {at} copies {copies}\n");
        }
        for part in ["usage", "budgets", "commands"] {
            for value in step[part].as_array().into_iter().flatten() {
                text += &format!("step {at} {part} {}\n", timeless(value));
            }
        }
        for event in step["late"].as_array().into_iter().flatten() {
            text += &format!("step {at} late {event}\n");
        }
        if step["thread"].is_object() {
            let thread = timeless(&step["thread"]);
            for (key, value) in thread.as_object().unwrap() {
                // What is not there has its default in a record of talia's.
                if !value.is_null() && *value != json!([]) {
                    text += &format!("step {at} thread {key} {value}\n");
                }
            }
            text += &format!("step {at} files {}\n", step["files"]);
            text += &format!("step {at} copied {}\n", step["copied"]);
        }
        text += &format!("step {at} error {}\n", step["error"]);
    }
    text
}

async fn play(case: &Value) -> Result<(), String> {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().canonicalize().unwrap();
    for (name, content) in case["files"].as_object().into_iter().flatten() {
        let path = dir.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content.as_str().unwrap()).unwrap();
    }
    let scripts = Scripts::default();
    let runs = case["runs"].as_array().unwrap();
    for (at, run) in runs.iter().enumerate() {
        scripts.push(script(run, &case["play"][at]));
    }
    let mut config = case.get("settings").cloned().unwrap_or(json!({}));
    if case["installed"] == true {
        install(&dir, "1");
        config["binaryPath"] = json!(dir.join("claude"));
    }
    let mut environment: std::collections::BTreeMap<String, String> =
        serde_json::from_value(case.get("environment").cloned().unwrap_or(json!({}))).unwrap();
    // The build of Claude for macOS does not look at `TMPDIR`, where the
    // recorded scripts write what a command prints.
    if cfg!(target_os = "macos")
        && let Some(folder) = environment.get("TMPDIR").cloned()
    {
        environment.insert("CLAUDE_CODE_TMPDIR".to_owned(), folder);
    }
    let setup = Setup {
        config,
        environment: environment.into_iter().collect(),
        selection: case["selection"].clone(),
        policy: case["policy"].clone(),
        title: case["title"].as_str().unwrap().to_owned(),
        mcp: case.get("mcp").cloned(),
        imported: None,
        suggestions: case["suggestions"] == true,
        background_compaction: case["backgroundCompaction"] == true,
        ..Setup::default()
    };
    let mut session = Session::open(&dir, setup, scripts.clone()).await;
    let expected = case["outcome"].as_array().unwrap();
    let mut outcome = Vec::new();
    let mut copy = Copy::default();
    for step in case["steps"].as_array().unwrap() {
        if let Some(restart) = step.get("restart") {
            let transcript = restart.get("transcript").and_then(Value::as_array);
            // What the closing of the session still says.
            close(&mut session, &mut outcome).await;
            match session.restart(transcript.map(Vec::as_slice)).await {
                Ok(next) => session = next,
                Err(error) => {
                    outcome.push(json!({"events": [], "error": reason(&error)}));
                    return compare(case, &dir, &scripts, &outcome);
                }
            }
            continue;
        }
        if step["update"] == true {
            install(&dir, "2");
            continue;
        }
        if let Some(mcp) = step.get("mcp") {
            session.set_mcp(mcp);
            continue;
        }
        let from = session.events.len();
        let mut offer = Value::Null;
        if step["turn"]["wakes"] == true {
            offer = session.offer().await;
            // Nothing the person does: what Claude asked is answered while
            // the server has no turn, which upstream gives 300 ms.
            if step["turn"]["during"] == json!([]) {
                session.answered().await;
            }
        }
        let mut compaction = Map::new();
        let result = if let Some(turn) = step.get("turn") {
            turn_of(&mut session, turn, from, case["takesTime"] == true).await
        } else if ["prepare", "apply", "discard"]
            .iter()
            .any(|it| step.get(it).is_some())
        {
            copy.act(&mut session, case, step, &mut compaction).await
        } else {
            act(&mut session, step).await
        };
        let count = expected
            .get(outcome.len())
            .map_or(0, |step| step["events"].as_array().unwrap().len());
        session.settle(from, count).await;
        let events = &session.events[from..];
        let cards: Vec<Value> = events
            .iter()
            .filter(|it| is_card(it))
            .map(timeless)
            .collect();
        let usage: Vec<&Value> = events
            .iter()
            .map(|event| &event["providerTurn"]["turnTokenUsage"])
            .filter(|usage| !usage.is_null())
            .collect();
        let budgets: Vec<Value> = events
            .iter()
            .filter(|_| case["budgets"] == true)
            .map(|event| &event["providerThread"]["nativeMetadata"])
            .filter(|metadata| metadata["claudeAttachmentBudget"].is_object())
            .map(|metadata| {
                let mut used = metadata["claudeAttachmentBudget"].clone();
                // The folder's name is as long as it likes.
                let counted = &case["pathsInBudget"];
                let of_step = counted.get(outcome.len()).or_else(|| counted.get(0));
                let paths = of_step.unwrap_or(counted).as_u64().unwrap_or(0);
                let bytes = used["bytesUsed"].as_u64().unwrap();
                used["bytesUsed"] =
                    json!(bytes.saturating_sub(paths * dir.as_os_str().len() as u64));
                if metadata["claudeDeliveredAppContext"].is_object() {
                    used["notes"] = metadata["claudeDeliveredAppContext"].clone();
                }
                used
            })
            .collect();
        let commands: Vec<Value> = events
            .iter()
            .filter(|_| case["commands"] == true)
            .map(|event| &event["turnItem"])
            .filter(|item| item["type"] == "command_execution")
            .map(|item| {
                let fields = ["status", "input", "output", "exitCode"];
                let kept = fields.iter().filter_map(|key| {
                    let value = item.get(key)?;
                    Some(((*key).to_owned(), value.clone()))
                });
                Value::Object(kept.collect())
            })
            .collect();
        let mut done = json!({
            "events": summaries(events), "cards": cards, "usage": usage, "budgets": budgets,
            "offer": offer, "commands": commands,
        });
        if step.get("fork").is_some() && result.is_ok() {
            done["copied"] = json!(session.messages_written());
        }
        if (step.get("rollback").is_some() || step.get("fork").is_some()) && result.is_ok() {
            done["thread"] = json!(session.thread);
            let files = case["files"].as_object().into_iter().flatten();
            let files = files.filter_map(|(name, _)| {
                let text = std::fs::read_to_string(dir.join(name)).ok()?;
                Some(json!([name, text]))
            });
            done["files"] = files.collect();
        }
        if case["backgroundCompaction"] == true {
            let files = std::fs::read_dir(session.transcripts());
            let files = files.into_iter().flatten().flatten();
            let transcripts = files.filter(|file| {
                let path = file.path();
                path.extension().is_some_and(|it| it == "jsonl")
            });
            done["copies"] = json!(transcripts.count());
        }
        for (key, value) in compaction {
            done[key] = value;
        }
        if let Err(error) = result {
            done["error"] = json!(reason(&error));
        }
        outcome.push(done);
    }
    // What follows an answer, such as a change of the model that waited for it.
    let all: usize = runs.iter().map(|run| sent_lines(run).count()).sum();
    let waits = async {
        while upstreams(scripts.played.lines(), runs).len() < all {
            tokio::task::yield_now().await;
        }
    };
    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), waits).await;
    close(&mut session, &mut outcome).await;
    compare(case, &dir, &scripts, &outcome)
}

/// Closes the session, and puts what it says then with the last step.
async fn close(session: &mut Session, outcome: &mut [Value]) {
    let from = session.events.len();
    session.runtime.close().await;
    session.rest().await;
    if session.events.len() > from {
        outcome.last_mut().unwrap()["late"] = json!(summaries(&session.events[from..]));
    }
}

/// The compaction in the background of a case.
#[derive(Default)]
struct Copy {
    prepared: Option<PreparedCompaction>,
}

impl Copy {
    /// One step of it, with what it answers put into `said`.
    async fn act(
        &mut self,
        session: &mut Session,
        case: &Value,
        step: &Value,
        said: &mut Map<String, Value>,
    ) -> Result<(), AdapterError> {
        let thread = session.thread.clone();
        let saved = |part: &Value| {
            if let Some(rows) = part["transcript"].as_array() {
                session.write_transcript(rows);
            }
        };
        if let Some(prepare) = step.get("prepare") {
            saved(prepare);
            let selection = prepare.get("select").unwrap_or(&case["selection"]);
            let selection = crate::session::selection(selection);
            let preparing = session.runtime.prepare_compaction(&thread, &selection);
            self.prepared = soon("the copy", preparing).await?;
            let prepared = self.prepared.as_ref().map(|copy| {
                json!({
                    "nativeThreadId": copy.native_thread_id,
                    "sourceNativeThreadId": copy.source_native_thread_id,
                    "cutPoint": copy.cut_point,
                    "afterTokenCount": copy.after_token_count,
                    "tokensAtCut": copy.tokens_at_cut,
                })
            });
            said.insert("prepared".to_owned(), json!(prepared));
            return Ok(());
        }
        let prepared = self.prepared.clone().expect("a copy was prepared");
        let Some(apply) = step.get("apply") else {
            let discarding = session.runtime.discard_prepared_compaction(&prepared);
            soon("the discard", discarding).await;
            return Ok(());
        };
        saved(apply);
        let selection = crate::session::selection(&case["selection"]);
        let applying = session
            .runtime
            .apply_prepared_compaction(&thread, &prepared, &selection);
        let applied = soon("the apply", applying).await?;
        said.insert("applied".to_owned(), json!(applied));
        let file = format!("{}.jsonl", prepared.native_thread_id);
        let text = std::fs::read_to_string(session.transcripts().join(file)).unwrap();
        let rows = text
            .lines()
            .map(|row| serde_json::from_str::<Value>(row).unwrap());
        said.insert("rows".to_owned(), rows.collect());
        // A session that opens later resumes what the copy was applied to.
        if let Some(applied) = applied {
            session.thread = applied;
        }
        Ok(())
    }
}

/// The lines upstream sent, without the oracle's own marks.
fn sent_lines(run: &Value) -> impl Iterator<Item = &Value> {
    let lines = run["lines"].as_array().unwrap().iter();
    lines.filter(|line| line["type"] != "woke")
}

/// The innermost reason, as the oracle takes it.
fn reason(error: &dyn std::error::Error) -> String {
    if error.to_string() == "Claude Agent SDK query failed." {
        // Upstream keeps no words of the reason.
        return "the SDK failed".to_owned();
    }
    match error.source() {
        Some(source) => reason(source),
        // Upstream has no words for it, and nothing shows them.
        None if error
            .to_string()
            .starts_with("the provider declined the steer") =>
        {
            String::new()
        }
        None => error.to_string(),
    }
}

async fn act(session: &mut Session, step: &Value) -> Result<(), AdapterError> {
    if let Some(answer) = step.get("respond") {
        return session.respond(answer).await;
    }
    if let Some(steer) = step.get("steer") {
        return session.steer(steer).await;
    }
    if let Some(rollback) = step.get("rollback") {
        return session.roll_back(rollback).await;
    }
    if let Some(lines) = step.get("transcript") {
        session.write_transcript(lines.as_array().unwrap());
        return Ok(());
    }
    if let Some(fork) = step.get("fork") {
        return session.fork(fork).await;
    }
    let thread = session.thread.clone();
    if let Some(selection) = step.get("select") {
        let selection = crate::session::selection(selection);
        let applied = session.runtime.apply_model_selection(&thread, selection);
        return soon("the selection", applied).await;
    }
    if let Some(title) = step.get("title") {
        let title = title.as_str().unwrap().to_owned();
        return soon(
            "the title",
            session.runtime.apply_thread_title(&thread, title),
        )
        .await;
    }
    let interrupt = step.get("interrupt").unwrap();
    let restart = interrupt["restart"] == true;
    if interrupt["silent"] != true {
        return session.interrupt(restart).await;
    }
    // Claude never says what the turn used, so time has to pass.
    let time = passing(session.clock.clone());
    tokio::select! {
        done = session.interrupt(restart) => done,
        () = time => unreachable!(),
    }
}

async fn passing(clock: ManualClock) {
    loop {
        tokio::task::yield_now().await;
        clock.advance(std::time::Duration::from_millis(1)).await;
    }
}

async fn turn_of(
    session: &mut Session,
    turn: &Value,
    mut from: usize,
    takes_time: bool,
) -> Result<(), AdapterError> {
    session.try_start(turn).await?;
    if turn["wakes"] == true {
        session.scripts.played.gates.open(STARTED);
    }
    let mut result = Ok(());
    for action in turn["during"].as_array().into_iter().flatten() {
        if let Some(after) = action.get("after") {
            let seen = |event: &Value| *after == summary(event);
            if !session.events[from..].iter().any(seen) {
                session.until(seen).await;
            }
        }
        from = session.events.len();
        result = result.and(act(session, action).await);
    }
    session.scripts.played.gates.open(ACTED);
    if let Some(last) = turn.get("leave") {
        session.until(|event| *last == summary(event)).await;
        return result;
    }
    let time = passing(session.clock.clone());
    tokio::select! {
        _ = session.terminal() => {}
        () = time, if takes_time => {}
    }
    result
}

/// What the CLI got that upstream's pin also sends. The redesign asks what fills
/// the window before each result; the pin asks only where a recording says so. What
/// talia tells of its own arguments of a tool is taken out.
fn upstreams(lines: Vec<String>, runs: &[Value]) -> Vec<String> {
    let asks = |line: &Value| line["request"]["subtype"] == "get_context_usage";
    let mut wanted = runs.iter().flat_map(sent_lines).peekable();
    let own = talia_agent_names::text(USER_ACTION_INSTRUCTIONS);
    let own = serde_json::to_string(&format!("\n{own}\n")).unwrap();
    let own = own.trim_matches('"');
    let whose = format!(
        "\\n\\n{}\\n\\n{}",
        talia_agent_names::WHOSE_TOOLS.replace('"', "\\\""),
        talia_agent_names::ASK_CLAUDE
    );
    let mut kept: Vec<String> = { lines.into_iter() }
        .map(|line| line.replace(own, "").replacen(&whose, "", 1))
        .collect();
    kept.retain(|line| {
        let ours: Value = serde_json::from_str(line).unwrap_or_default();
        if asks(&ours) && !wanted.peek().is_some_and(|next| asks(next)) {
            return false;
        }
        wanted.next();
        true
    });
    kept
}

fn compare(case: &Value, dir: &Path, scripts: &Scripts, outcome: &[Value]) -> Result<(), String> {
    let runs = case["runs"].as_array().unwrap();
    let played = &scripts.played;
    let commands = played.commands();
    let mut lines = upstreams(played.lines(), runs).into_iter();
    let mut stable = Stable {
        dir: dir.display().to_string(),
        ids: Vec::new(),
        uuid: regex::Regex::new("[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}").unwrap(),
    };
    let mut ours = String::new();
    let mut theirs = String::new();
    for (at, command) in commands.iter().enumerate() {
        let sent = runs.get(at).map_or(0, |run| sent_lines(run).count());
        let sent: Vec<Value> = lines
            .by_ref()
            .take(sent)
            .map(|line| {
                let mut line: Value = serde_json::from_str(&line).unwrap();
                if line.get("request_id").is_some() {
                    line["request_id"] = json!("");
                }
                line
            })
            .collect();
        let env: std::collections::BTreeMap<_, _> = command
            .env
            .iter()
            .map(|(name, value)| (name.to_str().unwrap(), value.to_str().unwrap()))
            .filter(|(name, _)| *name != "PATH")
            // Added for a Mac where a scenario is set up.
            .filter(|(name, _)| !(cfg!(target_os = "macos") && *name == "CLAUDE_CODE_TMPDIR"))
            .collect();
        // In the order in which the oracle numbered the ids.
        let argv = stable.walk(&json!(without_own_settings(&command.args)));
        let cwd = stable.walk(&json!(command.cwd));
        let sent = stable.walk(&json!(sent));
        let env = stable.walk(&json!(env));
        ours += &readable(&json!({"argv": argv, "cwd": cwd, "lines": sent, "env": env}));
    }
    for run in runs {
        theirs += &readable(run);
    }
    ours += &lines
        .map(|line| format!("extra {line}\n"))
        .collect::<String>();
    ours += &events_of(&stable.walk(&json!(outcome)));
    theirs += &events_of(&case["outcome"]);
    if case["anyOrder"] == true {
        for text in [&mut ours, &mut theirs] {
            let mut sorted: Vec<&str> = text.lines().collect();
            sorted.sort_unstable();
            *text = sorted.join("\n");
        }
    }
    if ours == theirs {
        return Ok(());
    }
    let mut found = String::new();
    let (mut a, mut b) = (ours.lines(), theirs.lines());
    loop {
        match (a.next(), b.next()) {
            (None, None) => break,
            (a, b) if a == b => {}
            (a, b) => {
                found += &format!("  ours     {}\n", a.unwrap_or("-"));
                found += &format!("  upstream {}\n", b.unwrap_or("-"));
            }
        }
    }
    Err(format!("{}\n{found}", case["name"]))
}

#[tokio::test]
async fn turns_as_upstream() {
    let cases: Vec<Value> = recorded_turns();
    assert!(!cases.is_empty());
    let only = std::env::var("CASE").ok();
    let mut found = Vec::new();
    for case in &cases {
        if only.as_ref().is_none_or(|only| case["name"] == **only) {
            found.extend(play(case).await.err());
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
}

/// A Mac has no `setsid` program; `perl` does what it does.
const SETSID: &str = if cfg!(target_os = "macos") {
    "setsid() { exec /usr/bin/perl -MPOSIX -e 'setsid; exec @ARGV' \"$@\"; }\n"
} else {
    ""
};

/// The default host, with real processes: a shell script answers as the CLI. A
/// closed session has waited for its last words and leaves nothing running.
#[tokio::test]
async fn a_turn_with_a_real_process() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().canonicalize().unwrap();
    let binary = dir.join("claude");
    let text = r#"#!/bin/sh
for word in "$@"; do case "$word" in --session-id=*) session=${word#--session-id=} ;; esac; done
while read -r line; do
  case "$line" in
    *'"type":"control_request"'*)
      id=${line#*'"request_id":"'}
      printf '{"type":"control_response","response":{"subtype":"success","request_id":"%s","response":{}}}\n' "${id%%'"'*}" ;;
    *'"type":"user"'*)
      setsid sh -c 'echo $$ > ../left; exec sleep 600' < /dev/null > /dev/null 2>&1 &
      printf '{"type":"system","subtype":"init","session_id":"%s","uuid":"u1","permissionMode":"bypassPermissions"}\n' "$session"
      printf '{"type":"assistant","session_id":"%s","uuid":"u2","parent_tool_use_id":null,"message":{"id":"m","role":"assistant","content":[{"type":"text","text":"In %s"}]}}\n' "$session" "$(pwd)"
      printf '{"type":"result","subtype":"success","is_error":false,"session_id":"%s","uuid":"u3","result":""}\n' "$session" ;;
  esac
done
echo bye > ../bye
"#;
    let text = text.replacen('\n', &format!("\n{SETSID}"), 1);
    std::fs::write(&binary, text).unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();
    let setup = Setup {
        config: json!({ "binaryPath": binary }),
        ..Setup::default()
    };
    let real: talia_claude::Spawners = Arc::new(|marker| {
        Arc::new(talia_claude_cli::ProcessSpawner {
            marker: Some(marker),
            ..talia_claude_cli::ProcessSpawner::default()
        })
    });
    let mut session = Session::with(&dir, setup, Scripts::default(), Some(real)).await;
    session.start(&json!({"text": "Hello"})).await;
    let end = session.terminal().await;
    assert_eq!(end["status"], "completed");
    let said = session
        .events
        .iter()
        .rfind(|event| event["type"] == "message.updated");
    let expected = format!("In {}", dir.join("work").display());
    assert_eq!(said.unwrap()["message"]["text"], expected);
    let mut left = String::new();
    while !left.ends_with('\n') {
        left = std::fs::read_to_string(dir.join("left")).unwrap_or_default();
        tokio::task::yield_now().await;
    }
    let runs = || {
        let said = std::process::Command::new("ps")
            .args(["-o", "stat=", "-p", left.trim()])
            .output()
            .unwrap();
        let state = String::from_utf8_lossy(&said.stdout);
        !state.trim().is_empty() && !state.trim().starts_with('Z')
    };
    let asked = std::time::Instant::now();
    while !runs() {
        assert!(asked.elapsed().as_secs() < 5, "not running: {left}");
        tokio::task::yield_now().await;
    }
    session.runtime.close().await;
    assert!(dir.join("bye").exists());
    let asked = std::time::Instant::now();
    while runs() {
        assert!(asked.elapsed().as_secs() < 5, "still running: {left}");
        tokio::task::yield_now().await;
    }
    session.rest().await;
}

/// A CLI that is still there may still write to its copy, so the copy is not
/// used (`compaction.exited` upstream).
#[tokio::test]
async fn a_copy_whose_cli_does_not_exit_is_not_used() {
    let cases: Vec<Value> = recorded_turns();
    let case = cases
        .iter()
        .find(|case| case["name"] == "a copy that is not used")
        .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().canonicalize().unwrap();
    let scripts = Scripts::default();
    scripts.push(script(&case["runs"][0], &case["play"][0]));
    // The copy's CLI says it compacted, and then stays.
    let stays = script(&case["runs"][1], &case["play"][1]);
    scripts.push(stays.step(Step::Wait("never".to_owned())));
    let setup = Setup {
        background_compaction: true,
        ..Setup::default()
    };
    let mut session = Session::open(&dir, setup, scripts.clone()).await;
    session.start(&json!({"text": "Hello"})).await;
    session.terminal().await;
    let saved = &case["steps"][1]["prepare"]["transcript"];
    session.write_transcript(saved.as_array().unwrap());
    let (runtime, thread) = (Arc::clone(&session.runtime), session.thread.clone());
    let selection = crate::session::selection(&case["selection"]);
    let preparing =
        tokio::spawn(async move { runtime.prepare_compaction(&thread, &selection).await });
    let clock = session.clock.clone();
    soon("the end of the preparation", async {
        // The clock moves only once the copy's CLI has its prompt.
        let prompted = |line: &String| line.contains(r#""content":"/compact""#);
        while !scripts.played.lines().iter().any(prompted) {
            tokio::task::yield_now().await;
        }
        while !preparing.is_finished() {
            for _ in 0..100 {
                tokio::task::yield_now().await;
            }
            clock.advance(std::time::Duration::from_secs(1)).await;
        }
    })
    .await;
    let refused = preparing.await.unwrap().unwrap_err().to_string();
    assert!(
        refused.contains("Claude could not compact a copy of the session"),
        "{refused}"
    );
    let left = std::fs::read_dir(session.transcripts()).unwrap();
    let left = left.filter(|file| {
        let path = file.as_ref().unwrap().path();
        path.extension().is_some_and(|it| it == "jsonl")
    });
    assert_eq!(left.count(), 1);
}

/// A copy is applied between turns only (`applyPreparedCompaction`).
#[tokio::test]
async fn a_copy_is_not_applied_while_a_turn_runs() {
    let cases: Vec<Value> = recorded_turns();
    let case = cases
        .iter()
        .find(|case| case["name"] == "a copy that is not used")
        .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().canonicalize().unwrap();
    let scripts = Scripts::default();
    // The session's CLI never answers the second prompt.
    let session_cli = script(&case["runs"][0], &case["play"][0]);
    scripts.push(session_cli.step(Step::Wait("never".to_owned())));
    scripts.push(script(&case["runs"][1], &case["play"][1]));
    let setup = Setup {
        background_compaction: true,
        ..Setup::default()
    };
    let mut session = Session::open(&dir, setup, scripts.clone()).await;
    session.start(&json!({"text": "Hello"})).await;
    session.terminal().await;
    let saved = &case["steps"][1]["prepare"]["transcript"];
    session.write_transcript(saved.as_array().unwrap());
    let selection = crate::session::selection(&case["selection"]);
    let preparing = session
        .runtime
        .prepare_compaction(&session.thread, &selection);
    let copy = soon("the copy", preparing).await.unwrap().unwrap();
    session.start(&json!({"text": "Again"})).await;
    let applying = session
        .runtime
        .apply_prepared_compaction(&session.thread, &copy, &selection);
    assert_eq!(soon("the apply", applying).await.unwrap(), None);
}

/// The CLI that compacts a copy has a scope of its own, and the thread's agent
/// stays the one that a force stop ends.
#[tokio::test]
async fn a_copy_of_the_session_does_not_take_the_threads_scope() {
    let cases: Vec<Value> = recorded_turns();
    let case = cases
        .iter()
        .find(|case| case["name"] == "a copy that is not used")
        .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().canonicalize().unwrap();
    std::fs::create_dir(dir.join("systemd")).unwrap();
    let systemd = Scripted::new(&dir.join("systemd")).unwrap();
    let clock = Arc::new(SystemClock::new());
    let uuids = Arc::new(Uuids::new(Arc::new(SystemRandom), clock.clone()));
    let host = systemd.host(clock, uuids);
    let scopes = AgentScopes::on(move || host.clone());
    let scripts = Scripts::default();
    scripts.push(script(&case["runs"][0], &case["play"][0]));
    scripts.push(script(&case["runs"][1], &case["play"][1]));
    let setup = Setup {
        background_compaction: true,
        config: json!({ "binaryPath": systemd.program("claude", "").unwrap() }),
        scopes: scopes.clone(),
        ..Setup::default()
    };
    let mut session = Session::open(&dir, setup, scripts.clone()).await;
    session.start(&json!({"text": "Hello"})).await;
    session.terminal().await;
    let saved = &case["steps"][1]["prepare"]["transcript"];
    session.write_transcript(saved.as_array().unwrap());
    let selection = crate::session::selection(&case["selection"]);
    let preparing = session
        .runtime
        .prepare_compaction(&session.thread, &selection);
    soon("the copy", preparing).await.unwrap().unwrap();

    let commands = scripts.played.commands();
    let units: Vec<&str> = commands
        .iter()
        .filter_map(|it| it.args.iter().find_map(|it| it.strip_prefix("--unit=")))
        .collect();
    let [agent, copy] = units[..] else {
        panic!("{units:?}")
    };
    let asked = |verb: &str, unit: &str| {
        let calls = systemd.calls().unwrap();
        let has = |call: &Vec<String>, it: &str| call.iter().any(|word| word == it);
        calls.iter().any(|call| has(call, verb) && has(call, unit))
    };
    // Once the copy's CLI is gone, what may be left in its scope is looked at.
    // The scripts know no such scope, so there is nothing to stop. The agent's
    // is not looked at, as it would be if the thread had another one now.
    soon("the look at the copy's scope", async {
        while !asked("show", copy) {
            tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        }
    })
    .await;
    assert!(!asked("show", agent) && !asked("stop", agent));
    // Without the file the kernel has for it, systemd is asked.
    let running = Unit {
        kill_file: false,
        ..Unit::default()
    };
    systemd.unit(agent, &running).unwrap();
    systemd.unit(copy, &running).unwrap();
    assert!(scopes.kill("thread-1").await);
    assert!(asked("kill", agent) && !asked("kill", copy));
}

/// Off means off: with `backgroundCompactionEnabled` false, as it is unless a
/// person turns it on, a turn starts one CLI and asks it nothing about
/// compaction, however far the context has grown.
#[tokio::test]
async fn with_compaction_in_the_background_off_nothing_more_happens() {
    let cases: Vec<Value> = recorded_turns();
    let case = cases.iter().find(|case| case["name"] == "text").unwrap();
    let temp = tempfile::tempdir().unwrap();
    let scripts = Scripts::default();
    scripts.push(script(&case["runs"][0], &case["play"][0]));
    let mut session = Session::open(temp.path(), Setup::default(), scripts.clone()).await;
    session.start(&json!({"text": "Hello"})).await;
    session.terminal().await;
    let native = session.native_thread();
    assert_eq!(session.runtime.compaction_threshold(&native).await, None);
    session.runtime.close().await;
    session.rest().await;
    assert_eq!(scripts.played.commands().len(), 1);
    let asked: Vec<String> = scripts
        .played
        .lines()
        .iter()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter_map(|line| line["request"]["subtype"].as_str().map(str::to_owned))
        .collect();
    // The pin asks nothing more; the redesign asks what fills the window before
    // the result.
    assert_eq!(asked, ["initialize", "get_context_usage"]);
}

/// A message that waits behind a turn is looked at with the skills the turn
/// began with.
#[tokio::test]
async fn a_message_with_a_skill_needs_a_turn_of_its_own() {
    let temp = tempfile::tempdir().unwrap();
    let skill = temp.path().join("home/.claude/skills/review");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(skill.join("SKILL.md"), "Read it.").unwrap();
    let scripts = Scripts::default();
    let init = json!({"type": "system", "subtype": "init", "uuid": "u"});
    let result = json!({"type": "result", "subtype": "success", "is_error": false,
        "uuid": "r", "result": ""});
    let script = Script::new().initialize().expect_user().send(init);
    scripts.push(script.step(Step::Wait("end".to_owned())).send(result));
    let mut session = Session::open(temp.path(), Setup::default(), scripts).await;
    let thread = session.thread.id.clone();
    let adapter = std::sync::Arc::clone(&session.adapter);
    let needs = async |text: &str| adapter.needs_own_turn(text, &thread).await;
    assert!(!needs("$review it").await, "no turn runs");
    session.start(&json!({"text": "Hello"})).await;
    assert!(needs("Then $review it").await);
    assert!(!needs("Then $other").await);
    session.scripts.played.gates.open("end");
    session.terminal().await;
    assert!(!needs("$review it").await, "the turn has ended");
}

#[tokio::test]
async fn a_tool_call_shows_its_command_and_output() {
    let cases: Vec<Value> = recorded_turns();
    let case = cases.iter().find(|case| case["name"] == "tool").unwrap();
    let temp = tempfile::tempdir().unwrap();
    let scripts = Scripts::default();
    scripts.push(script(&case["runs"][0], &case["play"][0]));
    let mut session = Session::open(temp.path(), Setup::default(), scripts).await;
    session.start(&json!({"text": "Hello"})).await;
    session.terminal().await;
    let items = session.events.iter();
    let command = items
        .map(|event| &event["turnItem"])
        .rfind(|item| item["type"] == "command_execution")
        .unwrap();
    assert_eq!(command["status"], "completed");
    assert_eq!(command["input"], "echo hi");
    assert_eq!(command["output"], "hi");
    assert!(!session.runtime.has_background_work(None).await);
}

/// A wakeup and a scheduled job live only in the CLI: the thread lists them,
/// and the session says that it still works, so that the process is kept.
#[tokio::test]
async fn what_claude_scheduled_keeps_the_process() {
    let temp = tempfile::tempdir().unwrap();
    let scripts = Scripts::default();
    let init = json!({"type": "system", "subtype": "init", "uuid": "u"});
    let call = json!({"type": "tool_use", "id": "toolu_1", "name": "ScheduleWakeup",
        "input": {"delaySeconds": 600}});
    let call = json!({"type": "assistant", "uuid": "a", "parent_tool_use_id": null,
        "message": {"id": "m", "role": "assistant", "content": [call]}});
    let answer = json!({"type": "tool_result", "tool_use_id": "toolu_1", "content": "Scheduled."});
    let answer = json!({"type": "user", "uuid": "b", "parent_tool_use_id": null,
        "message": {"role": "user", "content": [answer]},
        "tool_use_result": {"scheduledFor": 1_790_000_600_000_i64}});
    // The `Stop` hook is the only callback without an MCP server.
    let stop = json!({"subtype": "hook_callback", "callback_id": "hook_0", "input": {
        "hook_event_name": "Stop",
        "session_crons": [{"id": "c1", "schedule": "*/5 * * * *"}]}});
    let result = json!({"type": "result", "subtype": "success", "is_error": false,
        "uuid": "r", "result": ""});
    let script = Script::new().initialize().expect_user().send(init);
    let script = script.send(call).send(answer);
    scripts.push(script.ask("stop", stop).expect_answer("stop").send(result));
    let mut session = Session::open(temp.path(), Setup::default(), scripts).await;
    session.start(&json!({"text": "Hello"})).await;
    session.terminal().await;
    assert!(session.runtime.has_background_work(None).await);
    let mut events = session.events.iter();
    let thread = events
        .rfind(|event| event["type"] == "provider_thread.updated")
        .unwrap();
    let tasks = thread["providerThread"]["pendingBackgroundTasks"].as_array();
    let tasks: Vec<_> = tasks
        .unwrap()
        .iter()
        .map(|task| task["description"].as_str().unwrap())
        .collect();
    assert_eq!(tasks, ["Scheduled wakeup", "Scheduled job (*/5 * * * *)"]);
}

/// A server's question that comes when no turn runs gets no card.
#[tokio::test]
async fn a_question_between_turns_is_dismissed() {
    let temp = tempfile::tempdir().unwrap();
    let scripts = Scripts::default();
    let init = json!({"type": "system", "subtype": "init", "uuid": "u"});
    let result = json!({"type": "result", "subtype": "success", "is_error": false,
        "uuid": "r", "result": ""});
    let ask = json!({"subtype": "elicitation", "mcp_server_name": "tickets",
        "message": "Create the ticket?", "requested_schema": {"type": "object"}});
    let script = Script::new().initialize().expect_user();
    let script = script.send(init).send(result);
    let script = script.step(Step::Wait("ended".to_owned()));
    scripts.push(script.ask("ask", ask).expect_answer("ask"));
    let mut session = Session::open(temp.path(), Setup::default(), scripts).await;
    session.start(&json!({"text": "Hello"})).await;
    session.terminal().await;
    let played = session.scripts.played.clone();
    played.gates.open("ended");
    let answer = async {
        loop {
            let mut lines = played.lines().into_iter();
            if let Some(line) = lines.find(|line| line.contains("control_response")) {
                return serde_json::from_str::<Value>(&line).unwrap();
            }
            tokio::task::yield_now().await;
        }
    };
    let answer = soon("the answer", answer).await;
    assert_eq!(
        answer["response"]["response"],
        json!({ "action": "cancel" })
    );
    let mut events = session.events.iter();
    assert!(events.all(|event| event["type"] != "runtime_request.updated"));
}

/// "Done" starts a turn, which may have read the thread before the mark that
/// needs the user was gone. It does not bring the mark back.
#[tokio::test]
async fn an_older_copy_of_the_thread_does_not_mark_again() {
    let cases: Vec<Value> = recorded_turns();
    let name = "a command that ends after the turn wakes the thread";
    let case = cases.iter().find(|case| case["name"] == name).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let scripts = Scripts::default();
    scripts.push(script(&case["runs"][0], &case["play"][0]));
    let mut session = Session::open(temp.path(), Setup::default(), scripts).await;
    session.start(&json!({"text": "Hello"})).await;
    session.terminal().await;
    let mark = |thread: &ProviderThread, needs_user_action: bool| AwaitTasks {
        provider_thread: thread.clone(),
        task_ids: vec!["bk1".to_owned()],
        awaited: true,
        needs_user_action,
        user_action: needs_user_action.then(|| json!({"action": "Approve the build"})),
    };
    let needs = |event: &Value| {
        let task = &event["providerThread"]["pendingBackgroundTasks"][0];
        task.is_object().then(|| task["needsUserAction"] == true)
    };
    let runtime = Arc::clone(&session.runtime);
    let asks = mark(&session.thread, true);
    runtime.await_background_tasks(asks).await.unwrap().unwrap();
    let marked = session.until(|event| needs(event) == Some(true)).await;
    let older: ProviderThread = serde_json::from_value(marked["providerThread"].clone()).unwrap();
    let done = mark(&session.thread, false);
    runtime.await_background_tasks(done).await.unwrap().unwrap();
    session.until(|event| needs(event) == Some(false)).await;

    let resumed = runtime.resume_thread(ResumeThread {
        provider_thread: older.clone(),
        thread_id: None,
        model_selection: None,
        runtime_policy: None,
        imported_native_session: false,
        restart_continuation_run: None,
    });
    let resumed = serde_json::to_value(resumed.await.unwrap()).unwrap();
    assert_eq!(needs(&json!({ "providerThread": resumed })), Some(false));

    // The run has written the older copy by then, so the turn says it anew.
    session.thread = older;
    let from = session.events.len();
    session
        .start(&json!({"text": "Done: Approve the build"}))
        .await;
    session.until(|event| needs(event).is_some()).await;
    let said: Vec<bool> = session.events[from..].iter().filter_map(needs).collect();
    assert_eq!(said, [false]);
}

/// The agent waits for a command it left running. What Claude says when that
/// ends is dropped when nobody takes it.
#[tokio::test]
async fn a_wake_that_nobody_takes() {
    let cases: Vec<Value> = recorded_turns();
    let name = "a command that ends after the turn wakes the thread";
    let case = cases.iter().find(|case| case["name"] == name).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let scripts = Scripts::default();
    scripts.push(script(&case["runs"][0], &case["play"][0]));
    let mut session = Session::open(temp.path(), Setup::default(), scripts).await;
    session.start(&json!({"text": "Hello"})).await;
    session.terminal().await;
    let (runtime, thread) = (Arc::clone(&session.runtime), session.thread.clone());
    assert!(runtime.has_background_work(None).await);
    assert!(runtime.has_background_work(Some(&thread)).await);
    let waits = async |tasks: &[&str]| {
        let input = AwaitTasks {
            provider_thread: thread.clone(),
            task_ids: tasks.iter().map(|&task| task.to_owned()).collect(),
            awaited: true,
            needs_user_action: false,
            user_action: None,
        };
        runtime.await_background_tasks(input).await.unwrap()
    };
    assert_eq!(waits(&["bk1", "other"]).await, Ok(vec!["bk1".to_owned()]));
    assert_eq!(waits(&["other"]).await, Err(UnmatchedTasks::NeverListed));
    // What only the user can do goes with the mark that says so.
    let listed = |event: &Value| event["providerThread"]["pendingBackgroundTasks"][0].clone();
    let action = json!({"action": "Approve the build", "link": {"url": "https://ci.example/7"}});
    let asks = AwaitTasks {
        provider_thread: thread.clone(),
        task_ids: vec!["bk1".to_owned()],
        awaited: true,
        needs_user_action: true,
        user_action: Some(action.clone()),
    };
    let asked = runtime.await_background_tasks(asks).await.unwrap();
    assert_eq!(asked, Ok(vec!["bk1".to_owned()]));
    session
        .until(|event| {
            listed(event)["needsUserAction"] == true && listed(event)["userAction"] == action
        })
        .await;
    waits(&["bk1"]).await.unwrap();
    session
        .until(|event| {
            let task = listed(event);
            task["awaited"] == true
                && task.get("needsUserAction").is_none()
                && task.get("userAction").is_none()
        })
        .await;
    session.scripts.played.gates.open(ACTED);
    let request = session.request().await;
    assert_eq!(request.detail.as_deref(), Some("Build completed"));
    assert_eq!(waits(&["bk1"]).await, Err(UnmatchedTasks::Finished));
    (request.retire)();
    while runtime.has_background_work(None).await {
        tokio::task::yield_now().await;
    }
    // A turn of the user's shows only its own answer.
    let from = session.events.len();
    session.start(&json!({"text": "Again"})).await;
    session.terminal().await;
    let said = session.events[from..].iter();
    let said: Vec<_> = said
        .filter(|event| event["type"] == "message.updated")
        .map(|event| event["message"]["text"].as_str().unwrap())
        .collect();
    assert_eq!(said, ["Hi again."]);
}

/// A CLI that does not answer an interrupt is closed after ten seconds.
#[tokio::test]
async fn an_interrupt_that_is_not_answered() {
    let temp = tempfile::tempdir().unwrap();
    let scripts = Scripts::default();
    let init = json!({"type": "system", "subtype": "init", "uuid": "u"});
    let script = Script::new().initialize().expect_user().send(init);
    scripts.push(script.expect_request("interrupt", "interrupt"));
    let mut session = Session::open(temp.path(), Setup::default(), scripts).await;
    session.start(&json!({"text": "Hello"})).await;
    let running = "provider_session.updated ready";
    session.until(|event| summary(event) == running).await;
    let clock = session.clock.clone();
    let scripts = session.scripts.clone();
    let time = async {
        while !scripts
            .played
            .lines()
            .iter()
            .any(|line| line.contains("interrupt"))
        {
            tokio::task::yield_now().await;
        }
        clock.advance(std::time::Duration::from_secs(10)).await;
    };
    let (interrupted, ()) = tokio::join!(session.interrupt(false), time);
    interrupted.unwrap();
    assert_eq!(session.terminal().await["status"], "interrupted");
}

/// Nobody stopped the turn before, but its run is over: the next turn of the
/// thread ends it and runs, however far it had got, round after round.
#[tokio::test]
async fn a_turn_nobody_ended_does_not_refuse_the_next() {
    let init = json!({"type": "system", "subtype": "init", "uuid": "i",
        "permissionMode": "bypassPermissions", "claude_code_version": "2.1.332"});
    let result = json!({"type": "result", "subtype": "success", "is_error": false,
        "uuid": "r", "result": "Hi.", "num_turns": 1});
    let temp = tempfile::tempdir().unwrap();
    let scripts = Scripts::default();
    for round in 0..4 {
        let begun = Script::new().initialize().expect_user();
        let begun = match round % 2 {
            0 => begun,
            _ => begun.send(init.clone()),
        };
        scripts.push(begun.expect_request("interrupt", "interrupt"));
    }
    let last = Script::new().initialize().expect_user();
    scripts.push(last.send(init).send(result));
    let mut session = Session::open(temp.path(), Setup::default(), scripts).await;
    session.start(&json!({"text": "Hello"})).await;
    for round in 1..5 {
        let clock = session.clock.clone();
        // The CLI does not answer the interrupt, which is waited for ten seconds.
        let time = async {
            loop {
                tokio::task::yield_now().await;
                clock.advance(std::time::Duration::from_millis(100)).await;
            }
        };
        let next = json!({"text": format!("Again {round}")});
        tokio::select! {
            () = session.start(&next) => {}
            () = time => {}
        }
        assert_eq!(session.terminal().await["status"], "interrupted", "{round}");
    }
    assert_eq!(session.terminal().await["status"], "completed");
}

/// Points `<dir>/claude` at a program that stands for one version of it. The
/// scripts take its place when it is started.
fn install(dir: &std::path::Path, version: &str) {
    use std::os::unix::fs::PermissionsExt;
    let program = dir.join("versions").join(version);
    std::fs::create_dir_all(dir.join("versions")).unwrap();
    std::fs::write(&program, "").unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let _ = std::fs::remove_file(dir.join("claude"));
    std::os::unix::fs::symlink(&program, dir.join("claude")).unwrap();
}

fn with_mcp(servers: &Value) -> Setup {
    Setup {
        mcp: Some(json!({
            "providerSessionId": "credential-1",
            "endpoint": "http://127.0.0.1:4000/mcp",
            "authorizationHeader": "Bearer token-1",
            "capabilities": [],
            "tools": { "servers": servers },
        })),
        ..Setup::default()
    }
}

/// Lets time pass until the start is over.
async fn start_while_time_passes(session: &mut Session, step: u64) -> Result<(), AdapterError> {
    let clock = session.clock.clone();
    let turn = json!({"text": "Hello"});
    let start = session.try_start(&turn);
    tokio::pin!(start);
    loop {
        tokio::select! {
            biased;
            result = &mut start => return result,
            () = tokio::time::sleep(std::time::Duration::from_millis(5)) => {
                clock.advance(std::time::Duration::from_secs(step)).await;
            }
        }
    }
}

/// The names each CLI was asked to register, in order.
fn registered(scripts: &Scripts) -> Vec<Vec<String>> {
    let lines = scripts.played.lines();
    let lines = lines
        .iter()
        .map(|line| serde_json::from_str::<Value>(line).unwrap());
    let requests = lines.filter(|line| line["request"]["subtype"] == "mcp_set_servers");
    requests
        .map(|line| {
            let servers = line["request"]["servers"].as_object().unwrap();
            servers.keys().cloned().collect()
        })
        .collect()
}

/// A CLI that hangs while it connects to the servers is started again, and the
/// third one gets only the server's own.
#[tokio::test]
async fn servers_that_do_not_register() {
    let temp = tempfile::tempdir().unwrap();
    let scripts = Scripts::default();
    let hangs = || {
        Script::new()
            .initialize()
            .expect_request("mcp_set_servers", "servers")
    };
    for _ in 0..3 {
        scripts.push(hangs());
    }
    let users = json!([{ "name": "slow", "transport": { "type": "stdio", "command": "slow" } }]);
    let mut session = Session::open(temp.path(), with_mcp(&users), scripts.clone()).await;
    let failed = start_while_time_passes(&mut session, 30).await.unwrap_err();
    assert_eq!(
        reason(&failed),
        "Claude timed out while registering its MCP tools. Retry the turn; if it keeps failing, check Claude and the server logs."
    );
    // The user reads this, not that some turn could not start.
    let shown = talia_provider::failure::known_message(&failed);
    assert_eq!(shown, Some(reason(&failed)));
    let both = vec!["slow".to_owned(), "talia".to_owned()];
    let own = vec!["talia".to_owned()];
    assert_eq!(registered(&scripts), [both.clone(), both, own]);
    // Each under an id of its own.
    let commands = scripts.played.commands();
    let ids: std::collections::HashSet<_> =
        commands.iter().map(crate::session::session_id).collect();
    assert_eq!(ids.len(), 3);
    session.runtime.close().await;
    session.rest().await;
    let seen: Vec<String> = session.events.iter().map(summary).collect();
    let last = [
        "provider_session.updated ready launch",
        "provider_thread.updated idle",
    ];
    assert!(seen.ends_with(&last.map(str::to_owned)), "{seen:?}");
}

/// Which one held it up is unknown, so all it was started without are shown.
#[tokio::test]
async fn servers_it_was_started_without_are_shown() {
    let temp = tempfile::tempdir().unwrap();
    let scripts = Scripts::default();
    let asks = || {
        Script::new()
            .initialize()
            .expect_request("mcp_set_servers", "servers")
    };
    scripts.push(asks());
    scripts.push(asks());
    let answer = json!({"added": ["talia"], "removed": [], "errors": {}});
    scripts.push(asks().reply("servers", answer).expect_user());
    let users = json!([
        { "name": "slow", "transport": { "type": "stdio", "command": "slow" } },
        { "name": "other", "transport": { "type": "stdio", "command": "other" } },
    ]);
    let mut session = Session::open(temp.path(), with_mcp(&users), scripts).await;
    start_while_time_passes(&mut session, 30).await.unwrap();
    let failures = session.mcp.startup_failures().borrow().clone();
    let names = failures.iter().map(|failed| failed.failure.name.as_str());
    assert_eq!(names.collect::<Vec<_>>(), ["slow", "other"]);
    assert!(
        failures
            .iter()
            .all(|failed| failed.failure.sign_in.is_none())
    );
    session.runtime.close().await;
}

/// The turn never starts, whoever notices the end first.
#[tokio::test]
async fn dies_before_it_is_ready() {
    let temp = tempfile::tempdir().unwrap();
    let scripts = Scripts::default();
    scripts.push(
        Script::new()
            .initialize()
            .step(Step::Stderr("something private\n".to_owned()))
            .step(Step::Exit(3)),
    );
    let mut session = Session::open(temp.path(), with_mcp(&json!([])), scripts).await;
    let failed = session
        .try_start(&json!({"text": "Hello"}))
        .await
        .unwrap_err();
    assert_eq!(
        talia_provider::failure::known_message(&failed).as_deref(),
        Some(
            "Claude Code process exited with code 3 before it started. Check the server logs for the provider's output, then retry the turn."
        )
    );
    session.runtime.close().await;
    session.rest().await;
    let seen: Vec<String> = session.events.iter().map(summary).collect();
    assert!(!seen.iter().any(|event| event.contains("turn")), "{seen:?}");
}

/// A thread with one delegated task, running or done.
struct Delegated(&'static str);

#[async_trait]
impl Reads for Delegated {
    async fn find_thread(&self, _: &ThreadId) -> Result<Option<Thread>, ReadError> {
        Ok(None)
    }

    async fn thread_records(
        &self,
        thread_id: &ThreadId,
        _: &[RecordField],
        _: RecordFilter,
    ) -> Result<ThreadRecords, ReadError> {
        let at = "2026-09-21T12:00:00.000Z";
        let selection = json!({"instanceId": "claudeAgent", "model": "claude-sonnet-4-6"});
        let mut records = ThreadRecords::of(read(json!({
            "createdBy": "user", "creationSource": "web", "id": thread_id,
            "projectId": "project-1", "title": "A thread", "providerInstanceId": "claudeAgent",
            "modelSelection": selection, "runtimeMode": "full-access",
            "interactionMode": "default", "branch": null, "worktreePath": null,
            "activeProviderThreadId": null,
            "lineage": {"parentThreadId": null, "relationshipToParent": null,
                "rootThreadId": thread_id},
            "forkedFrom": null, "createdAt": at, "updatedAt": at, "archivedAt": null,
            "settledOverride": null, "settledAt": null, "lastVisitedAt": null,
            "deletedAt": null,
        })));
        records.runs = vec![read(json!({
            "id": "run-1", "threadId": thread_id, "ordinal": 1,
            "providerInstanceId": "claudeAgent", "modelSelection": selection,
            "providerThreadId": null, "userMessageId": "message-1", "rootNodeId": null,
            "activeAttemptId": null, "status": "completed", "requestedAt": at,
            "startedAt": at, "completedAt": at, "checkpointId": null,
            "contextHandoffId": null,
        }))];
        records.subagents = vec![read(json!({
            "id": "node-1", "threadId": thread_id, "runId": "run-1", "parentNodeId": "node-0",
            "origin": "app_owned", "createdBy": "agent", "driver": "claudeAgent",
            "providerInstanceId": "claudeAgent", "providerThreadId": null,
            "childThreadId": "thread-2", "nativeTaskRef": null, "prompt": "Look.",
            "title": null, "model": null, "status": self.0, "result": null,
            "startedAt": at, "completedAt": null, "updatedAt": at,
        }))];
        Ok(records)
    }

    async fn turn_item(&self, _: &ThreadId, _: &TurnItemId) -> Result<Option<TurnItem>, ReadError> {
        Ok(None)
    }
}

/// What the `Stop` hook answered while a goal was active.
async fn stop_with_a_goal(task: &'static str) -> Value {
    let temp = tempfile::tempdir().unwrap();
    let scripts = Scripts::default();
    let init = json!({"type": "system", "subtype": "init", "uuid": "u"});
    let set = json!({"type": "text", "text": "Goal set: ship it"});
    let set = json!({"type": "assistant", "uuid": "a", "parent_tool_use_id": null,
        "message": {"id": "m", "role": "assistant", "model": "<synthetic>", "content": [set]}});
    let stop = json!({"subtype": "hook_callback", "callback_id": "hook_0", "input": {
        "hook_event_name": "Stop", "session_crons": []}});
    let result = json!({"type": "result", "subtype": "success", "is_error": false,
        "uuid": "r", "result": ""});
    let script = Script::new()
        .initialize()
        .expect_user()
        .send(init)
        .send(set);
    scripts.push(script.ask("stop", stop).expect_answer("stop").send(result));
    let setup = Setup {
        reads: Some(Arc::new(Delegated(task))),
        ..Setup::default()
    };
    let mut session = Session::open(temp.path(), setup, scripts).await;
    session.start(&json!({"text": "/goal ship it"})).await;
    session.terminal().await;
    let lines = session.scripts.played.lines();
    let mut answers = lines.iter().map(|line| line.parse::<Value>().unwrap());
    let answer = answers.find(|line| line["response"]["request_id"] == "stop");
    answer.unwrap()["response"]["response"].clone()
}

/// Claude Code holds a goal's hook back for its own background tasks only, so
/// the turn ends there while a delegated task will wake the thread.
#[tokio::test]
async fn a_goal_waits_for_a_delegated_task() {
    assert_eq!(
        stop_with_a_goal("running").await,
        json!({"continue": false})
    );
    assert_eq!(stop_with_a_goal("completed").await, json!({}));
}

/// Claude Code said it does not have the conversation, and the session closed
/// before the message was sent again: the next one must not try to resume it
/// either, so that a new conversation is started.
#[tokio::test]
async fn a_conversation_claude_lost_stays_lost_for_the_next_session() {
    let temp = tempfile::tempdir().unwrap();
    let scripts = Scripts::default();
    let init = json!({"type": "system", "subtype": "init", "uuid": "u"});
    let result = json!({"type": "result", "subtype": "success", "is_error": false,
        "uuid": "r", "result": ""});
    let script = Script::new().initialize().expect_user();
    scripts.push(script.send(init).send(result));
    let mut session = Session::open(temp.path(), Setup::default(), scripts.clone()).await;
    session.start(&json!({"text": "Hello"})).await;
    session.terminal().await;
    // It is on disk as far as anybody can see.
    let row = json!({"type": "user", "uuid": "1", "parentUuid": null,
        "message": {"role": "user", "content": "Hello"}});
    let session = session.restart(Some(&[row])).await.unwrap();
    let mut session = session;
    let gone = json!({"type": "result", "subtype": "error_during_execution", "is_error": true,
        "uuid": "g", "errors": ["No conversation found with session ID: x"]});
    let script = Script::new().initialize().expect_user().send(gone);
    scripts.push(script.step(Step::Exit(1)));
    session.start(&json!({"text": "Again"})).await;
    session.terminal().await;
    let resumed = session.restart(None).await;
    let error = format!("{:?}", resumed.err().expect("no session resumes it"));
    assert!(error.contains("has no conversation"), "{error}");
}

/// What upstream keeps for the whole adapter is still known after the session
/// closed for being idle: a notice it gave, and the models' counts, without
/// which the helper models of the next turn are not counted.
#[tokio::test]
async fn a_later_provider_session_knows_what_the_last_one_was_told() {
    let temp = tempfile::tempdir().unwrap();
    let scripts = Scripts::default();
    let init = json!({"type": "system", "subtype": "init", "uuid": "u",
        "permissionMode": "default", "claude_code_version": "2.1.332"});
    let counts = |input: u64, output: u64| {
        json!({"inputTokens": input, "outputTokens": output, "cacheReadInputTokens": 0,
            "cacheCreationInputTokens": 0, "webSearchRequests": 0, "costUSD": 0,
            "contextWindow": 200_000, "maxOutputTokens": 32_000})
    };
    let result = |main: u64, helper: u64| {
        json!({"type": "result", "subtype": "success", "is_error": false, "uuid": "r",
            "result": "OK", "num_turns": 1,
            "usage": {"input_tokens": 100, "output_tokens": 10},
            "modelUsage": {"claude-sonnet-4-6": counts(main, main / 10),
                "claude-haiku-4-5": counts(helper, helper / 10)}})
    };
    let play = |main, helper| {
        let script = Script::new().initialize().expect_user();
        script.send(init.clone()).send(result(main, helper))
    };
    scripts.push(play(100, 1000));
    let setup = Setup {
        policy: json!({"runtimeMode": "auto", "interactionMode": "default"}),
        ..Setup::default()
    };
    let mut session = Session::open(temp.path(), setup, scripts.clone()).await;
    session.start(&json!({"text": "Hello"})).await;
    session.terminal().await;
    let row = json!({"type": "user", "uuid": "1", "parentUuid": null,
        "message": {"role": "user", "content": "Hello"}});
    let mut session = session.restart(Some(&[row])).await.unwrap();
    scripts.push(play(200, 1700));
    session.start(&json!({"text": "Again"})).await;
    session.terminal().await;
    let events = session.all_events();
    let notices = events.iter().map(ToString::to_string);
    let told = notices.filter(|it| it.contains("\"message\":\"Asking about each action"));
    assert_eq!(told.count(), 1);
    let turns = events.iter().rev();
    let usage = turns
        .map(|event| &event["providerTurn"]["turnTokenUsage"])
        .find(|usage| usage.is_object())
        .unwrap();
    assert_eq!(usage["otherUsage"]["inputTokens"], 700, "{usage}");
}

/// Stop on a turn that is over ends what still works in the background. A turn
/// that starts while the old CLI is still closing has its own, which stays.
#[tokio::test]
async fn a_stop_overtaken_by_a_turn_leaves_that_turns_background_work() {
    let temp = tempfile::tempdir().unwrap();
    let scripts = Scripts::default();
    let init = json!({"type": "system", "subtype": "init", "uuid": "i",
        "permissionMode": "bypassPermissions", "claude_code_version": "2.1.332"});
    let started = |task: &str| {
        json!({"type": "system", "subtype": "task_started", "uuid": task, "task_id": task,
            "tool_use_id": format!("toolu-{task}"), "description": "Audit",
            "task_type": "local_agent", "subagent_type": "general-purpose",
            "prompt": "Audit", "is_backgrounded": true})
    };
    let result = json!({"type": "result", "subtype": "success", "is_error": false,
        "uuid": "r", "result": "Launched.", "num_turns": 1});
    let turn = |task: &str| {
        let script = Script::new().initialize().expect_user();
        script.send(init.clone()).send(started(task))
    };
    // The first CLI does not leave when its input closes.
    let first = turn("raced").send(result.clone());
    scripts.push(first.step(Step::Wait("release".to_owned())));
    let shell = json!({"type": "system", "subtype": "task_started", "uuid": "s",
        "task_id": "sleep", "tool_use_id": "toolu-sleep", "description": "Sleep",
        "task_type": "local_bash", "is_backgrounded": true});
    let listed = json!({"type": "system", "subtype": "background_tasks_changed", "uuid": "b",
        "tasks": [{"task_id": "sleep", "task_type": "local_bash", "description": "Sleep"}]});
    let second = turn("own").send(shell).send(listed);
    let second = second.step(Step::Wait("stopped".to_owned()));
    scripts.push(second.send(result.clone()));

    let mut session = Session::open(temp.path(), Setup::default(), scripts).await;
    session.start(&json!({"text": "Audit"})).await;
    session.terminal().await;
    let id = session
        .events
        .iter()
        .rev()
        .find_map(|event| event["providerTurn"]["id"].as_str())
        .unwrap()
        .to_owned();
    let input = talia_provider::InterruptTurn {
        provider_thread: session.thread.clone(),
        provider_turn_id: read(json!(id)),
        request_runtime_restart: true,
    };
    let runtime = std::sync::Arc::clone(&session.runtime);
    let stop = tokio::spawn(async move { runtime.interrupt_turn(input).await });
    tokio::task::yield_now().await;
    session.start(&json!({"text": "Resume"})).await;
    let status = |session: &Session, task: &str| {
        let mut events = session.events.iter().rev();
        events.find_map(|event| {
            (event["subagent"]["nativeTaskRef"]["nativeId"] == task)
                .then(|| event["subagent"]["status"].clone())
        })
    };
    let pending =
        |event: &Value| event["providerThread"]["pendingBackgroundTasks"][0]["taskId"] == "sleep";
    session.until(pending).await;
    session.scripts.played.gates.open("release");
    soon("the stop", stop).await.unwrap().unwrap();
    session.scripts.played.gates.open("stopped");
    session.terminal().await;
    assert_eq!(status(&session, "raced"), Some(json!("cancelled")));
    assert_eq!(status(&session, "own"), Some(json!("running")));
    let mut threads = session.events.iter().rev();
    let last = threads.find(|event| event["providerThread"].is_object());
    assert!(last.is_some_and(pending), "{last:?}");
}

/// A turn that only retries for ten minutes fails with the API's error, also
/// when the CLI does not answer the interrupt that goes with it.
#[tokio::test]
async fn retries_past_the_budget_end_a_turn_whose_cli_hangs() {
    let temp = tempfile::tempdir().unwrap();
    let scripts = Scripts::default();
    let init = json!({"type": "system", "subtype": "init", "uuid": "u"});
    let retry = json!({"type": "system", "subtype": "api_retry", "uuid": "r", "attempt": 1,
        "max_retries": 10, "retry_delay_ms": 500, "error_status": 503, "error": "server_error"});
    let script = Script::new().initialize().expect_user();
    let script = script.send(init).send(retry);
    scripts.push(script.expect_request("interrupt", "interrupt"));
    let mut session = Session::open(temp.path(), Setup::default(), scripts).await;
    session.start(&json!({"text": "Hello"})).await;
    session
        .until(|event| event["turnItem"]["retry"]["attempt"] == 1)
        .await;
    let clock = session.clock.clone();
    let scripts = session.scripts.clone();
    let time = async {
        clock.advance(std::time::Duration::from_secs(600)).await;
        while !scripts
            .played
            .lines()
            .iter()
            .any(|line| line.contains("interrupt"))
        {
            tokio::task::yield_now().await;
        }
        clock.advance(std::time::Duration::from_secs(20)).await;
    };
    let (end, ()) = tokio::join!(session.terminal(), time);
    assert_eq!(end["status"], "failed", "{end}");
    assert_eq!(end["failure"]["code"], "api_error_503", "{end}");
}

/// A CLI that marks task 2 done.
fn updates_a_task() -> Script {
    let call = json!({"type": "tool_use", "id": "toolu_1", "name": "TaskUpdate",
        "input": {"taskId": "2", "status": "completed"}});
    let call = json!({"type": "assistant", "uuid": "a", "parent_tool_use_id": null,
        "message": {"id": "m", "role": "assistant", "content": [call]}});
    let output = json!({"success": true, "taskId": "2", "updatedFields": ["status"]});
    let done = json!({"type": "tool_result", "tool_use_id": "toolu_1", "content": "Updated"});
    let done = json!({"type": "user", "uuid": "u2", "parent_tool_use_id": null,
        "message": {"role": "user", "content": [done]}, "tool_use_result": output});
    let result = json!({"type": "result", "subtype": "success", "is_error": false,
        "uuid": "r", "result": "Updated.", "num_turns": 1});
    let init = json!({"type": "system", "subtype": "init", "uuid": "u"});
    let script = Script::new().initialize().expect_user().send(init);
    script.send(call).send(done).send(result)
}

/// The tasks of the newest plan: id, text and state.
fn planned(session: &Session) -> Vec<[String; 3]> {
    let plan = session.events.iter().rev();
    let plan = plan
        .filter(|event| event["type"] == "plan.updated")
        .find_map(|event| event["plan"]["steps"].as_array());
    plan.into_iter()
        .flatten()
        .map(|step| {
            [&step["id"], &step["text"], &step["status"]].map(|v| v.as_str().unwrap().to_owned())
        })
        .collect()
}

const DONE: [[&str; 3]; 2] = [
    ["task-1", "Inspect", "completed"],
    ["task-2", "Implement", "completed"],
];

/// Upstream's "recovers persisted tasks from the %s store": the list is under
/// the thread's name, or, of a session from before that, under the session's.
#[tokio::test]
async fn stored_tasks_come_back_from_either_store_after_a_restart() {
    for of_thread in [true, false] {
        let temp = tempfile::tempdir().unwrap();
        let init = json!({"type": "system", "subtype": "init", "uuid": "u"});
        let hello = json!({"type": "result", "subtype": "success", "is_error": false,
            "uuid": "h", "result": "Hi.", "num_turns": 1});
        let scripts = Scripts::default();
        scripts.push(
            Script::new()
                .initialize()
                .expect_user()
                .send(init)
                .send(hello),
        );
        scripts.push(updates_a_task());
        let mut session = Session::open(temp.path(), Setup::default(), scripts).await;
        session.start(&json!({"text": "Hello"})).await;
        session.terminal().await;
        let row = json!({"type": "user", "uuid": "u1", "parentUuid": null, "isSidechain": false,
            "message": {"role": "user", "content": "Hello"}});
        let mut session = session.restart(Some(&[row])).await.unwrap();
        let name = if of_thread {
            "thread-1".to_owned()
        } else {
            session.native_thread()
        };
        store_tasks(&temp.path().join("home/.claude/tasks").join(name));
        session.start(&json!({"text": "Update."})).await;
        session.terminal().await;
        assert_eq!(planned(&session), DONE, "of the thread: {of_thread}");
    }
}

fn store_tasks(tasks: &Path) {
    std::fs::create_dir_all(tasks.join("5.json")).unwrap();
    for (id, task) in [
        ("1", json!({"subject": "Inspect", "status": "completed"})),
        ("2", json!({"subject": "Implement", "status": "completed"})),
        (
            "3",
            json!({"subject": "Internal", "status": "pending", "metadata": {"_internal": true}}),
        ),
    ] {
        let mut task = task;
        task["id"] = json!(id);
        std::fs::write(tasks.join(format!("{id}.json")), task.to_string()).unwrap();
    }
    std::fs::write(tasks.join("4.json"), "{").unwrap();
}

/// A CLI that was restarted says only what changed; the rest of the list comes
/// from the files Claude keeps, without its internal tasks and what cannot be
/// read (upstream's "stored tasks on the first TaskUpdate").
#[tokio::test]
async fn a_task_update_shows_the_stored_list() {
    let temp = tempfile::tempdir().unwrap();
    // Relative, as upstream's case gives it: from the workspace.
    let config = temp.path().join("claude-config");
    store_tasks(&config.join("tasks").join("mine"));
    let scripts = Scripts::default();
    scripts.push(updates_a_task());
    let setup = Setup {
        environment: [
            (
                "CLAUDE_CONFIG_DIR".to_owned(),
                "../claude-config".to_owned(),
            ),
            ("CLAUDE_CODE_TASK_LIST_ID".to_owned(), "mine".to_owned()),
        ]
        .into(),
        ..Setup::default()
    };
    let mut session = Session::open(temp.path(), setup, scripts).await;
    session.start(&json!({"text": "Update."})).await;
    session.terminal().await;
    assert_eq!(planned(&session), DONE);
}

/// After `/clear` Claude goes on under another session id, also for the next
/// CLI (upstream's "resumes the session a /clear selected").
#[tokio::test]
async fn the_session_a_clear_selected_is_the_one_resumed() {
    let temp = tempfile::tempdir().unwrap();
    let scripts = Scripts::default();
    let lines = |id: &str| {
        let init = json!({"type": "system", "subtype": "init", "uuid": "i", "session_id": id});
        let result = json!({"type": "result", "subtype": "success", "is_error": false,
            "uuid": "r", "result": "Cleared.", "num_turns": 1, "session_id": id});
        [init, result]
    };
    let mut first = Script::new().initialize().expect_user();
    for line in lines("cleared-once") {
        first = first.send(line);
    }
    first = first.expect_user();
    for line in lines("cleared-twice") {
        first = first.send(line);
    }
    scripts.push(first);
    let again = Script::new().initialize().expect_user();
    let [init, result] = lines("cleared-twice");
    scripts.push(again.send(init).send(result));

    let mut session = Session::open(temp.path(), Setup::default(), scripts).await;
    for _ in 0..2 {
        session.start(&json!({"text": "/clear"})).await;
        session.terminal().await;
    }
    let native = session.thread.native_thread_ref.clone().unwrap();
    assert_eq!(
        native.native_id.as_ref().map(|id| id.as_str()),
        Some("cleared-twice")
    );
    session.interrupt(true).await.unwrap();
    let turn = json!({"text": "Go on", "nativeThreadHasTurns": false});
    session.start(&turn).await;
    session.terminal().await;
    let started = session.scripts.played.commands();
    assert_eq!(started.len(), 2);
    let resume = "--resume=cleared-twice".to_owned();
    assert!(started[1].args.contains(&resume), "{:?}", started[1].args);
}

/// A shell task that runs in the background, and the list that names it.
fn listed_shells(ids: &[&str], session: Option<&str>) -> Vec<Value> {
    let mut lines: Vec<Value> = ids
        .iter()
        .map(|id| {
            json!({"type": "system", "subtype": "task_started", "uuid": id, "task_id": id,
                "tool_use_id": format!("toolu-{id}"), "description": "Sleep",
                "task_type": "local_bash", "is_backgrounded": true})
        })
        .collect();
    let tasks: Vec<Value> = ids
        .iter()
        .map(|id| json!({"task_id": id, "task_type": "local_bash", "description": "Sleep"}))
        .collect();
    lines.push(
        json!({"type": "system", "subtype": "background_tasks_changed",
        "uuid": "l", "tasks": tasks}),
    );
    if let Some(session) = session {
        for line in &mut lines {
            line["session_id"] = json!(session);
        }
    }
    lines
}

fn pending(event: &Value) -> usize {
    let listed = event["providerThread"]["pendingBackgroundTasks"].as_array();
    listed.map_or(0, Vec::len)
}

/// Stop between turns also ends what runs under a session id that Claude took
/// on (upstream's "after init adopts a new session id").
#[tokio::test]
async fn a_stop_between_turns_reaches_an_adopted_session() {
    let temp = tempfile::tempdir().unwrap();
    let init = json!({"type": "system", "subtype": "init", "uuid": "i", "session_id": "adopted"});
    let result = json!({"type": "result", "subtype": "success", "is_error": false,
        "uuid": "r", "result": "Started.", "num_turns": 1, "session_id": "adopted"});
    let mut first = Script::new().initialize().expect_user().send(init.clone());
    for line in listed_shells(&["sleep"], Some("adopted")) {
        first = first.send(line);
    }
    let scripts = Scripts::default();
    scripts.push(first.send(result.clone()));
    let again = Script::new().initialize().expect_user();
    scripts.push(again.send(init).send(result));

    let mut session = Session::open(temp.path(), Setup::default(), scripts).await;
    session.start(&json!({"text": "Run it"})).await;
    session.terminal().await;
    let from = session.events.len();
    session.interrupt(true).await.unwrap();
    session
        .until(|event| event["providerThread"].is_object() && pending(event) == 0)
        .await;
    assert!(session.events.len() > from);
    session.start(&json!({"text": "Go on"})).await;
    session.terminal().await;
    let started = session.scripts.played.commands();
    assert_eq!(started.len(), 2);
    let resume = "--resume=adopted".to_owned();
    assert!(started[1].args.contains(&resume), "{:?}", started[1].args);
}

/// A turn an agent sent asks for no suggestions. The CLI is replaced for the
/// person's turn, but not beside background work, and what it then suggests
/// is for a turn nobody typed (upstream's "can safely resume").
#[tokio::test]
async fn suggestions_change_only_when_the_query_can_resume() {
    let temp = tempfile::tempdir().unwrap();
    let init = json!({"type": "system", "subtype": "init", "uuid": "i"});
    let result = json!({"type": "result", "subtype": "success", "is_error": false,
        "uuid": "r", "result": "OK", "num_turns": 1});
    let scripts = Scripts::default();
    let first = Script::new().initialize().expect_user();
    scripts.push(first.send(init.clone()).send(result.clone()));
    let mut second = Script::new().initialize().expect_user().send(init.clone());
    for line in listed_shells(&["sleep"], None) {
        second = second.send(line);
    }
    second = second.send(result.clone()).expect_user().send(init);
    second = second.send(result);
    second = second.send(json!({"type": "prompt_suggestion", "uuid": "p",
        "suggestion": "Check the logs"}));
    for line in listed_shells(&["sleep", "after"], None) {
        second = second.send(line);
    }
    scripts.push(second);

    let setup = Setup {
        suggestions: true,
        ..Setup::default()
    };
    let mut session = Session::open(temp.path(), setup, scripts).await;
    let agent = json!({"text": "Review", "createdBy": "agent", "creationSource": "mcp"});
    session.start(&agent).await;
    session.terminal().await;
    session.start(&json!({"text": "Run the tests"})).await;
    session.terminal().await;
    session.start(&agent).await;
    session.terminal().await;
    session.until(|event| pending(event) == 2).await;

    assert_eq!(session.scripts.played.commands().len(), 2);
    let lines = session.scripts.played.lines();
    let asked: Vec<bool> = lines
        .iter()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|line| line["request"]["subtype"] == "initialize")
        .map(|line| line["request"]["promptSuggestions"] == true)
        .collect();
    assert_eq!(asked, [false, true]);
    let suggested = session.events.iter();
    let mut suggested = suggested.filter(|event| event["type"] == "prompt_suggestion.updated");
    assert_eq!(suggested.next(), None);
}

/// A CLI that refuses a model, as one the organization restricts, is replaced
/// and the new one resumes on the pick (upstream's "follows the model").
#[tokio::test]
async fn a_refused_model_switch_starts_a_new_cli_on_the_pick() {
    let temp = tempfile::tempdir().unwrap();
    let init = json!({"type": "system", "subtype": "init", "uuid": "i"});
    let result = json!({"type": "result", "subtype": "success", "is_error": false,
        "uuid": "r", "result": "OK", "num_turns": 1});
    let scripts = Scripts::default();
    let first = Script::new().initialize().expect_user();
    let first = first.send(init.clone()).send(result.clone());
    let refusal = Step::ReplyError {
        to: "model".to_owned(),
        error: "Model is restricted by your organization's settings.".to_owned(),
    };
    scripts.push(first.expect_request("set_model", "model").step(refusal));
    let again = Script::new().initialize().expect_user();
    scripts.push(again.send(init).send(result));
    let mut session = Session::open(temp.path(), Setup::default(), scripts).await;
    session.start(&json!({"text": "Hello"})).await;
    session.terminal().await;
    let pick = json!({"model": "claude-opus-4-6"});
    session
        .start(&json!({"text": "Again", "selection": pick}))
        .await;
    assert_eq!(session.terminal().await["status"], "completed");
    let started = session.scripts.played.commands();
    assert_eq!(started.len(), 2);
    let args = &started[1].args;
    let resumed = args.iter().any(|arg| arg.starts_with("--resume="));
    let model = args.iter().any(|arg| arg.contains("claude-opus-4-6"));
    assert!(resumed && model, "{args:?}");
}

/// `keeps a running turn's catalog for a steer after a catalog refresh`.
#[tokio::test]
async fn a_steer_keeps_the_models_its_turn_began_with() {
    struct NoModels;
    #[async_trait]
    impl ManifestSource for NoModels {
        async fn fetch(&self) -> Option<Vec<u8>> {
            let none = json!({"version": 1, "updatedAt": "2100-01-01T00:00:00Z",
                "currentModels": {}, "providers": {"claudeAgent": {"profiles": {}, "models": []}}});
            Some(none.to_string().into_bytes())
        }
    }
    let models = Arc::new(ClaudeModels::new(Arc::new(NoModels), || Place {
        cache: None,
        clock: Arc::new(ManualClock::at(0)),
        checks: Box::new(|| true),
    }));
    let temp = tempfile::tempdir().unwrap();
    let scripts = Scripts::default();
    let init = json!({"type": "system", "subtype": "init", "uuid": "u"});
    let result = json!({"type": "result", "subtype": "success", "is_error": false,
        "uuid": "r", "result": "done"});
    let script = Script::new().initialize().expect_user().send(init);
    let script = script.expect_user().step(Step::Wait("end".to_owned()));
    scripts.push(script.send(result));
    let setup = Setup {
        models: Some(Arc::clone(&models)),
        ..Setup::default()
    };
    let mut session = Session::open(temp.path(), setup, scripts).await;
    let selection = json!({"model": "claude-sonnet-4-6",
        "options": [{"id": "effort", "value": "ultrathink"}]});
    session
        .start(&json!({"text": "Hello", "selection": selection}))
        .await;
    session
        .until(|event| event["providerTurn"]["id"].is_string())
        .await;
    assert!(models.force_refresh().await.listed().is_empty());
    session.steer(&json!({"text": "Keep going"})).await.unwrap();
    session.scripts.played.gates.open("end");
    session.terminal().await;
    let lines = session.scripts.played.lines();
    let steered = lines
        .iter()
        .rfind(|line| line.contains("Keep going"))
        .unwrap();
    assert!(steered.contains(r"Ultrathink:\nKeep going"), "{steered}");
}

/// What a workflow with one agent says, with its transcripts in `transcripts`.
fn workflow_run(transcripts: &Path, resumed: bool) -> Script {
    let init = json!({"type": "system", "subtype": "init", "uuid": "u"});
    // The frames of one run: its call, its start, its launch and its agent.
    let run = |tool: &str, task: &str, cached: bool| {
        let call = json!({"type": "tool_use", "id": tool, "name": "Workflow", "input": {}});
        let call = json!({"type": "assistant", "uuid": format!("call-{task}"),
            "parent_tool_use_id": null,
            "message": {"id": format!("m-{task}"), "role": "assistant", "content": [call]}});
        let started = json!({"type": "system", "subtype": "task_started",
            "uuid": format!("start-{task}"), "task_id": task, "tool_use_id": tool,
            "description": "Review", "task_type": "local_workflow",
            "workflow_name": "review", "prompt": "review"});
        let launched = json!({"type": "tool_result", "tool_use_id": tool, "content": "Launched."});
        let launched = json!({"type": "user", "uuid": format!("launch-{task}"),
            "parent_tool_use_id": null,
            "message": {"role": "user", "content": [launched]},
            "tool_use_result": {"status": "async_launched", "taskType": "local_workflow",
                "taskId": task, "runId": "wf_1", "transcriptDir": transcripts,
                "scriptPath": "/nonexistent/review.js", "workflowName": "review"}});
        let mut member = json!({"type": "workflow_agent", "index": 0, "label": "reader",
            "state": "done", "phaseIndex": 0, "phaseTitle": "Read", "agentId": "a1",
            "promptPreview": "Read a.ts"});
        if cached {
            member["cached"] = json!(true);
        }
        let progress = json!({"type": "system", "subtype": "task_progress",
            "uuid": format!("progress-{task}"), "task_id": task, "tool_use_id": tool,
            "description": "Read",
            "usage": {"total_tokens": 1, "tool_uses": 0, "duration_ms": 1},
            "workflow_progress": [{"type": "workflow_phase", "index": 0, "title": "Read"},
                member]});
        [call, started, launched, progress]
    };
    let ended = json!({"type": "system", "subtype": "task_notification", "uuid": "n",
        "task_id": "w1", "tool_use_id": "toolu_w", "status": "completed",
        "output_file": "", "summary": "Read."});
    let result = json!({"type": "result", "subtype": "success", "is_error": false,
        "uuid": "r", "result": "done"});
    let mut script = Script::new().initialize().expect_user().send(init);
    for frame in run("toolu_w", "w1", false) {
        script = script.send(frame);
    }
    if !resumed {
        return script.send(ended).send(result);
    }
    let again = run("toolu_w2", "w2", true);
    let repeated = again[3].clone();
    for frame in again {
        script = script.send(frame);
    }
    let script = script.step(Step::Wait("grown".to_owned()));
    script.send(repeated).send(ended).send(result)
}

/// The messages of the workflow's agent, by id, after one turn of a new session
/// in `dir`.
async fn agent_replies(dir: &Path, transcripts: &Path) -> IndexMap<String, String> {
    let scripts = Scripts::default();
    scripts.push(workflow_run(transcripts, false));
    let mut session = Session::open(dir, Setup::default(), scripts).await;
    session.start(&json!({"text": "Run it"})).await;
    session.terminal().await;
    session.runtime.close().await;
    session.rest().await;
    let messages = session.events.iter();
    let messages = messages.filter(|event| event["message"]["role"] == "assistant");
    let messages: Vec<&Value> = messages.map(|event| &event["message"]).collect();
    // Those of the agent's own thread.
    let last = messages
        .iter()
        .find(|message| message["text"] == "FINAL ANSWER");
    let thread = &last.expect("the agent's answer")["threadId"];
    let messages = messages
        .iter()
        .filter(|message| message["threadId"] == *thread);
    messages
        .map(|message| {
            let text = |key: &str| message[key].as_str().unwrap().to_owned();
            (text("id"), text("text"))
        })
        .collect()
}

/// `reads a settled workflow transcript past the 512KB cap and re-reads across
/// restart without new item ids`.
#[tokio::test]
async fn a_long_workflow_transcript_is_read_whole_and_the_same_again() {
    let temp = tempfile::tempdir().unwrap();
    let transcripts = temp
        .path()
        .join("home/.claude/projects/p/s/subagents/workflows/wf_1");
    std::fs::create_dir_all(&transcripts).unwrap();
    let line = |uuid: String, id: String, text: String| {
        let message = json!({"id": id, "role": "assistant", "stop_reason": null,
            "content": [{"type": "text", "text": text}]});
        format!(
            "{}\n",
            json!({"type": "assistant", "uuid": uuid, "message": message,
                "timestamp": "2026-01-02T03:04:06.000Z"})
        )
    };
    let filler = "x".repeat(16 * 1024);
    let mut text: String = (0..80)
        .map(|n| {
            line(
                format!("line-{n}"),
                format!("msg_{n}"),
                format!("{n} {filler}"),
            )
        })
        .collect();
    text += &line(
        "line-final".into(),
        "msg_final".into(),
        "FINAL ANSWER".into(),
    );
    std::fs::write(transcripts.join("agent-a1.jsonl"), text).unwrap();

    let before = agent_replies(temp.path(), &transcripts).await;
    assert_eq!(before.len(), 81);
    assert_eq!(before.values().last().unwrap(), "FINAL ANSWER");
    let after = agent_replies(temp.path(), &transcripts).await;
    assert_eq!(
        before.keys().collect::<Vec<_>>(),
        after.keys().collect::<Vec<_>>()
    );
}

/// `gives a resumed run's reused answer its own message, without the earlier
/// work`.
#[tokio::test]
async fn a_resumed_workflow_reuses_an_answer_as_a_message_of_its_own() {
    let temp = tempfile::tempdir().unwrap();
    let transcripts = temp
        .path()
        .join("home/.claude/projects/p/s/subagents/workflows/wf_1");
    std::fs::create_dir_all(&transcripts).unwrap();
    let line = |uuid: &str, role: &str, id: Option<&str>, content: Value| {
        let mut message = json!({"role": role, "content": content});
        if let Some(id) = id {
            message["id"] = json!(id);
        }
        let time = "2026-01-02T03:04:06.000Z";
        let line = json!({"type": role, "uuid": uuid, "message": message, "timestamp": time});
        format!("{line}\n")
    };
    let said = |text: &str| json!([{"type": "text", "text": text}]);
    let thinking = json!([{"type": "thinking", "thinking": "List the files first."}]);
    let call = json!([{"type": "tool_use", "id": "toolu_ls", "name": "Bash",
        "input": {"command": "ls"}}]);
    let listed = json!([{"type": "tool_result", "tool_use_id": "toolu_ls",
        "content": "README.md"}]);
    let transcript = line("u", "user", None, json!("Reply with exactly: A1"))
        + &line("t", "assistant", Some("msg_a1"), thinking)
        + &line("c", "assistant", Some("msg_a1"), call)
        + &line("r", "user", None, listed)
        + &line(
            "a",
            "assistant",
            Some("msg_reply"),
            said("A1 found README.md"),
        );
    let file = transcripts.join("agent-a1.jsonl");
    std::fs::write(&file, &transcript).unwrap();

    let scripts = Scripts::default();
    scripts.push(workflow_run(&transcripts, true));
    let mut session = Session::open(temp.path(), Setup::default(), scripts).await;
    session
        .start(&json!({"text": "Run it, then resume it"}))
        .await;
    // The second run's agent has its answer.
    let mut answered = Vec::new();
    while answered.len() < 2 {
        let event = session
            .until(|event| event["message"]["text"] == "A1 found README.md")
            .await;
        let thread = event["message"]["threadId"].clone();
        if !answered.iter().any(|(known, _)| *known == thread) {
            answered.push((thread, event["message"]["id"].clone()));
        }
    }
    assert_ne!(answered[0].1, answered[1].1);
    let more = line("m", "assistant", Some("msg_reply"), said("and LICENSE"));
    std::fs::write(&file, transcript + &more).unwrap();
    session.scripts.played.gates.open("grown");
    session.terminal().await;
    let second = &answered[1].0;
    let longer = session.events.iter().any(|event| {
        event["message"]["threadId"] == *second
            && event["message"]["text"] == "A1 found README.md\nand LICENSE"
    });
    assert!(longer, "a block read later extends the reply");
    let mut items = IndexMap::new();
    for event in &session.events {
        let item = &event["turnItem"];
        if item["threadId"] == *second {
            let id = item["id"].as_str().unwrap().to_owned();
            items.insert(id, item["type"].as_str().unwrap().to_owned());
        }
    }
    let kinds: Vec<&str> = items.values().map(String::as_str).collect();
    assert_eq!(kinds, ["user_message", "assistant_message"]);
}

/// Runs `/compact` on a copy in which the CLI first answers its own note on a
/// task that still runs in the original, as Claude Code 2.1.346 to 2.1.358 do.
/// `then` is what follows the note, made of the lines of a compaction that works.
async fn copy_with_a_note(
    dir: &Path,
    then: impl FnOnce(&[Value]) -> Vec<Value>,
) -> (Session, Result<Option<PreparedCompaction>, AdapterError>) {
    let cases = recorded_turns();
    let case = cases
        .iter()
        .find(|case| case["name"] == "a copy that is not used")
        .unwrap();
    let note = "<task-notification>\n<task-id>bk9</task-id>\n<note>This conversation is a copy. \
                This background work belongs to the original conversation, and its result goes \
                there. Don't wait for it here.</note>\n</task-notification>";
    let queued = |operation: &str, content: Value| {
        let mut row = json!({"type": "queue-operation", "operation": operation});
        if !content.is_null() {
            row["content"] = content;
        }
        row
    };
    let works = case["play"][1][0].as_array().unwrap();
    let mut answered = works.last().unwrap().clone();
    answered
        .as_object_mut()
        .unwrap()
        .shift_remove("local_command");
    answered["origin"] = json!({"kind": "task-notification"});
    let mut play = vec![
        json!({"rows": [
            queued("enqueue", json!(note)),
            queued("dequeue", Value::Null),
            {
                "type": "user", "uuid": "00000000-0000-4000-8000-000000000950",
                "parentUuid": "00000000-0000-4000-8000-000000000110", "isSidechain": false,
                "message": {"role": "user", "content": note}, "isMeta": true,
                "origin": {"kind": "task-notification"}, "rowSource": "harness",
                "queueSkipAttachments": true, "queueTranscriptOnly": true,
            },
            queued("enqueue", json!("/compact")),
            queued("dequeue", Value::Null),
        ]}),
        answered,
    ];
    play.extend(then(works));
    let scripts = Scripts::default();
    scripts.push(script(&case["runs"][0], &case["play"][0]));
    scripts.push(script(&case["runs"][1], &json!([play])));
    let setup = Setup {
        background_compaction: true,
        ..Setup::default()
    };
    let mut session = Session::open(dir, setup, scripts).await;
    session.start(&json!({"text": "Hello"})).await;
    session.terminal().await;
    let saved = &case["steps"][1]["prepare"]["transcript"];
    session.write_transcript(saved.as_array().unwrap());
    let selection = crate::session::selection(&case["selection"]);
    let preparing = session
        .runtime
        .prepare_compaction(&session.thread, &selection);
    let prepared = soon("the copy", preparing).await;
    (session, prepared)
}

fn transcripts_left(session: &Session) -> usize {
    let files = std::fs::read_dir(session.transcripts()).unwrap();
    let files = files.map(|file| file.unwrap().path());
    files
        .filter(|path| path.extension().is_some_and(|it| it == "jsonl"))
        .count()
}

/// The result of the note's turn is not the one of `/compact`. A copy that was
/// applied goes too when the thread then does not move to it: turn start only
/// keeps it once that is written.
#[tokio::test]
async fn a_copy_that_first_answers_a_note_is_compacted_and_applied() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().canonicalize().unwrap();
    let (session, prepared) = copy_with_a_note(&dir, <[Value]>::to_vec).await;
    let prepared = prepared.unwrap().unwrap();
    assert!(prepared.after_token_count.is_some() && prepared.tokens_at_cut.is_some());
    let selection = crate::session::selection(&json!({"model": "claude-sonnet-4-6"}));
    let applying =
        session
            .runtime
            .apply_prepared_compaction(&session.thread, &prepared, &selection);
    assert!(soon("the apply", applying).await.unwrap().is_some());
    let discarding = session.runtime.discard_prepared_compaction(&prepared);
    soon("the discard", discarding).await;
    assert_eq!(transcripts_left(&session), 1);
}

/// The same copy when it is not adopted.
#[tokio::test]
async fn a_compacted_copy_with_a_note_goes_when_it_is_not_used() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().canonicalize().unwrap();
    let (session, prepared) = copy_with_a_note(&dir, <[Value]>::to_vec).await;
    let prepared = prepared.unwrap().unwrap();
    assert_eq!(transcripts_left(&session), 2);
    let discarding = session.runtime.discard_prepared_compaction(&prepared);
    soon("the discard", discarding).await;
    assert_eq!(transcripts_left(&session), 1);
}

/// A `/compact` that fails ends the wait at once, and the copy is deleted.
#[tokio::test]
async fn a_copy_with_a_note_that_is_not_compacted_goes() {
    let failed = |works: &[Value]| {
        let mut result = works.last().unwrap().clone();
        assert_eq!(result["local_command"], "compact");
        result["result"] = json!("Error during compaction: no");
        let row = |n: u32, kind: &str, text: &str| {
            json!({
                "type": kind, "uuid": format!("00000000-0000-4000-8000-000000000{n}"),
                "isSidechain": false, "message": {"role": "user", "content": text},
            })
        };
        let rows = json!({"rows": [
            row(951, "user", "<local-command-caveat>The command below"),
            row(952, "user", "<command-name>/compact</command-name>"),
            {"type": "system", "subtype": "local_command",
             "uuid": "00000000-0000-4000-8000-000000000953",
             "content": "<local-command-stderr>Error during compaction: no"},
        ]});
        vec![rows, result]
    };
    let inherited = json!({
        "type": "system", "subtype": "task_notification", "task_id": "bk9", "status": "stopped",
        "uuid": "00000000-0000-4000-8000-000000000505",
    });
    type Then<'a> = Box<dyn FnOnce(&[Value]) -> Vec<Value> + 'a>;
    let cases: [(&str, Then<'_>); 3] = [
        ("did not report the copy's size", Box::new(failed)),
        // A notification beside it is not mistaken for another turn.
        (
            "did not report the copy's size",
            Box::new(|works| [vec![inherited], failed(works)].concat()),
        ),
        // The CLI goes after the note's turn.
        (
            "did not compact the copy",
            Box::new(|_| vec![json!({"exit": 0})]),
        ),
    ];
    for (reason, then) in cases {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().canonicalize().unwrap();
        let (session, prepared) = copy_with_a_note(&dir, then).await;
        let refused = prepared.unwrap_err().to_string();
        assert!(refused.contains(reason), "{refused}");
        assert_eq!(transcripts_left(&session), 1, "{reason}");
    }
}
