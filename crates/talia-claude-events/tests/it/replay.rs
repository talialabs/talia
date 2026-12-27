//! Plays the recordings in `tests/fixtures` and compares every event with what
//! upstream's adapter emitted at the same step
//! (`scripts/regenerate-claude-events.sh`).

use std::collections::{BTreeMap, HashMap};
use std::io::Write as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;
use std::sync::Arc;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use talia_claude_cli::Message;
use talia_claude_events::{
    Action, ClaudeEvents, Config, Lookup, Models, OpenedProcess, ProcessExit, ProcessFailure,
    ProcessId, Steer, Step, TranscriptCursor, TranscriptRead, Turn, Unmatched,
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
    /// Recorded where a scenario asks which efforts the model offers.
    #[serde(default)]
    efforts: Vec<String>,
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
    fn offers_effort(&self, model: &str, effort: &str) -> bool {
        self.0
            .get(model)
            .is_some_and(|known| known.efforts.iter().any(|it| it == effort))
    }
}

struct Files {
    signed_out: String,
    /// Claude's folder, of a recording that has files.
    config: Option<String>,
}

impl Lookup for Files {
    fn signed_out_message(&self) -> Option<String> {
        Some(self.signed_out.clone())
    }

    fn subagent_transcripts(
        &self,
        _cwd: Option<&str>,
        native_thread_id: &str,
        agent: &str,
    ) -> Option<String> {
        let projects = Path::new(self.config.as_ref()?).join("projects");
        std::fs::read_dir(projects).ok()?.find_map(|project| {
            let folder = project
                .ok()?
                .path()
                .join(native_thread_id)
                .join("subagents");
            let file = folder.join(format!("agent-{agent}.jsonl"));
            file.exists().then(|| folder.to_string_lossy().into_owned())
        })
    }

    /// The whole lines after `from`, without the checks of the real reader.
    fn agent_launch_call(&self, _cwd: Option<&str>, folder: &str, agent: &str) -> Option<String> {
        let path = Path::new(folder).join(format!("agent-{agent}.meta.json"));
        let meta: Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
        Some(meta.get("toolUseId")?.as_str()?.to_owned())
    }

    fn agent_transcript(
        &self,
        _cwd: Option<&str>,
        folder: &str,
        agent: &str,
        from: TranscriptCursor,
    ) -> Option<TranscriptRead> {
        let path = Path::new(folder).join(format!("agent-{agent}.jsonl"));
        let found = std::fs::metadata(&path).ok()?;
        let file = (found.dev(), found.ino());
        let same = from.file == Some(file) && from.offset <= found.len();
        let start = if same { from.offset } else { 0 };
        let bytes = std::fs::read(path).ok()?.split_off(start as usize);
        let lines = bytes.iter().rposition(|byte| *byte == b'\n');
        let lines = lines.map_or(0, |at| at + 1);
        Some(TranscriptRead {
            contents: String::from_utf8_lossy(&bytes[..lines]).into_owned(),
            start,
            cursor: TranscriptCursor {
                offset: start + lines as u64,
                file: Some(file),
            },
            truncated: false,
        })
    }
}

/// Claude's folder for one replay, removed with it.
struct Folder(tempfile::TempDir);

impl Folder {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    fn path(&self) -> String {
        std::fs::canonicalize(self.0.path())
            .unwrap()
            .to_string_lossy()
            .into_owned()
    }

    /// `value` with `from` replaced by `to` in its text.
    fn moved(value: &Value, from: &str, to: &str) -> Value {
        serde_json::from_str(&value.to_string().replace(from, to)).unwrap()
    }

