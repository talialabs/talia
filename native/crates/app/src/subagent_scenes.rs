//! Pictures of subagents' rows, and of the thread of one that takes no messages.

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_native_client::catalog::Trait;
use talia_native_client::shell::{Asking, Section, ThreadRow, ThreadState};
use talia_native_client::store::Machine;
use talia_native_client::thread::agent::{Agent, Record, Remote, State};
use talia_native_client::thread::{Item, Kind, RunStatus, Status, ThreadFold};
use talia_native_client::wire::{ModelSelection, OptionValue, ThreadItem};
use talia_native_client::workflows::tool::Workflow;
use talia_native_client::{Action, Event, News};

use crate::app::right::Surface;
use crate::app::{App, Main, Server};
use crate::scenes::{NOW, answer, item, show, thread_of, user};

fn agent(id: &str, title: &str, state: State, said: &str) -> Arc<Item> {
    let over = !state.is_live();
    let kind = Kind::Agent(Box::new(Agent {
        app_owned: false,
        id: id.into(),
        thread: Some(format!("{id}-thread")),
        title: title.into(),
        result: if over { said.into() } else { String::new() },
        progress: if over { String::new() } else { said.into() },
        instance: "claudeAgent".into(),
        driver: "claudeAgent".into(),
        model: "claude-sonnet-5-5".into(),
        selection: None,
        turn: Some("turn".into()),
        state,
        stop: None,
        interrupted: false,
        remote: None,
    }));
    let status = match state {
        State::Failed => Status::Failed,
        _ if over => Status::Done,
        _ => Status::Running,
    };
    item(id, "r1", status, kind)
}

/// A turn that handed its work to five subagents, of which three are listed.
pub(crate) fn rows(app: &mut App, dark: bool) {
    let items = vec![
        user(
            "ask",
            "r1",
            "Check the lighthouse before the night: the lamp, the oil, the wick, the glass and the log.",
        ),
        answer(
            "first-words",
            "r1",
            "I'll have five of them looked at side by side.",
        ),
        agent(
            "lamp",
            "Check the lamp",
            State::Completed,
            "The lamp is **lit** and turns once in ten seconds.",
        ),
        agent(
            "oil",
            "Measure the oil",
            State::Running,
            "Reading the gauge of the tank",
        ),
        agent(
            "wick",
            "Trim the wick",
            State::Running,
            "Looking for the scissors",
        ),
        agent(
            "glass",
            "Wipe the glass",
            State::Failed,
            "The ladder to the gallery is gone.",
        ),
        agent(
            "log",
            "Read the log",
            State::Completed,
            "Nothing since Sunday.",
        ),
    ];
    show(app, dark, thread_of(items, &[("r1", RunStatus::Running)]));
}

