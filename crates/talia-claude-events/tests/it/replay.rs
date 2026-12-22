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
    Action, ClaudeEvents, Config, Lookup, Models, OpenedProcess, ProcessExit, ProcessFailure,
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

struct Files {
    signed_out: String,
}

impl Lookup for Files {
    fn signed_out_message(&self) -> Option<String> {
        Some(self.signed_out.clone())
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

fn native_thread_id(thread: &ProviderThread) -> String {
    let native = json!(thread)["nativeThreadRef"]["nativeId"].clone();
    text(&native)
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

    /// The CLI took a prompt: what it weighs counts towards the attachments.
    fn offered(&mut self, native: &str, prompt: &str, now: Timestamp) {
        let (bytes, pages) = self.claude.attachments_used(native);
        let bytes = bytes + json!(prompt).to_string().len() as u64;
        let step = self.claude.set_attachments_used(native, bytes, pages, now);
        self.take(step, now);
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
            lookup: Arc::new(Files {
                signed_out: text(&head["signedOutMessage"]),
            }),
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
            let resumed = opened["resumed"].as_bool().unwrap();
            let phase = if resumed { "resume" } else { "launch" };
            let step = side.claude.startup_phase(Some(phase), now);
            side.take(step, now);
            let process = side.claude.process_opened(OpenedProcess {
                native_thread_id: text(&opened["nativeThreadId"]),
                resumed,
                permission_mode: text(&opened["permissionMode"]),
            });
            side.processes.push(Some(process));
        }
        let last = side.processes.last().copied().flatten();
        if let Some(recorded) = step.get("turn") {
            let turn = turn(recorded, &selection);
            current = Some(ClaudeEvents::turn_id(&turn.input.attempt_id));
            let prompt = turn.input.message.text.clone();
            let native = native_thread_id(&turn.input.provider_thread);
            let step = side.claude.start_turn(turn, now).unwrap();
            side.take(step, now);
            side.offered(&native, &prompt, now);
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
                attachments: (steer["text"].to_string().len() as u64, 0),
                app_context: None,
            };
            let uuid = steer.prompt_uuid.clone();
            let step = side.claude.steer(steer, now).unwrap();
            side.take(step, now);
            let step = side.claude.steer_sent(&uuid, now);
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
            // The scripted error has none of the texts upstream knows.
            let failure = exit.as_str().map(|_| ProcessFailure::default());
            if let Some(process) = last {
                side.exited(process, ProcessExit { failure }, now);
            }
        }
        played.push((step, std::mem::take(&mut side.events)));
    }
    played
}

/// The random end of a plan's id is numbered in the order of appearance, as
/// the recording has it.
fn number_plans(value: &mut Value, seen: &mut Vec<String>) {
    match value {
        Value::String(text) if text.starts_with("plan:") => {
            let (scope, id) = text.rsplit_once(':').unwrap();
            assert_eq!(id.len(), 36, "{text}");
            let at = seen
                .iter()
                .position(|known| known == id)
                .unwrap_or_else(|| {
                    seen.push(id.to_owned());
                    seen.len() - 1
                });
            *text = format!("{scope}:{at}");
        }
        Value::Array(items) => items.iter_mut().for_each(|item| number_plans(item, seen)),
        Value::Object(fields) => fields
            .values_mut()
            .for_each(|field| number_plans(field, seen)),
        _ => {}
    }
}

/// Upstream leaves these out while it has nothing to say; `talia-contracts`
/// cannot yet, and writes the default. Goes away when it can.
fn is_default(key: &str, value: &Value) -> bool {
    match key {
        "contextUsage" | "goal" => value.is_null(),
        "extensionStatuses" | "pendingBackgroundTasks" => *value == json!([]),
        _ => false,
    }
}

fn differences(path: &str, ours: &Value, theirs: &Value, found: &mut Vec<String>) {
    match (ours, theirs) {
        (Value::Object(a), Value::Object(b)) => {
            for key in b.keys().chain(a.keys().filter(|key| !b.contains_key(*key))) {
                let path = format!("{path}.{key}");
                match (a.get(key), b.get(key)) {
                    (Some(a), Some(b)) => differences(&path, a, b, found),
                    (Some(value), None) if is_default(key, value) => {}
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

/// The list of background tasks is not built yet (docs/design/as-built), so
/// what upstream says only because of it is left out: updates of the thread
/// after a line about tasks, or at an exit with tasks left, and the list itself.
fn without_background_tasks(step: &Value, ours: &mut Vec<Value>, theirs: &mut Vec<Value>) {
    let subtype = &step["message"]["subtype"];
    let tells_of_tasks = [
        "task_started",
        "task_notification",
        "background_tasks_changed",
    ]
    .iter()
    .any(|told| subtype == told);
    let is_thread = |event: &Value| event["type"] == "provider_thread.updated";
    let lists = |event: &Value| {
        let tasks = &event["providerThread"]["pendingBackgroundTasks"];
        tasks.as_array().is_some_and(|tasks| !tasks.is_empty())
    };
    if tells_of_tasks {
        ours.retain(|event| !is_thread(event));
        theirs.retain(|event| !is_thread(event));
    } else if step.get("exit").is_some() {
        theirs.retain(|event| !(is_thread(event) && lists(event)));
    } else if theirs.iter().any(lists) {
        for event in ours
            .iter_mut()
            .chain(theirs)
            .filter(|event| is_thread(event))
        {
            let thread = event["providerThread"].as_object_mut().unwrap();
            thread.remove("pendingBackgroundTasks");
        }
    }
}

fn check(name: &str) {
    let mut found = Vec::new();
    let mut plans = Vec::new();
    for (index, (step, mut ours)) in play(name).into_iter().enumerate() {
        let mut theirs: Vec<Value> = read(&step["events"]);
        for event in &mut theirs {
            // Upstream's codec writes `undefined` as null; that says nothing here.
            let fields = event.as_object_mut().unwrap();
            fields.retain(|key, value| !value.is_null() || key == "failure");
        }
        without_background_tasks(&step, &mut ours, &mut theirs);
        ours.iter_mut()
            .for_each(|event| number_plans(event, &mut plans));
        let kinds = |events: &[Value]| {
            events
                .iter()
                .map(|event| {
                    let kind = event["type"].as_str().unwrap();
                    let status = event.as_object().unwrap().values().find_map(|value| {
                        Some(format!(
                            "{} {}",
                            value.get("status")?.as_str()?,
                            value
                                .get("type")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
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
    background_command
    before_the_echo
    compaction_failed
    compaction
    execution_errors
    goals
    images_and_long_output
    interrupted_text
    limits
    notices
    only_a_result
    other_session
    patches
    plans
    process_ended
    process_failed
    prompt_too_long
    proposed_plan
    reasoning_streaming
    signed_out
    silence
    steer_new_segment
    steers
    steer_unread
    subagents
    tape_claude_auto_mode
    tape_claude_auto_mode_unavailable
    tape_claude_background_subagent_after_root
    tape_claude_background_subagent_lifecycle
    tape_claude_background_task_interrupt
    tape_claude_compact_after_peer_turn
    tape_claude_compact_after_peer_turn_no_echo
    tape_claude_idle_resume
    tape_claude_local_bash_task
    tape_claude_mcp_tool_presentation
    tape_claude_nested_subagent_model
    tape_claude_result_is_error
    tape_claude_subagent_resume_after_restart
    tape_command_output_streaming
    tape_message_steering
    tape_multi_turn
    tape_multi_turn_restart
    tape_simple
    tape_subagent
    tape_tool_call_denied_write
    tape_tool_call_read_only
    tape_tool_call_read_only_on_request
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
