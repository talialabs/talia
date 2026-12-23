//! Compares what a command stores with the rows it stored in upstream.

use std::time::Duration;

use serde_json::{Value, json};
use talia_app::Phase;
use talia_kernel::{
    DelegationHooks, DispatchError, EffectHandler, MissedEnd, PendingEffect, Reactor,
};
use talia_model::*;
use talia_provider::{CompactionSource, CompactionStart};

use crate::world::{World, answer};

const LEN: usize = 36;

fn is_uuid(text: &[u8]) -> bool {
    text.iter().enumerate().all(|(index, byte)| match index {
        8 | 13 | 18 | 23 => *byte == b'-',
        _ => byte.is_ascii_hexdigit(),
    })
}

/// The text with every random id that `known` lacks replaced by the number of
/// its first appearance, so that two servers' ids compare.
pub fn numbered(text: &str, known: &str) -> String {
    let (mut out, mut seen, mut rest) = (String::new(), Vec::new(), text);
    while let Some(first) = rest.chars().next() {
        let id = rest.get(..LEN).filter(|id| is_uuid(id.as_bytes()));
        let Some(id) = id.filter(|id| !known.contains(id)) else {
            out.push(first);
            rest = &rest[first.len_utf8()..];
            continue;
        };
        let place = seen.iter().position(|other| *other == id);
        let place = place.unwrap_or_else(|| {
            seen.push(id);
            seen.len() - 1
        });
        out.push_str(&format!("uuid#{place}"));
        rest = &rest[LEN..];
    }
    out
}

/// What of an event's row the decision made.
fn event(row: &Value) -> Value {
    json!({
        "id": row["event_id"],
        "type": row["event_type"],
        "thread": row["stream_id"],
        "at": row["occurred_at"],
        "command": row["command_id"],
        "payload": row["payload_json"],
        "metadata": row["metadata_json"],
    })
}

fn effect(row: &Value) -> Value {
    json!({
        "id": row["effect_id"],
        "command": row["command_id"],
        "thread": row["thread_id"],
        "request": row["payload_json"],
        "status": row["status"],
        "at": row["available_at"],
    })
}

/// The rows as text, a line for each value, so that a difference is short.
fn lines(rows: &[Value], of: fn(&Value) -> Value, known: &str) -> Vec<String> {
    let mut text = String::new();
    for row in rows {
        for (key, value) in of(row).as_object().unwrap() {
            let value = value.as_str().unwrap_or("null");
            // One field a line: payloads are long.
            text.push_str(&format!("{key}: {}\n", value.replace(",\"", ",\n  \"")));
        }
    }
    numbered(&text, known).lines().map(str::to_owned).collect()
}

fn same(name: &str, what: &str, mine: &[String], theirs: &[String]) {
    let at = { mine.iter().zip(theirs) }.position(|(mine, theirs)| mine != theirs);
    let at = at.or((mine.len() != theirs.len()).then_some(mine.len().min(theirs.len())));
    if let Some(at) = at {
        let part = |lines: &[String]| {
            let from = at.saturating_sub(12).min(lines.len());
            lines[from..(at + 6).min(lines.len())].join("\n")
        };
        let (mine, theirs) = (part(mine), part(theirs));
        panic!("{name}: {what}, line {at}\n--- mine\n{mine}\n--- upstream\n{theirs}");
    }
}

/// A log stores a prompt it has just stored once, and later names that event.
/// This server's log did not see what upstream's stored before the case.
fn without_repeated_prompts(mine: &[Value], theirs: &[Value]) -> (Vec<Value>, Vec<Value>) {
    let payload = |row: &Value| row["payload_json"].as_str().unwrap().to_owned();
    let named =
        |text: &str| { text.split_once(",\"promptSequence\":") }.map(|(at, _)| format!("{at}}}"));
    let blank = |text: &str| {
        let prompt = serde_json::from_str::<Value>(text).unwrap()["prompt"].to_string();
        text.replacen(&format!("\"prompt\":{prompt}"), "\"prompt\":\"\"", 1)
    };
    let cut = |(mine, theirs): (&Value, &Value)| {
        let (mut mine, mut theirs) = (mine.clone(), theirs.clone());
        if let Some(text) = named(&payload(&theirs)) {
            theirs["payload_json"] = json!(text);
            let text = payload(&mine);
            mine["payload_json"] = json!(named(&text).unwrap_or_else(|| blank(&text)));
        }
        (mine, theirs)
    };
    mine.iter().zip(theirs).map(cut).unzip()
}