/// The panel "Subagents" beside that thread: the working ones first, one with a subagent of its
/// own, and what each came to.
pub(crate) fn panel(app: &mut App, dark: bool) {
    rows(app, dark);
    let Some(main) = app.main_mut() else {
        return;
    };
    // `NOW` is noon of that day.
    let at = |minutes: i64| format!("2026-12-21T11:{:02}:00.000Z", 60 - minutes);
    let records = [
        (
            "lamp",
            "Check the lamp",
            "completed",
            "The lamp is **lit** and turns once in ten seconds.",
        ),
        (
            "oil",
            "Measure the oil",
            "running",
            "Reading the gauge of the tank",
        ),
        (
            "wick",
            "Trim the wick",
            "running",
            "Looking for the scissors",
        ),
        (
            "glass",
            "Wipe the glass",
            "failed",
            "The ladder to the gallery is gone.",
        ),
        ("log", "Read the log", "completed", "Nothing since Sunday."),
    ];
    let records =
        (records.iter().zip(1..)).filter_map(|((id, title, status, said), nth): (_, i64)| {
            let over = !matches!(*status, "running");
            let record = json!({"id": id, "threadId": "t1", "childThreadId": format!("{id}-thread"),
            "origin": "app_owned", "driver": "claudeAgent", "runId": "r1", "status": status,
            "title": title, "startedAt": at(nth + 3), "updatedAt": at(nth),
            "completedAt": over.then(|| at(nth)),
            "result": over.then_some(said), "progress": (!over).then_some(said)});
            serde_json::from_value::<Record>(record).ok().map(Arc::new)
        });
    // A task that a linked server does.
    let far = json!({"id": "tide", "threadId": "t1", "origin": "app_owned", "driver": "codex",
        "runId": "r1", "status": "completed", "title": "Read the tide tables",
        "startedAt": at(50), "updatedAt": at(40), "completedAt": at(40),
        "result": "High water is at four.",
        "remoteChild": {"environmentId": "e2", "threadId": "far", "label": "harbour-box"}});
    let far = serde_json::from_value::<Record>(far).ok().map(Arc::new);
    let records: Arc<[Arc<Record>]> = records.chain(far).collect();
    if let Some(open) = main.view.thread.as_mut() {
        Arc::make_mut(open).subagents = records;
    }
    let under = [
        ("lamp", "t1", "Check the lamp", ThreadState::Idle),
        ("oil", "t1", "Measure the oil", ThreadState::Working),
        ("wick", "t1", "Trim the wick", ThreadState::Working),
        ("glass", "t1", "Wipe the glass", ThreadState::Failed),
        ("log", "t1", "Read the log", ThreadState::Idle),
        (
            "tank",
            "oil-thread",
            "Find the dipstick",
            ThreadState::Working,
        ),
    ];
    let shell = Arc::make_mut(&mut main.view.shell);
    for (id, parent, title, state) in under {
        let id = format!("{id}-thread");
        let mut row = ThreadRow::sample(&id, title, "Lighthouse", state, NOW - 60_000);
        // The project of the thread above, whose id the list's sample has.
        row.project_id = "p1".into();
        row.listed = false;
        row.section = Section::Unlisted;
        row.kin.parent = Some(parent.into());
        row.kin.agent = true;
        row.kin.created = Some(NOW - 600_000);
        row.kin.status = match state {
            ThreadState::Working => "running",
            ThreadState::Failed => "failed",
            _ => "completed",
        }
        .into();
        shell.threads.push(Arc::new(row));
    }
    main.open_surface(Surface::Subagents);
}

/// The same thread with the card's "Lineage" beside it, the panel closed.
pub(crate) fn card(app: &mut App, dark: bool) {
    panel(app, dark);
    let Some(main) = app.main_mut() else {
        return;
    };
    main.close_surface(&Surface::Subagents.id());
    // One of them was asked to answer fast: its model has the switch, and its thread has it on.
    let catalog = Arc::make_mut(&mut main.view.catalog);
    let models = (catalog.providers.iter_mut()).flat_map(|provider| provider.models.iter_mut());
    for model in models.filter(|model| model.slug == "claude-sonnet-5-5") {
        model.traits.push(Trait {
            id: "fastMode".into(),
            label: "Fast mode".into(),
            choices: Vec::new(),
            select: false,
            reasoning: false,
            steps: Vec::new(),
            current: None,
        });
    }
    let shell = Arc::make_mut(&mut main.view.shell);
    for row in shell
        .threads
        .iter_mut()
        .filter(|row| row.id == "oil-thread")
    {
        let row = Arc::make_mut(row);
        row.selection = ModelSelection {
            instance_id: "claudeAgent".into(),
            model: "claude-sonnet-5-5".into(),
            options: [("effort", json!("high")), ("fastMode", json!(true))]
                .map(|(id, value)| OptionValue {
                    id: id.into(),
                    value,
                })
                .into(),
        };
    }
}

/// That panel with a workflow under way: its phases and agents under its row, one of which has
/// started a subagent of its own.
pub(crate) fn panel_workflow(app: &mut App, dark: bool) {
    panel(app, dark);
    let Some(main) = app.main_mut() else {
        return;
    };
    let mut review = crate::workflows_scenes::thread_workflow();
    review["threadId"] = json!("t1");
    review["runId"] = json!("r1");
    review["childThreadId"] = Value::Null;
    review["providerInstanceId"] = json!("claudeAgent");
    review["nativeTaskRef"] = json!({"nativeId": "task-review"});
    review["startedAt"] = json!("2026-12-21T11:56:00.000Z");
    review["updatedAt"] = json!("2026-12-21T11:57:00.000Z");
    let record = serde_json::from_value::<Record>(review.clone());
    let workflow = Workflow::read(&review);
    if let (Ok(record), Some(workflow), Some(open)) = (record, workflow, main.view.thread.as_mut())
    {
        let open = Arc::make_mut(open);
        let mut records = open.subagents.to_vec();
        records.push(Arc::new(record));
        open.subagents = records.into();
        open.workflows = vec![Arc::new(workflow)].into();
    }
    let mut row = ThreadRow::sample(
        "deeper",
        "Time the lamp",
        "Lighthouse",
        ThreadState::Working,
        NOW - 60_000,
    );
    row.listed = false;
    row.section = Section::Unlisted;
    row.kin.parent = Some("thread-tests".into());
    row.kin.agent = true;
    row.kin.created = Some(NOW - 120_000);
    row.kin.status = "running".into();
    Arc::make_mut(&mut main.view.shell)
        .threads
        .push(Arc::new(row));
}

