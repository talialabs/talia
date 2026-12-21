//! Plays the recordings in `tests/fixtures` and compares every event with what
//! upstream's adapter emitted at the same step
//! (`scripts/regenerate-claude-events.sh`).

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::Arc;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use talia_claude_cli::Message;
use talia_claude_events::{
    Action, ClaudeEvents, Config, Models, NoLookup, OpenedProcess, ProcessExit, ProcessFailure,
    ProcessId, Steer, Step, Turn,
};
use talia_model::*;
use talia_prims::SeededRandom;
use talia_provider::{RuntimePolicy, StartTurn, TurnMessage};

use crate::encode;

#[derive(Deserialize)]
struct Model {
    slug: String,
    reported: String,
    #[serde(rename = "contextWindow")]
    context_window: Option<u64>,
}

struct Catalog(HashMap<String, Model>);

impl Models for Catalog {
    fn slug(&self, model: &str) -> String {
        self.0
            .get(model)
            .map_or_else(|| model.to_owned(), |known| known.slug.clone())
    }
    fn reported_slug(&self, model: &str) -> String {
        self.0
            .get(model)
            .map_or_else(|| model.to_owned(), |known| known.reported.clone())
    }
    fn context_window(&self, selection: &ModelSelection) -> Option<u64> {
        self.0.get(selection.model.as_str())?.context_window
    }
}

fn read<T: DeserializeOwned>(value: &Value) -> T {
    serde_json::from_value(value.clone()).unwrap_or_else(|error| panic!("{error}: {value}"))
}

fn text(value: &Value) -> String {
    value.as_str().unwrap().to_owned()
}

fn turn(recorded: &Value, selection: &ModelSelection) -> Turn {
    let ordinal = recorded["ordinal"].as_i64().unwrap();
    let app_thread: Thread = read(&recorded["appThread"]);
    Turn {
        input: StartTurn {
            thread_id: app_thread.id.clone(),
            app_thread,
            run_id: read(&json!(format!("run-{ordinal}"))),
            run_ordinal: ordinal,
            native_thread_has_turns: None,
            provider_turn_ordinal: ordinal,
            restart_continuation_of: None,
            resume: false,
            attempt_id: read(&json!(format!("attempt-{ordinal}"))),
            root_node_id: read(&json!(format!("node-{ordinal}"))),
            provider_thread: read(&recorded["providerThread"]),
            message: TurnMessage {
                message_id: read(&json!(format!("message-{ordinal}"))),
                text: text(&recorded["text"]),
                attachments: Vec::new(),
                created_by: "user".into(),
                creation_source: "web".into(),
                scheduled_task_id: None,
                sender_thread_id: None,
                carried_steers: Vec::new(),
            },
            inline_context_length: None,
            model_selection: selection.clone(),
            runtime_policy: RuntimePolicy {
                runtime_mode: read(&recorded["runtimeMode"]),
                interaction_mode: read(&recorded["interactionMode"]),
                cwd: recorded["cwd"].as_str().map(str::to_owned),
                approval_policy: None,
                sandbox_policy: None,
                max_runtime_mode: None,
                workspace: None,
                environment: BTreeMap::new(),
            },
            app_context: Vec::new(),
            agent_feedback: None,
        },
        prompt_uuid: recorded["promptUuid"].as_str().map(str::to_owned),
        auto_compact_window: String::new(),
        bypass_downgraded: false,
        wants_auto_mode: false,
    }
}

/// The process side: does the actions, and keeps the open processes.
struct Side {
    claude: ClaudeEvents,
    processes: Vec<Option<ProcessId>>,
    events: Vec<Value>,
}

impl Side {
    fn take(&mut self, step: Step, now: Timestamp) {
        self.events.extend(step.events.iter().map(encode::event));
        for action in step.actions {
            if let Action::CloseProcess(process) | Action::StopTurn { process, .. } = action {
                self.exited(process, ProcessExit::default(), now);
            }
        }
    }

    fn exited(&mut self, process: ProcessId, exit: ProcessExit, now: Timestamp) {
        for slot in &mut self.processes {
            if *slot == Some(process) {
                *slot = None;
                let step = self.claude.process_exited(process, exit, now);
                return self.take(step, now);
            }
        }
    }

    fn advance(&mut self, now: Timestamp) {
        while let Some(at) = self.claude.next_wakeup().filter(|at| *at <= now) {
            let step = self.claude.tick(at);
            self.take(step, at);
        }
    }
}