pub fn same_events(answer: &Value, mine: &[Value], theirs: &[Value]) {
    let (name, known) = (answer["name"].as_str().unwrap(), known(answer));
    let types = |rows: &[Value]| -> Vec<String> {
        let of = |row: &Value| format!("{} {}", row["event_type"], row["stream_id"]);
        rows.iter().map(of).collect()
    };
    assert_eq!(types(mine), types(theirs), "{name}: events");
    let (mine, theirs) = without_repeated_prompts(mine, theirs);
    let (mine, theirs) = (lines(&mine, event, &known), lines(&theirs, event, &known));
    same(name, "events", &mine, &theirs);
}

pub fn same_effects(answer: &Value, mine: &[Value], theirs: &[Value]) {
    let (name, known) = (answer["name"].as_str().unwrap(), known(answer));
    let (mine, theirs) = (lines(mine, effect, &known), lines(theirs, effect, &known));
    same(name, "effects", &mine, &theirs);
}

fn known(answer: &Value) -> String {
    answer["before"].to_string()
}

pub fn rows(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

pub fn command_of(answer: &Value) -> Command {
    let sent = answer["command"].clone();
    match serde_json::from_value::<ClientCommand>(sent.clone()) {
        Ok(command) => Command::from(command),
        // The server's own commands are no client's.
        Err(client) => serde_json::from_value::<InternalCommand>(sent)
            .map(Command::from)
            .unwrap_or_else(|internal| panic!("{client}; {internal}")),
    }
}

/// An error as `upstream-decide` describes one.
fn error_json(error: &DispatchError) -> Value {
    let (tag, cause) = match error {
        DispatchError::Dispatch { cause, .. } => ("OrchestratorDispatchError", cause.as_ref()),
        DispatchError::Rejected { cause, .. } => {
            ("OrchestratorCommandRejectedError", cause.as_ref())
        }
        DispatchError::Projection { cause, .. } => ("OrchestratorProjectionError", cause.as_ref()),
        DispatchError::Adapter { cause, .. } => {
            ("OrchestratorProviderAdapterError", cause.as_ref())
        }
        other => panic!("{other:?}"),
    };
    let mut out = json!({ "tag": tag, "message": error.to_string() });
    if let Some(cause) = cause {
        out["cause"] = json!(cause.to_string());
    }
    out
}

/// Sends the case's command and checks that it stores what upstream stored, or
/// is refused with the same words.
pub async fn command_matches(name: &str) -> World {
    let answer = answer(name);
    let world = World::of(&answer).await;
    let command = command_of(&answer);
    let id = command.command_id().to_string();
    let result = world.dispatch(command).await;
    let mut upstream = answer["result"]["error"].clone();
    match result {
        Ok(_) => assert_eq!(upstream, Value::Null, "{name}: upstream refused"),
        Err(error) => {
            let fields = upstream.as_object_mut();
            let fields = fields.unwrap_or_else(|| panic!("{name}: upstream accepted: {error:?}"));
            fields.remove("fields");
            // A cause that is an error of its own reads as its message.
            if let Some(message) = upstream["cause"].get("message") {
                upstream["cause"] = message.clone();
            }
            assert_eq!(error_json(&error), upstream, "{name}");
        }
    }
    let mine = |table: &str, order: &str| {
        format!("SELECT * FROM {table} WHERE command_id = '{id}' ORDER BY {order}")
    };
    let events = world.rows(&mine("orchestration_events", "sequence")).await;
    same_events(&answer, &events, rows(&answer["events"]));
    // As upstream's tool reads them: along the index of the command.
    let effects = mine("orchestration_v2_effect_outbox", "effect_id");
    let effects = world.rows(&effects).await;
    same_effects(&answer, &effects, rows(&answer["effects"]));
    world
}

/// A background compaction that is being made of the child's session.
fn hold_a_copy(world: &World, answer: &Value) {
    let of_a_child = |table: &str| {
        let rows = rows(&answer["before"]["tables"][table]).iter();
        let found = rows
            .into_iter()
            .find(|row| row["thread_id"] != "thread:parent");
        found.expect("a child").clone()
    };
    let session = of_a_child("orchestration_v2_projection_provider_sessions");
    let thread = payload(&of_a_child("orchestration_v2_projection_threads"));
    let text = |value: &Value| value.as_str().expect("a text").to_owned();
    let start = CompactionStart {
        app_thread_id: ThreadId::new(text(&thread["id"])).expect("a thread"),
        provider_thread_id: ProviderThreadId::new(text(&thread["activeProviderThreadId"]))
            .expect("a provider thread"),
    };
    let attempt = world
        .compactions
        .reserve(start.clone())
        .expect("nothing held");
    let source = CompactionSource {
        app_thread_id: start.app_thread_id,
        provider_thread_id: start.provider_thread_id,
        provider_session_id: ProviderSessionId::new(text(&session["provider_session_id"]))
            .expect("a session"),
        provider_instance_id: serde_json::from_value(session["provider_instance_id"].clone())
            .expect("an instance"),
        source_native_thread_id: "native".to_owned(),
        model_selection: serde_json::from_value(thread["modelSelection"].clone()).expect("a model"),
        requires_unpinned_head: true,
        used_tokens_at_cut: 0,
    };
    assert!(world.compactions.begin(attempt, source));
}

/// Stores what the agent of a watched case reported, the first `reported` writes,
/// tells the crate of the runs that ended, and checks that all that follows is
/// what followed in upstream.
pub async fn reaction_matches(name: &str, reported: usize) -> World {
    let answer = answer(name);
    let world = World::of(&answer).await;
    if name.ends_with("-with-a-copy") {
        hold_a_copy(&world, &answer);
    }
    world.send_wakes().await;
    let mut ended = Vec::new();
    let mut settled = Vec::new();
    let mut before = 0;
    for write in &rows(&answer["writes"])[..reported] {
        let events: Vec<Event> = serde_json::from_value(write["events"].clone()).unwrap();
        before += events.len();
        ended.extend(events.iter().filter_map(|event| match &event.body {
            EventBody::RunUpdated(run) if run.completed_at.is_some() => Some(run.clone()),
            _ => None,
        }));
        settled.extend(world.store(events).await);
    }
    let theirs = &rows(&answer["events"])[before..];
    let from = world.last_sequence().await;
    let hooks = world.services.delegation.get().unwrap();
    for run in &ended {
        hooks.run_ended(run).await.unwrap();
        hooks.child_run_ended(&run.thread_id, run).await.unwrap();
    }
    for event in &settled {
        if !react(&world, event).await {
            continue;
        }
        // It has a queue of its own for wakes, which nothing sends.
        let dispatcher = world.services.dispatcher.get();
        let parent = ThreadId::new("thread:parent").unwrap();
        let lock = dispatcher.lock_thread(&parent).await;
        hooks.offer_deliveries(&lock).await.unwrap();
    }
    world.wait_for(from, theirs.len()).await;
    let mine =
        format!("SELECT * FROM orchestration_events WHERE sequence > {from} ORDER BY sequence");
    same_events(&answer, &world.rows(&mine).await, theirs);
    let is_reported = |row: &&Value| {
        let command = row["command_id"].as_str().unwrap_or_default();
        command.starts_with("command:effect:")
    };
    let effects = rows(&answer["effects"])
        .iter()
        .filter(|row| !is_reported(row));
    let effects: Vec<Value> = effects.cloned().collect();
    let known = rows(&answer["before"]["tables"]["orchestration_v2_effect_outbox"]).len();
    let mine = format!(
        "SELECT * FROM orchestration_v2_effect_outbox ORDER BY rowid LIMIT -1 OFFSET {known}"
    );
    same_effects(&answer, &world.rows(&mine).await, &effects);
    world
}

fn is_task(event: &Value) -> bool {
    let payload = &event["payload"];
    event["type"] == "subagent.updated" && payload["origin"] == "app_owned"
        || payload["type"] == "notification" && payload["status"] == "interrupted"
}

/// The task that an event stores.
pub fn task_of(row: &Value) -> Option<Value> {
    (row["event_type"] == "subagent.updated").then(|| payload(row))
}

/// Whether a wake's command stored this.
pub fn of_wake(row: &Value) -> bool {
    let command = row["command_id"].as_str().unwrap_or_default();
    command.contains(":delegated-completion:")
}

fn payload(row: &Value) -> Value {
    serde_json::from_str(row["payload_json"].as_str().unwrap()).unwrap()
}

/// Stores what a child's agent reported in a watched case, the first `writes`
/// writes: the run that ended, and all that followed in upstream.
pub async fn report(world: &World, answer: &Value, writes: usize) -> (Run, Vec<Value>) {
    let writes = &rows(&answer["writes"])[..writes];
    let events = writes.iter().flat_map(|write| rows(&write["events"]));
    let events: Vec<Event> = { events.cloned() }
        .map(|event| serde_json::from_value(event).unwrap())
        .collect();
    let ended = events.iter().find_map(|event| match &event.body {
        EventBody::RunUpdated(run) if run.completed_at.is_some() => Some(run.as_ref().clone()),
        _ => None,
    });
    let count = world.store(events).await.len();
    let theirs = rows(&answer["events"])[count..].to_vec();
    (ended.expect("a run that ended"), theirs)
}

/// An event as another part of upstream's server stored it.
fn reported(row: &Value) -> Event {
    let mut event: Value =
        serde_json::from_str(row["metadata_json"].as_str().unwrap()).unwrap_or(json!({}));
    let fields = event.as_object_mut().unwrap();
    fields.insert("id".into(), row["event_id"].clone());
    fields.insert("type".into(), row["event_type"].clone());
    fields.insert("threadId".into(), row["stream_id"].clone());
    fields.insert("occurredAt".into(), row["occurred_at"].clone());
    fields.insert("payload".into(), payload(row));
    serde_json::from_value(event).unwrap()
}

/// Stores what followed in upstream when a turn of the parent ended, but for what
/// became of the tasks and the wakes that were sent: that must come from here, once,
/// however often the end is told.
pub async fn settled_matches(name: &str) -> World {
    let answer = answer(name);
    let world = World::of(&answer).await;
    world.send_wakes().await;
    let ours: Vec<&Value> = { rows(&answer["writes"]).iter() }
        .map(|write| &write["events"])
        .filter(|events| rows(events).iter().any(is_task))
        .flat_map(rows)
        .map(|event| &event["id"])
        .collect();
    let is_ours = |row: &Value| ours.contains(&&row["event_id"]) || of_wake(row);
    let all = rows(&answer["events"]);
    let theirs: Vec<Value> = all.iter().filter(|row| is_ours(row)).cloned().collect();
    let first = all.iter().position(is_ours).unwrap_or(all.len());
    let over = |row: &&Value| {
        let is_run = row["event_type"] == "run.updated" && !is_ours(row);
        is_run && !payload(row)["completedAt"].is_null()
    };
    let run = all
        .iter()
        .find(over)
        .map(payload)
        .expect("a run that ended");
    let ended: Run = serde_json::from_value(run).unwrap();
    let (before, after) = all.split_at(first);
    // What the next turn reports names records that are not the same here.
    let after = { after.iter().filter(|row| !is_ours(row)) }.filter(|row| {
        let of = payload(row);
        of["runId"] == ended.id.as_str() || of["id"] == ended.id.as_str()
    });

    let mut told = world
        .store(before.iter().map(reported).collect())
        .await
        .len();
    let from = world.last_sequence().await - i64::try_from(told).unwrap();
    let hooks = world.services.delegation.get().unwrap();
    hooks.run_ended(&ended).await.unwrap();
    world.quiet().await;
    told += world.store(after.map(reported).collect()).await.len();
    // The capture of its changes stores the run again.
    hooks.run_ended(&ended).await.unwrap();
    hooks
        .child_run_ended(&ended.thread_id, &ended)
        .await
        .unwrap();
    for step in rows(&answer["watch"]) {
        if let Some(millis) = step["advance"].as_u64() {
            world.quiet().await;
            world.clock.advance(Duration::from_millis(millis)).await;
        }
    }
    world.wait_for(from, told + theirs.len()).await;
    world.quiet().await;
    let mut mine = world.events_after(from).await;
    let count = mine.len();
    let ids: Vec<&Value> = all.iter().map(|row| &row["event_id"]).collect();
    mine.retain(|row| !ids.contains(&&row["event_id"]));
    assert_eq!(count - mine.len(), told, "{name}: reported events");
    same_events(&answer, &mine, &theirs);
    let is_new = |row: &&Value| of_wake(row);
    let mut effects: Vec<Value> = { rows(&answer["effects"]).iter() }
        .filter(is_new)
        .cloned()
        .collect();
    for effect in &mut effects {
        // Upstream has started the turn meanwhile.
        effect["status"] = json!("pending");
    }
    let known = rows(&answer["before"]["tables"]["orchestration_v2_effect_outbox"]).len();
    let mine = format!(
        "SELECT * FROM orchestration_v2_effect_outbox ORDER BY rowid LIMIT -1 OFFSET {known}"
    );
    same_effects(&answer, &world.rows(&mine).await, &effects);
    world
}

/// Does what a start does for delegated tasks, or what is done for one thread, and
/// checks that this stores what upstream stored, once, however often it is done.
pub async fn recovery_matches(name: &str) -> World {
    let answer = answer(name);
    let world = World::of(&answer).await;
    let from = world.last_sequence().await;
    let recover = &answer["watch"][0]["recover"];
    let theirs = rows(&answer["events"]);
    for _ in 0..2 {
        match recover.as_array() {
            None => world.start(Phase::RecoverDelegatedTasks).await,
            Some(one) => {
                let hooks = world.services.delegation.get().unwrap();
                let thread_id = ThreadId::new(one[0].as_str().unwrap()).unwrap();
                let run =
                    |field: &str| { one[1][field].as_str() }.map(|id| RunId::new(id).unwrap());
                let (completed, source) = (run("completedRunId"), run("sourceRunId"));
                let missed = match (&completed, &source) {
                    (Some(run), _) => MissedEnd::Run(run),
                    (_, Some(run)) => MissedEnd::Continuation(run),
                    _ => panic!("{one:?}"),
                };
                hooks.recover(&thread_id, missed).await.unwrap();
            }
        }
        // Only the first time: what is offered twice waits in the same place.
        world.send_wakes().await;
        world.wait_for(from, theirs.len()).await;
        world.quiet().await;
    }
    same_events(&answer, &world.events_after(from).await, theirs);
    let known = rows(&answer["before"]["tables"]["orchestration_v2_effect_outbox"]).len();
    let mine = format!(
        "SELECT * FROM orchestration_v2_effect_outbox ORDER BY rowid LIMIT -1 OFFSET {known}"
    );
    same_effects(&answer, &world.rows(&mine).await, rows(&answer["effects"]));
    world
}

/// The first effect of one kind that is due.
pub fn pending(answer: &Value, kind: &str) -> PendingEffect {
    let outbox = &answer["before"]["tables"]["orchestration_v2_effect_outbox"];
    let of_kind = |row: &&Value| row["effect_type"] == kind;
    let due = |row: &&Value| of_kind(row) && row["status"] == "pending";
    let mut all = rows(outbox).iter();
    let row = { all.clone().find(due) }.or_else(|| all.find(of_kind));
    let row = row.expect(kind);
    let text = |column: &str| row[column].as_str().unwrap();
    PendingEffect {
        id: text("effect_id").to_owned(),
        command_id: CommandId::new(text("command_id")).unwrap(),
        thread_id: ThreadId::new(text("thread_id")).unwrap(),
        request: serde_json::from_str(text("payload_json")).unwrap(),
        available_at: None,
    }
}

/// As the server's reactors do, of which the queue's hands on what settles a
/// child's work. Whether the event was anybody's.
async fn react(world: &World, event: &StoredEvent) -> bool {
    let delegation = &world.services.reactor;
    if delegation.settles_child_work(event) {
        let child = &event.event.thread_id;
        delegation.child_work_settled(child).await.unwrap();
    } else if delegation.wants(event) {
        delegation.handle(event).await.unwrap();
    } else {
        return false;
    }
    true
}

/// Goes on with a turn that was cut off and checks that this stores what upstream
/// stored, once, however often it is done.
pub async fn continuation_matches(name: &str) {
    let answer = answer(name);
    let world = World::of(&answer).await;
    let effect = pending(&answer, "provider-runtime.continue");
    let from = world.last_sequence().await;
    for _ in 0..2 {
        let carry_on = &world.services.carry_on;
        let done = carry_on.execute(&effect, false, Default::default()).await;
        done.unwrap();
        world.send_wakes().await;
        world.wait_for(from, rows(&answer["events"]).len()).await;
        world.quiet().await;
    }
    let mine = world.events_after(from).await;
    same_events(&answer, &mine, rows(&answer["events"]));
    let known = rows(&answer["before"]["tables"]["orchestration_v2_effect_outbox"]).len();
    let mine = format!(
        "SELECT * FROM orchestration_v2_effect_outbox ORDER BY rowid LIMIT -1 OFFSET {known}"
    );
    same_effects(&answer, &world.rows(&mine).await, rows(&answer["effects"]));
}

/// Runs the effect of Stop and checks that it stops the children upstream stopped,
/// once, however often it runs.
pub async fn stop_matches(name: &str) {
    let answer = answer(name);
    let world = World::of(&answer).await;
    let outbox = &answer["before"]["tables"]["orchestration_v2_effect_outbox"];
    let effect = pending(&answer, "delegated-tasks.stop");
    let from = world.last_sequence().await;
    let reactor = &world.services.reactor;
    for _ in 0..2 {
        let done = reactor.execute(&effect, false, Default::default()).await;
        done.unwrap();
    }
    for event in world.events_after(from).await.iter().map(stored) {
        react(&world, &event).await;
    }
    // The rest is what became of the parent's own turn.
    let is_ours = |row: &&Value| {
        let command = row["command_id"].as_str();
        command.is_none_or(|id| id.starts_with("command:stop:stop:"))
    };
    let theirs: Vec<Value> = { rows(&answer["events"]).iter() }
        .filter(is_ours)
        .cloned()
        .collect();
    same_events(&answer, &world.events_after(from).await, &theirs);
    let known = rows(outbox).len();
    let mine = format!(
        "SELECT * FROM orchestration_v2_effect_outbox ORDER BY rowid LIMIT -1 OFFSET {known}"
    );
    same_effects(&answer, &world.rows(&mine).await, rows(&answer["effects"]));
}

pub fn stored(row: &Value) -> StoredEvent {
    let command = row["command_id"].as_str();
    StoredEvent {
        sequence: row["sequence"].as_i64().unwrap(),
        command_id: command.map(|id| CommandId::new(id).unwrap()),
        event: reported(row),
    }
}

/// A test for each case that is one command.
macro_rules! commands {
    ($($test:ident: $case:literal,)*) => {$(
        #[tokio::test]
        async fn $test() {
            crate::compare::command_matches($case).await;
        }
    )*};
}
pub(crate) use commands;