/// A turn whose work went to two linked machines, with the panel "Subagents" beside it: "Reef" is
/// paired with this app and at work, "Tide" is not paired.
pub(crate) fn linked(app: &mut App, dark: bool) {
    show(app, dark, thread_of(Vec::new(), &[]));
    app.put_aside_scripted("env-reef");
    if let Some(far) = app.scripted_aside("env-reef") {
        let mut row = ThreadRow::sample(
            "reef-thread",
            "Sound the reef",
            "Reef charts",
            ThreadState::Working,
            NOW - 60_000,
        );
        row.kin.status = "running".into();
        Arc::make_mut(&mut far.view.shell)
            .threads
            .push(Arc::new(row));
    }
    let tasks = [
        (
            "buoy",
            "Check the buoy",
            "env-reef",
            "reef-thread",
            "Reef",
            State::Running,
            "Rowing out to the buoy",
        ),
        (
            "tides",
            "Read the tide tables",
            "env-tide",
            "tide-thread",
            "Tide",
            State::Completed,
            "High water is at four in the morning.",
        ),
    ];
    let mut items = vec![
        user("ask", "r1", "Check the water around the lighthouse too."),
        answer("first-words", "r1", "I'll ask the other two machines."),
    ];
    let mut records = Vec::new();
    for (id, title, environment, thread, label, state, said) in tasks {
        let remote = Remote {
            environment_id: environment.into(),
            thread_id: thread.into(),
            label: label.into(),
        };
        let mut row = agent(id, title, state, said);
        if let Kind::Agent(told) = &mut Arc::make_mut(&mut row).kind {
            told.thread = None;
            told.remote = Some(remote.clone());
        }
        items.push(row);
        let over = !state.is_live();
        let record = json!({"id": id, "threadId": "t1", "childThreadId": null,
            "origin": "app_owned", "driver": "claudeAgent",
            "providerInstanceId": "claudeAgent", "runId": "r1",
            "status": if over { "completed" } else { "running" }, "title": title,
            "startedAt": "2026-12-21T11:56:00.000Z", "updatedAt": "2026-12-21T11:58:00.000Z",
            "completedAt": over.then_some("2026-12-21T11:58:00.000Z"),
            "result": over.then_some(said), "progress": (!over).then_some(said),
            "remoteChild": {"environmentId": environment, "threadId": thread, "label": label}});
        records.extend(serde_json::from_value::<Record>(record).ok().map(Arc::new));
    }
    let mut open = thread_of(items, &[("r1", RunStatus::Running)]);
    open.subagents = records.into();
    show(app, dark, open);
    app.machines.known = vec![Machine {
        environment_id: "env-reef".into(),
        label: "Reef".into(),
        origin: "https://reef.example.test".into(),
        current: false,
    }];
    if let Some(main) = app.main_mut() {
        main.open_surface(Surface::Subagents);
    }
}

/// A subagent of the turn waits for an answer: the line over the message field says so.
pub(crate) fn asking(app: &mut App, dark: bool) {
    rows(app, dark);
    let Some(main) = app.main_mut() else {
        return;
    };
    let shell = Arc::make_mut(&mut main.view.shell);
    if let Some(row) = shell.threads.iter_mut().find(|row| row.id == "t1") {
        Arc::make_mut(row).asking = Some(Asking {
            thread: "oil-thread".into(),
            title: "Measure the oil".into(),
            approval: false,
        });
    }
}