fn play(name: &str) -> Vec<(Value, Vec<Value>)> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(format!("{name}.ndjson"));
    let file = std::fs::read_to_string(path).unwrap();
    let mut lines = file
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap());
    let head = lines.next().unwrap();
    let selection: ModelSelection = read(&head["modelSelection"]);
    let session: ProviderSession = read(&head["session"]);
    let mut side = Side {
        claude: ClaudeEvents::new(Config {
            instance_id: session.provider_instance_id.clone(),
            session,
            models: Arc::new(Catalog(read(&head["models"]))),
            lookup: Arc::new(NoLookup),
            random: Arc::new(SeededRandom::from_text("claude events")),
        }),
        processes: Vec::new(),
        events: Vec::new(),
    };
    let mut current = None;
    let mut played = Vec::new();
    for step in lines {
        let now: Timestamp = read(&step["now"]);
        for opened in step["opened"].as_array().into_iter().flatten() {
            let process = side.claude.process_opened(OpenedProcess {
                native_thread_id: text(&opened["nativeThreadId"]),
                resumed: opened["resumed"].as_bool().unwrap(),
                permission_mode: text(&opened["permissionMode"]),
            });
            side.processes.push(Some(process));
        }
        let last = side.processes.last().copied().flatten();
        if let Some(recorded) = step.get("turn") {
            let turn = turn(recorded, &selection);
            current = Some(ClaudeEvents::turn_id(&turn.input.attempt_id));
            let step = side.claude.start_turn(turn, now).unwrap();
            side.take(step, now);
        } else if let Some(message) = step.get("message") {
            let process = match step.get("process").and_then(Value::as_u64) {
                Some(index) => side.processes[usize::try_from(index).unwrap()],
                None => last,
            };
            if let Some(process) = process {
                let step = side
                    .claude
                    .message(process, &Message::new(message.clone()), now);
                side.take(step, now);
            }
        } else if step.get("advance").is_some() {
            side.advance(now);
        } else if step.get("interrupt").is_some() {
            if side.claude.interrupt(current.as_ref().unwrap()).is_ok()
                && let Some(process) = last
            {
                side.exited(process, ProcessExit::default(), now);
            }
        } else if let Some(steer) = step.get("steer") {
            let steer = Steer {
                turn: current.clone().unwrap(),
                prompt_uuid: text(&steer["promptUuid"]),
                message_id: read(&steer["messageId"]),
                text: text(&steer["text"]),
                requeued_if_unread: steer["requeuedIfUnread"].as_bool().unwrap(),
            };
            let step = side.claude.steer(steer, now).unwrap();
            side.take(step, now);
        } else if let Some(asked) = step.get("permission") {
            let id = text(&asked["toolUseID"]);
            let input = &asked["toolInput"];
            let step = if asked["toolName"] == "ExitPlanMode" {
                side.claude.plan_proposed(&id, input, now)
            } else {
                side.claude
                    .tool_requested(&id, asked["toolName"].as_str().unwrap(), input, now)
            };
            side.take(step, now);
        } else if let Some(exit) = step.get("exit") {
            let failure = exit.as_str().map(|message| ProcessFailure {
                known_message: Some(message.to_owned()),
                ..ProcessFailure::default()
            });
            if let Some(process) = last {
                side.exited(process, ProcessExit { failure }, now);
            }
        }
        played.push((step, std::mem::take(&mut side.events)));
    }
    played
}

/// Random ids are numbered in the order they appear.
#[derive(Default)]
struct Ids(Vec<String>);

impl Ids {
    fn stable(&mut self, value: &mut Value) {
        match value {
            Value::String(text) if text.starts_with("plan:") => {
                let at = self.0.iter().position(|id| id == text).unwrap_or_else(|| {
                    self.0.push(text.clone());
                    self.0.len() - 1
                });
                *text = format!("plan:{at}");
            }
            Value::Array(items) => items.iter_mut().for_each(|item| self.stable(item)),
            Value::Object(fields) => fields.values_mut().for_each(|field| self.stable(field)),
            _ => {}
        }
    }
}