    /// What a step of the recording says Claude wrote.
    fn write(&self, step: &Value) {
        let file = self.0.path().join(step["file"].as_str().unwrap());
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let text = step["text"].as_str().unwrap();
        if step["replace"] == true {
            let new = file.with_extension("new");
            std::fs::write(&new, text).unwrap();
            std::fs::rename(new, file).unwrap();
        } else {
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .create(true)
                .open(file)
                .unwrap();
            file.write_all(text.as_bytes()).unwrap();
        }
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
    let wakes = recorded["wake"] == true;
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
                created_by: if wakes { "agent" } else { "user" }.into(),
                creation_source: if wakes { "provider" } else { "web" }.into(),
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
    /// The wakes that asked for a run: how to retire each, and what upstream's
    /// request says.
    wakes: Vec<(String, u64)>,
    offers: Vec<Value>,
    stops: Vec<String>,
}

impl Side {
    fn take(&mut self, step: Step, now: Timestamp) {
        self.events.extend(step.events.iter().map(encode::event));
        for action in step.actions {
            if let Action::StopTask { ref task_id, .. } = action {
                self.stops.push(task_id.clone());
            }
            if let Action::CloseProcess(process) | Action::StopTurn { process, .. } = action {
                self.exited(process, ProcessExit::default(), now);
            } else if let Action::OfferWake {
                native_thread_id,
                token,
                thread,
                provider_thread,
                detail,
                notification,
            } = action
            {
                self.wakes.push((native_thread_id, token));
                self.offers.push(json!({
                    "threadId": thread,
                    "providerThreadId": provider_thread,
                    "detail": detail,
                    "notification": notification,
                }));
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
    let folder = (head["files"] == true).then(Folder::new);
    let dir = folder.as_ref().map(Folder::path);
    let session: ProviderSession = read(&head["session"]);
    let mut side = Side {
        claude: ClaudeEvents::new(Config {
            instance_id: session.provider_instance_id.clone(),
            session,
            models: Arc::new(Catalog(read(&head["models"]))),
            lookup: Arc::new(Files {
                signed_out: text(&head["signedOutMessage"]),
                config: dir.clone(),
            }),
            random: Arc::new(SeededRandom::from_text("claude events")),
            memory: Default::default(),
        }),
        processes: Vec::new(),
        events: Vec::new(),
        wakes: Vec::new(),
        offers: Vec::new(),
        stops: Vec::new(),
    };
    let mut current = None;
    let mut played = Vec::new();
    for mut step in lines {
        if let Some(dir) = &dir
            && step.get("message").is_some()
        {
            step = Folder::moved(&step, "<config>", dir);
        }
        let now: Timestamp = read(&step["now"]);
        for opened in step["opened"].as_array().into_iter().flatten() {
            let resumed = opened["resumed"].as_bool().unwrap();
            let phase = if resumed { "resume" } else { "launch" };
            let step = side.claude.startup_phase(Some(phase), now);
            side.take(step, now);
            let opened = OpenedProcess {
                native_thread_id: text(&opened["nativeThreadId"]),
                resumed,
                permission_mode: text(&opened["permissionMode"]),
            };
            let (process, step) = side.claude.process_opened(opened, now);
            side.take(step, now);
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
            if !recorded["promptUuid"].is_null() {
                side.offered(&native, &prompt, now);
            }
        } else if let Some(wake) = step.get("retire").and_then(Value::as_u64) {
            let (native, token) = side.wakes[usize::try_from(wake).unwrap()].clone();
            let step = side.claude.retire_wake(&native, token, now);
            side.take(step, now);
        } else if let Some(tasks) = step.get("await") {
            let (_, turn) = side.claude.active_turn().unwrap();
            let native = native_thread_id(&turn.input.provider_thread);
            let (played, matched) = side.claude.await_background_tasks(
                &native,
                &read::<Vec<String>>(tasks),
                step.get("awaited").is_none_or(|awaited| awaited == true),
                step.get("needsUserAction")
                    .is_some_and(|needs| needs == true)
                    .then_some(None),
                now,
            );
            side.take(played, now);
            let why = |why| match why {
                Some(Unmatched::Finished) => "finished",
                Some(Unmatched::NeverListed) => "never_listed",
                None => "",
            };
            let (matched, unmatched) = match matched {
                Ok(matched) => (matched, ""),
                Err(reason) => (Vec::new(), why(reason)),
            };
            assert_eq!(step["matched"]["matched"], json!(matched), "{step}");
            let recorded = step["matched"].get("unmatchedKind");
            assert_eq!(
                recorded.map_or("", |kind| kind.as_str().unwrap()),
                unmatched
            );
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
        } else if step.get("file").is_some() {
            folder.as_ref().unwrap().write(&step);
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
        } else if let Some(crons) = step.get("stop").and_then(Value::as_array) {
            side.claude.session_crons(crons);
        } else if let Some(exit) = step.get("exit") {
            // The scripted error has none of the texts upstream knows.
            let failure = exit.as_str().map(|_| ProcessFailure::default());
            if let Some(process) = last {
                side.exited(process, ProcessExit { failure }, now);
            }
        }
        let stops = std::mem::take(&mut side.stops);
        let recorded = step.get("stops").cloned().unwrap_or_else(|| json!([]));
        assert_eq!(json!(stops), recorded, "{name}: {step}");
        let offers = std::mem::take(&mut side.offers);
        let recorded = step.get("offers").cloned().unwrap_or_else(|| json!([]));
        let mut unlike = Vec::new();
        differences("offers", &json!(offers), &recorded, &mut unlike);
        assert!(unlike.is_empty(), "{name}: {step}\n{}", unlike.join("\n"));
        let mut events = std::mem::take(&mut side.events);
        if let Some(dir) = &dir {
            for event in &mut events {
                *event = Folder::moved(event, dir, "<config>");
            }
            step = Folder::moved(&step, dir, "<config>");
        }
        played.push((step, events));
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
        // The redesign's: what filled a compacted conversation no longer holds.
        "breakdown" => *value == json!([]),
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
    a_long_command_ends
    organization_restricts_the_model
    gateway_503_cooldown
    gateway_503_overloaded
    gateway_429_beside_an_earlier_reset
    gateway_429_short_retry_after
    gateway_429_retry_before_last_error
    gateway_429_nested_retry
    gateway_429_without_cooldown
    mod_pane_that_wants_focus
    mod_pane_beside
    late_progress_names_the_call_before
    late_progress_names_the_call_between
    frames_before_the_subagent_starts
    workflow_after_root_api_error
    workflow_after_root_aborted_streaming
    goal_at_the_stop_hook_block_cap
    blocking_limit_allowed
    blocking_limit_rejected
    completed_without_starting
    empty_wake_result_then_the_wake
    limit_then_answer_then_api_error
    limit_then_api_error
    rejected_wake_limit
    retries_go_silent
    retries_outlast_the_budget
    two_notices_the_second_later
    two_notices_together
    wakeup_that_came_early
    a_wake_with_subagents
    abandoned_attempts
    abandoned_tool
    api_error_result
    background_command
    before_the_echo
    compaction
    compaction_failed
    execution_errors
    failed_with_work
    forked_skill
    goals
    images_and_long_output
    interrupted_text
    lifecycle_results
    limits
    lost_command_closed_behind_the_prompt
    empty_wake_around_the_prompt
    empty_wake_before_the_prompt
    notices
    notified_in_the_turn
    only_a_result
    other_session
    patches
    plans
    process_ended
    process_failed
    prompt_too_long
    proposed_plan
    reasoning_streaming
    resumed_subagent
    scheduled_jobs
    several_tasks_end
    signed_out
    silence
    steer_new_segment
    steer_unread
    steers
    stopped_with_work
    subagent_effort
    subagents
    subagents_that_go_on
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
    tape_turn_interrupt
    tape_turn_interrupt_mid_tool
    tape_turn_interrupt_restart
    tape_usage_limit
    tape_web_search
    task_list
    text_streaming
    timers_and_monitors
    tools_kinds
    tools_streaming
    waiting_for_tasks
    wake_before_the_prompt
    wake_command
    wake_never_opened
    wake_never_told
    wake_of_a_dead_process
    wake_of_a_subagent
    wake_retired
    wake_retired_before_it_opened
    wake_taken_in
    wake_that_is_over
    wakeup_beside_a_monitor
    wakeup_scheduled
    wakeup_taken_back
    workflow
    workflow_stop_reported
    workflow_stopped
    workflow_transcript_replaced
    workflow_transcripts
}