/// A subagent and a side chat wait for approvals, which are answered in the thread above them: one
/// card under the subagent's row, the side chat's at the end.
pub(crate) fn approvals(app: &mut App, dark: bool) {
    asking(app, dark);
    let Some(main) = app.main_mut() else {
        return;
    };
    let under = [("oil-thread", "Measure the oil"), ("aside", "Side chat")];
    let shell = Arc::make_mut(&mut main.view.shell);
    // What the thread waits for is these, so no line over the message field tells of it.
    let parent = shell.threads.iter_mut().find(|row| row.id == "t1");
    if let Some(asking) = parent.and_then(|row| Arc::make_mut(row).asking.as_mut()) {
        asking.approval = true;
    }
    for (id, title) in under {
        let mut row = ThreadRow::sample(id, title, "Lighthouse", ThreadState::NeedsApproval, NOW);
        row.listed = false;
        row.section = Section::Unlisted;
        shell.threads.push(Arc::new(row));
    }
    let under = under.iter().map(|(id, _)| (*id).to_owned()).collect();
    shell.approving = Arc::new(HashMap::from([("t1".into(), under)]));
    // The rows are made again, which asks for those threads.
    main.toggle("approvals");
    let command = approval("oil-ask", "cat /tank/gauge");
    heard(main, "oil-thread", &command);
    let change = approval("aside-ask", "rm -r old-tides");
    heard(main, "aside", &change);
}

/// The subagent's tab beside its parent: what it was asked, and the approval it waits for.
pub(crate) fn beside(app: &mut App, dark: bool) {
    approvals(app, dark);
    let Some(main) = app.main_mut() else {
        return;
    };
    let shell = Arc::make_mut(&mut main.view.shell);
    if let Some(row) = shell.threads.iter_mut().find(|row| row.id == "oil-thread") {
        let kin = &mut Arc::make_mut(row).kin;
        kin.parent = Some("t1".into());
        kin.agent = true;
    }
    main.open_related("oil-thread");
    let mut told = approval("oil-ask", "cat /tank/gauge");
    let task = json!({"id": "task", "type": "user_message", "runId": "run", "ordinal": 0,
        "status": "completed", "messageId": "message-task",
        "text": "Measure the oil in the tank and say how many nights it lasts."});
    let listed = json!({"position": 0, "visibility": "local", "sourceThreadId": "t",
        "sourceItemId": "task", "item": task.clone()});
    let projection = &mut told["projection"];
    projection["visibleTurnItems"][0]["position"] = json!(1);
    for (key, first) in [("turnItems", task), ("visibleTurnItems", listed)] {
        if let Some(all) = projection[key].as_array_mut() {
            all.insert(0, first);
        }
    }
    heard(main, "oil-thread", &told);
}

fn approval(id: &str, command: &str) -> Value {
    let item = json!({"id": id, "type": "approval_request", "runId": "run", "nodeId": "node",
        "ordinal": 1, "status": "running", "requestId": format!("request-{id}"),
        "requestKind": "command", "prompt": command});
    json!({"kind": "snapshot", "snapshotSequence": 1, "projection": {
        "runs": [{"id": "run", "status": "waiting", "startedAt": "2026-12-21T11:58:00.000Z"}],
        "turnItems": [item],
        "visibleTurnItems": [{"position": 0, "visibility": "local", "sourceThreadId": "t",
            "sourceItemId": id, "item": item}],
        "runtimeRequests": [{"id": format!("request-{id}"), "kind": "command",
            "status": "pending", "createdAt": "2026-12-21T11:58:10.000Z",
            "responseCapability": {"type": "live"}}],
    }})
}

/// One value of the stream that is followed of this thread, as the server would send it.
pub(crate) fn heard(main: &mut Main, thread: &str, value: &Value) {
    let Server::Scripted(actions) = &main.server else {
        return;
    };
    let number = actions.iter().rev().find_map(|action| match action {
        Action::Follow { number, follow }
            if follow.method == "orchestration.subscribeThread"
                && follow.payload["threadId"] == thread =>
        {
            Some(*number)
        }
        _ => None,
    });
    if let Some(number) = number {
        let news = News::Values(vec![value.clone()]);
        main.heard(Event::Streamed { number, news });
    }
}

/// The thread of a subagent that the agent's own program runs.
pub(crate) fn child(app: &mut App, dark: bool) {
    let items = vec![
        user(
            "task",
            "r1",
            "Measure the oil in the tank and say how many nights it lasts.",
        ),
        answer(
            "said",
            "r1",
            "The tank holds 41 litres. At two litres a night that is twenty nights.",
        ),
    ];
    show(app, dark, thread_of(items, &[("r1", RunStatus::Completed)]));
    let Some(main) = app.main_mut() else {
        return;
    };
    let shell = Arc::make_mut(&mut main.view.shell);
    if let Some(row) = shell.threads.iter_mut().find(|row| row.id == "t1") {
        let row = Arc::make_mut(row);
        row.title = "Measure the oil".into();
        row.runs_under = Some("t2".into());
        row.kin.parent = Some("t2".into());
        row.kin.agent = true;
        row.listed = false;
        row.section = Section::Unlisted;
    }
}