fn differences(path: &str, ours: &Value, theirs: &Value, found: &mut Vec<String>) {
    match (ours, theirs) {
        (Value::Object(a), Value::Object(b)) => {
            for key in b.keys().chain(a.keys().filter(|key| !b.contains_key(*key))) {
                let path = format!("{path}.{key}");
                match (a.get(key), b.get(key)) {
                    (Some(a), Some(b)) => differences(&path, a, b, found),
                    (a, b) => found.push(format!(
                        "{path}: ours {}, upstream {}",
                        a.map_or("absent".into(), Value::to_string),
                        b.map_or("absent".into(), Value::to_string)
                    )),
                }
            }
        }
        (Value::Array(a), Value::Array(b)) if a.len() == b.len() => {
            for (index, (a, b)) in a.iter().zip(b).enumerate() {
                differences(&format!("{path}[{index}]"), a, b, found);
            }
        }
        (Value::Number(a), Value::Number(b)) if a.as_f64() == b.as_f64() => {}
        _ if ours == theirs => {}
        _ => found.push(format!("{path}: ours {ours}, upstream {theirs}")),
    }
}

fn check(name: &str) {
    let mut found = Vec::new();
    let (mut our_ids, mut their_ids) = (Ids::default(), Ids::default());
    for (index, (step, mut ours)) in play(name).into_iter().enumerate() {
        let mut theirs: Vec<Value> = read(&step["events"]);
        for event in &mut theirs {
            // Upstream's codec writes `undefined` as null; that says nothing here.
            let fields = event.as_object_mut().unwrap();
            fields.retain(|key, value| !value.is_null() || key == "failure");
            their_ids.stable(event);
        }
        ours.iter_mut().for_each(|event| our_ids.stable(event));
        let kinds = |events: &[Value]| {
            events
                .iter()
                .map(|event| {
                    let kind = event["type"].as_str().unwrap();
                    let status = event.as_object().unwrap().values().find_map(|value| {
                        Some(format!(
                            "{} {}",
                            value.get("status")?.as_str()?,
                            value.get("type").and_then(Value::as_str).unwrap_or_default()
                        ))
                    });
                    format!("{kind} {}", status.unwrap_or_default())
                })
                .collect::<Vec<_>>()
        };
        let mut here = Vec::new();
        if ours.len() == theirs.len() {
            for (at, (ours, theirs)) in ours.iter().zip(&theirs).enumerate() {
                let kind = theirs["type"].as_str().unwrap();
                differences(&format!("[{at}] {kind}"), ours, theirs, &mut here);
            }
        } else {
            here.push(format!(
                "ours {:#?}\nupstream {:#?}",
                kinds(&ours),
                kinds(&theirs)
            ));
        }
        if !here.is_empty() {
            let mut step = step.clone();
            step.as_object_mut().unwrap().remove("events");
            let step: String = step.to_string().chars().take(400).collect();
            found.push(format!("step {index} {step}\n{}", here.join("\n")));
        }
    }
    assert!(
        found.is_empty(),
        "{} steps differ\n{}",
        found.len(),
        found.join("\n\n")
    );
}

macro_rules! recordings {
    ($($name:ident)*) => {
        $(#[test] fn $name() { check(stringify!($name)); })*

        #[test]
        fn every_recording_is_played() {
            let mut files: Vec<String> =
                std::fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures"))
                    .unwrap()
                    .map(|file| file.unwrap().path())
                    .map(|path| path.file_stem().unwrap().to_str().unwrap().to_owned())
                    .collect();
            files.sort();
            let mut played = vec![$(stringify!($name)),*];
            played.sort_unstable();
            assert_eq!(files, played);
        }
    };
}

recordings! {
    abandoned_attempts
    abandoned_tool
    api_error_result
    compaction_failed
    compaction
    execution_errors
    interrupted_text
    limits
    plans
    process_ended
    process_failed
    prompt_too_long
    proposed_plan
    reasoning_streaming
    signed_out
    silence
    steers
    subagents
    tape_claude_auto_mode
    tape_claude_idle_resume
    tape_claude_local_bash_task
    tape_claude_mcp_tool_presentation
    tape_claude_nested_subagent_model
    tape_claude_result_is_error
    tape_command_output_streaming
    tape_message_steering
    tape_multi_turn
    tape_multi_turn_restart
    tape_simple
    tape_subagent
    tape_tool_call_denied_write
    tape_tool_call_read_only
    tape_tool_call_workspace_never
    tape_turn_interrupt_mid_tool
    tape_turn_interrupt
    tape_turn_interrupt_restart
    tape_usage_limit
    tape_web_search
    task_list
    text_streaming
    tools_kinds
    tools_streaming
}