/// The window "Subagent work" over the thread of an Antigravity subagent.
pub(crate) fn work(app: &mut App, dark: bool) {
    child(app, dark);
    let Some(main) = app.main_mut() else {
        return;
    };
    let shell = Arc::make_mut(&mut main.view.shell);
    if let Some(row) = shell.threads.iter_mut().find(|row| row.id == "t1") {
        let row = Arc::make_mut(row);
        row.provider = "antigravity".into();
        row.selection.instance_id = "antigravity".into();
    }
    main.open_native_work("t1");
    let Server::Scripted(actions) = &main.server else {
        return;
    };
    let asked = actions.iter().rev().find_map(|action| match action {
        Action::Call { number, call } if call.method == "orchestration.getNativeChildWork" => {
            Some(*number)
        }
        _ => None,
    });
    let step = |index: u64, kind: &str, text: &str| json!({"index": index, "type": kind, "status": "DONE", "text": text, "toolCalls": []});
    let read = json!({"index": 2, "type": "TOOL_CALL", "status": "RUNNING", "text": null,
        "toolCalls": [{"name": "read_file", "input": "tank/dipstick.txt"}]});
    if let Some(number) = asked {
        main.heard(Event::Answered {
            number,
            answer: Ok(json!({"children": [
                {"conversationId": "c1", "role": "Gauger", "truncated": true,
                 "prompt": "Read the dipstick and say what is left.",
                 "steps": [step(1, "PLANNER_RESPONSE", "The tank holds 41 litres."), read]},
                {"conversationId": "c2", "role": "", "truncated": false,
                 "prompt": "Find last month's readings.", "steps": null},
            ]})),
        });
    }
}

/// A subagent's whole thread with the longest words of how it did: "Completed in 59m 59s".
fn took_long() -> Value {
    let task = json!({"id": "task", "type": "user_message", "runId": "run", "ordinal": 0,
        "status": "completed", "messageId": "message-task",
        "text": "Measure the oil in the tank and say how many nights it lasts."});
    let listed = json!({"position": 0, "visibility": "local", "sourceThreadId": "t",
        "sourceItemId": "task", "item": task.clone()});
    let turn = json!({"id": "turn", "rootNodeId": "turn", "kind": "root_turn", "runId": null,
        "status": "completed", "startedAt": "2026-12-21T10:00:00.000Z",
        "completedAt": "2026-12-21T10:59:59.000Z"});
    json!({"kind": "snapshot", "snapshotSequence": 2, "projection": {
        "runs": [], "nodes": [turn], "turnItems": [task], "visibleTurnItems": [listed],
        "runtimeRequests": []}})
}

fn run_by_antigravity(main: &mut Main, id: &str, parent: &str) {
    let shell = Arc::make_mut(&mut main.view.shell);
    if let Some(row) = shell.threads.iter_mut().find(|row| row.id == id) {
        let row = Arc::make_mut(row);
        row.runs_under = Some(parent.into());
        row.provider = "antigravity".into();
        row.selection.instance_id = "antigravity".into();
    }
}

/// The bar of an Antigravity subagent's thread, with "Subagent work" and the longest status.
pub(crate) fn bar_long(app: &mut App, dark: bool) {
    child(app, dark);
    let Some(main) = app.main_mut() else {
        return;
    };
    run_by_antigravity(main, "t1", "t2");
    let mut fold = ThreadFold::new("t1");
    let told = serde_json::from_value::<ThreadItem>(took_long());
    if told.is_ok_and(|told| fold.apply(told).is_ok()) {
        let mut view = main.view.clone();
        if let Some(thread) = view.thread.as_mut() {
            Arc::make_mut(thread).alone = fold.view().alone;
        }
        main.show_at_once(view);
    }
}

/// The same bar in the side panel, beside the thread it runs under.
pub(crate) fn bar_long_beside(app: &mut App, dark: bool) {
    beside(app, dark);
    let Some(main) = app.main_mut() else {
        return;
    };
    run_by_antigravity(main, "oil-thread", "t1");
    heard(main, "oil-thread", &took_long());
}
