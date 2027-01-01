//! Made-up data for pictures of the workflows page.

use std::sync::Arc;

use serde_json::{Value, json};
use talia_native_client::connection::State as Connection;
use talia_native_client::store::Machine;
use talia_native_client::thread::Kind;
use talia_native_client::workflows::about;
use talia_native_client::workflows::tool::Workflow;

use crate::app::pages::Page;
use crate::app::workflows::Scope;
use crate::app::{App, Main};
use crate::{beside_scenes, issues_scenes, pulls_scenes, settings_scenes};

/// A time of the scenes' day, `hh:mm:ss` before their noon.
fn at(time: &str) -> String {
    format!("2026-12-21T{time}.000Z")
}

fn run(id: &str, workflow: &str, title: &str, status: &str, started: &str) -> Value {
    json!({"runId": id, "workflow": workflow, "version": 1, "title": title, "status": status,
        "detail": null, "result": null, "pauses": 0, "retired": false, "resumesAt": null,
        "parentRunId": null, "parentStep": null, "startedAt": at(started),
        "updatedAt": at(started), "endedAt": null})
}

fn step(name: &str, kind: &str, status: &str, from: &str, to: Option<&str>) -> Value {
    json!({"name": name, "kind": kind, "status": status, "attempts": 1, "detail": null,
        "threadId": null, "environmentId": null, "result": null, "said": null,
        "startedAt": at(from), "endedAt": to.map(at)})
}

/// The list as the server first sends it: a run under way, one that asks, one paused and two over.
#[must_use]
pub fn list() -> Value {
    let mut working = run(
        "r-ship",
        "ship",
        "Ship the lamp catalogue",
        "waiting",
        "11:52:00",
    );
    working["detail"] = "agent review".into();
    working["progress"] = json!({"done": 3, "failed": 0,
        "step": {"name": "review", "kind": "agent", "status": "running",
                 "startedAt": at("11:55:00")}});
    working["subject"] = json!({"kind": "pullRequest", "key": "harbor/lamps#41",
        "address": {"projectId": "p1", "host": "example.com", "repository": "harbor/lamps",
            "number": 41}, "title": "Brighter catalogue",
        "url": "https://example.com/harbor/lamps/pull/41"});
    let mut asking = run(
        "r-release",
        "release",
        "Release 2.4 of the foghorn",
        "waiting",
        "10:20:00",
    );
    asking["progress"] = json!({"done": 2, "failed": 0, "step": null});
    let mut paused = run(
        "r-nightly",
        "nightly",
        "Nightly tide tables",
        "paused",
        "03:00:00",
    );
    paused["detail"] = "the tide service did not answer".into();
    paused["pauses"] = 1.into();
    paused["progress"] = json!({"done": 1, "failed": 1, "step": null});
    let mut done = run(
        "r-triage",
        "triage",
        "Triage of the new reports",
        "completed",
        "09:10:00",
    );
    done["endedAt"] = at("09:14:00").into();
    done["updatedAt"] = at("09:14:00").into();
    done["progress"] = json!({"done": 4, "failed": 0, "step": null});
    let mut stopped = run(
        "r-docs",
        "docs",
        "Docs for the winter rota",
        "cancelled",
        "08:00:00",
    );
    stopped["endedAt"] = at("08:01:00").into();
    stopped["updatedAt"] = at("08:01:00").into();
    json!({
        "workflows": [
            {"name": "ship", "version": 1, "triggers": ["webhook go"]},
            {"name": "release", "version": 1, "triggers": [],
             "asks": [{"kind": "ship", "label": "Release"}]},
            {"name": "nightly", "version": 1, "triggers": ["daily at 03:00"]},
            {"name": "triage", "version": 1, "triggers": ["every 1h"]},
        ],
        "runs": [working, asking, done, stopped, paused],
        "questions": [{"runId": "r-release", "name": "ship", "kind": "ship",
            "request": {"title": "Ship 2.4 of the foghorn?",
                "choices": ["Ship", "Hold"],
                "choiceDetails": [{"value": "Ship", "description": "Tags it and publishes."},
                    {"value": "Hold", "description": "Waits, with your reason.",
                     "requireReason": true}],
                "data": {"body": "Three fixes and one change to the **horn's timing**."},
                "links": [{"label": "Notes", "url": "https://example.com/notes"}]},
            "askedAt": at("11:30:00"), "thread": null}],
        "definition": {"revision": 3, "problem": null},
    })
}

/// The run that is under way, as `workflows.get` answers.
#[must_use]
pub fn ship() -> Value {
    let mut check = step("check", "step", "completed", "11:52:00", Some("11:52:00"));
    check["result"] = "12 pages".into();
    let mut build = step("build", "step", "completed", "11:52:00", Some("11:53:40"));
    build["result"] = json!({"pages": 12, "warnings": 0});
    let mut fix = step(
        "fix-links",
        "agent",
        "completed",
        "11:53:40",
        Some("11:55:00"),
    );
    fix["result"] = json!({"fixed": 2, "clean": true});
    fix["said"] = "Two links pointed at the old harbour page. Both now lead to the new one.".into();
    let review = step("review", "agent", "running", "11:55:00", None);
    let run = list()["runs"][0].clone();
    json!({"run": run, "steps": [check, build, fix, review], "references": [
        {"kind": "url", "key": "https://example.com/status", "address":
         {"url": "https://example.com/status"}, "title": "Status page",
         "url": "https://example.com/status", "state": null, "steps": ["build"],
         "origin": "step"}]})
}

/// The paused run.
#[must_use]
pub fn nightly() -> Value {
    let mut fetch = step("fetch", "step", "completed", "03:00:00", Some("03:00:02"));
    fetch["result"] = "31 harbours".into();
    let mut publish = step("publish", "step", "failed", "03:00:02", Some("03:00:09"));
    publish["detail"] = "the tide service did not answer".into();
    publish["attempts"] = 3.into();
    let run = list()["runs"][4].clone();
    json!({"run": run, "steps": [fetch, publish], "references": []})
}

/// The run that asks.
#[must_use]
pub fn release() -> Value {
    let mut notes = step("notes", "step", "completed", "10:20:00", Some("10:21:00"));
    notes["result"] = "3 fixes".into();
    let ask = step("ship", "ask", "running", "11:30:00", None);
    let run = list()["runs"][1].clone();
    json!({"run": run, "steps": [notes, ask], "references": []})
}

/// A workflow the open thread's agent runs, as its projection has it.
#[must_use]
pub fn thread_workflow() -> Value {
    let since = |time: &str| talia_native_client::time::millis(&at(time));
    json!({"id": "node:review", "status": "running", "driver": "claudeAgent",
    "origin": "provider_native", "title": "Review the fog signal",
    "childThreadId": "thread-review",
    "workflow": {"name": "signal-review",
        "phases": [{"index": 0, "title": "Read"}, {"index": 1, "title": "Judge"}],
        "agents": [
            {"index": 0, "label": "read the sources", "state": "completed", "phaseIndex": 0,
             "childThreadId": "thread-sources", "startedAt": since("11:56:00"),
             "durationMs": 42_000, "result": "The sources read well."},
            {"index": 1, "label": "read the tests", "state": "running", "phaseIndex": 0,
             "childThreadId": "thread-tests", "startedAt": since("11:56:00"),
             "prompt": "Read the tests of the timing."},
            {"index": 2, "label": "judge the change", "state": "queued", "phaseIndex": 1},
        ]}})
}

/// The open thread with a workflow under way, unfolded.
pub fn in_thread(app: &mut App, dark: bool) {
    settings_scenes::limits(app, dark, 46);
    let Some(main) = app.main_mut() else {
        return;
    };
    let Some(thread) = &main.view.thread else {
        return;
    };
    let mut thread = (**thread).clone();
    thread.workflows = Workflow::read(&thread_workflow())
        .into_iter()
        .map(Arc::new)
        .collect();
    main.view.thread = Some(Arc::new(thread));
    main.toggle_workflow("node:review");
}

/// The definition files, as `workflows.getDefinition` answers: one loads, one does not.
#[must_use]
pub fn files() -> Value {
    let ship = r#"const { workflow, step, agent, webhook } = T3;

export default workflow(
  "ship",
  { version: 1, payload: T3.WebhookRequest, triggers: [webhook("go")] },
  Effect.fn(function* () {
    yield* step("check", { returns: Schema.String }, Effect.succeed("checked"));
    yield* agent("review", { project: "/harbor/lamps", brief: "Review the change." });
  }),
);
"#;
    json!({"directory": "/harbor/workflows", "single": false, "revision": 3, "problem": null,
    "problems": [],
    "files": [
        {"name": "ship.ts", "source": ship, "workflows": ["ship@1"], "problems": []},
        {"name": "tides.ts", "source": "workflow(\"tides\", {\n", "workflows": [],
         "problems": [{"message": "Unexpected end of input", "file": "tides.ts", "line": 2}]},
    ]})
}

/// The definition files, or `open` in the editor.
pub fn definitions(app: &mut App, dark: bool, open: Option<&str>) {
    page(app, dark, None);
    let Some(main) = app.main_mut() else {
        return;
    };
    main.open_definitions();
    main.set_definitions(&files());
    if let Some(name) = open {
        main.open_definition(name);
    }
}

/// The server's configuration with the switch of workflows on.
#[must_use]
pub fn config() -> Value {
    let mut config = settings_scenes::config(46);
    config["settings"]["workflowsEnabled"] = true.into();
    config
}

/// The page with what the server has said, and the run `picked` read.
pub fn page(app: &mut App, dark: bool, picked: Option<(&str, Value)>) {
    settings_scenes::limits(app, dark, 46);
    let Some(main) = app.main_mut() else {
        return;
    };
    main.open_page(Page::Workflows);
    listed(main);
    if let Some((run, detail)) = picked {
        pick(main, run, &detail);
    }
}

/// The page on "Desk", with "Tower" connected beside it, which has workflows too.
pub fn servers(app: &mut App, dark: bool) {
    page(app, dark, None);
    let mut other = beside_scenes::taken(app);
    other.view.connection = Connection::Connected { failures: 0 };
    page(app, dark, Some(("r-ship", ship())));
    if let Some(main) = app.main_mut() {
        main.environment = "Desk".into();
    }
    app.machines.known = vec![
        beside_scenes::known("env-desk", "Desk"),
        beside_scenes::known("env-tower", "Tower"),
    ];
    app.machines.current = Some("env-desk".to_owned());
    app.machines.hold_screen("env-tower", other);
}

/// What the page lists.
pub fn listed(main: &mut Main) {
    main.set_config(&config());
    main.set_workflows(&[list()]);
}

fn pick(main: &mut Main, run: &str, detail: &Value) {
    main.pick_workflow_row(&format!("run:{run}"), run);
    main.set_workflow_detail(detail);
}

/// A run's own page, which a narrow window shows in the place of the list.
pub fn read(app: &mut App, dark: bool, run: &str, detail: Value) {
    page(app, dark, Some((run, detail)));
    if let Some(main) = app.main_mut() {
        main.show_workflows_detail(true);
    }
}

/// The page of a run that another one started, opened from there, while it asks. Only so does a
/// question stand on a run's own page: a run of the list shows its question in the place of it.
pub fn asks_below(app: &mut App, dark: bool) {
    page(app, dark, None);
    let Some(main) = app.main_mut() else { return };
    let mut all = list();
    all["runs"][1]["parentRunId"] = "r-ship".into();
    let mut detail = release();
    detail["run"] = all["runs"][1].clone();
    main.set_workflows(&[all]);
    main.open_workflow_run("r-release");
    main.set_workflow_detail(&detail);
}

/// The question that waits, under "Needs you".
pub fn question(app: &mut App, dark: bool) {
    page(app, dark, None);
    if let Some(main) = app.main_mut() {
        main.set_workflows_scope(Scope::NeedsYou);
        main.set_workflow_detail(&release());
    }
}

/// The run that asks, once it has touched an issue and a thread.
#[must_use]
pub fn release_with_links() -> Value {
    let mut release = release();
    release["references"] = json!([
        {"kind": "issue", "key": "github.com/harbor/lamps#41", "address":
         {"projectId": "p1", "tracker": "github", "host": "github.com",
          "scope": "harbor/lamps", "key": "41"}, "title": "The lamp stays dark",
         "url": "https://github.com/harbor/lamps/issues/41", "state": "open",
         "steps": ["notes"], "origin": "step"},
        {"kind": "thread", "key": "thread-notes", "address": {"threadId": "thread-notes"},
         "title": "Release notes", "url": null, "state": null, "steps": ["notes"],
         "origin": "step"}]);
    release
}

/// A question with the issue its run touched beside it.
pub fn linked(app: &mut App, dark: bool) {
    question(app, dark);
    let Some(main) = app.main_mut() else {
        return;
    };
    main.set_workflow_detail(&release_with_links());
    let first = main.workflow_links(None).in_app.first().copied().cloned();
    if let Some(first) = first {
        main.toggle_workflow_beside(first);
    }
    crate::issues_scenes::answer(main, "issues.linkedThreads", Ok(json!({"threads": []})));
    crate::issues_scenes::answer(main, "issues.detail", Ok(crate::issues_scenes::detail()));
}

/// A definition that does not load, its line marked.
pub fn problem(app: &mut App, dark: bool) {
    definitions(app, dark, Some("tides.ts"));
}

/// The script of the workflow whose own thread [`opening`] shows.
const SCRIPT: &str = "export const meta = {
  name: 'signal-review',
  description: 'Review the fog signal',
  phases: [{ title: 'Read' }, { title: 'Judge' }],
}

phase('Read')
const read = await parallel([
  () => agent('Read the sources of the timing.', { label: 'read the sources' }),
  () => agent('Read the tests of the timing.', { label: 'read the tests' }),
])

phase('Judge')
return await agent(`Judge the change: ${read.join()}`, { label: 'judge the change' })
";

/// The open thread as a workflow's own: the script it was started with stands as its plan.
pub fn opening(app: &mut App, dark: bool) {
    settings_scenes::limits(app, dark, 46);
    let Some(main) = app.main_mut() else {
        return;
    };
    let mut view = main.view.clone();
    let Some(thread) = &mut view.thread else {
        return;
    };
    let id = thread.id.clone();
    let shell = Arc::make_mut(&mut view.shell);
    if let Some(row) = shell.threads.iter_mut().find(|row| row.id == id) {
        Arc::make_mut(row).runs_under = Some("thread-parent".to_owned());
    }
    let thread = Arc::make_mut(thread);
    let mut items = thread.items.to_vec();
    let first = items
        .iter_mut()
        .find(|item| matches!(item.kind, Kind::User { .. }));
    if let Some(first) = first.map(Arc::make_mut) {
        // With the id of the message it is, as the server names messages; find goes by it.
        first.message = Some(first.id.clone());
        if let Kind::User { text, script, .. } = &mut first.kind {
            SCRIPT.clone_into(text);
            *script = Some(true);
        }
    }
    // The script and what came of it, not the thread the scene started from.
    items.truncate(1);
    thread.items = items.into();
    main.show_at_once(view);
    let mut workflow = thread_workflow();
    workflow["childThreadId"] = id.into();
    main.set_opening_workflow(&workflow);
}

/// What `workflows.about` answers in the scenes: one run asks, one is over.
#[must_use]
pub fn about_runs() -> Value {
    let all = list();
    json!({"runs": [all["runs"][0], all["runs"][1], all["runs"][2]],
        "questions": all["questions"]})
}

/// The shown server is one of the known ones, and has workflows.
fn switched_on(app: &mut App) {
    app.machines.known = vec![Machine {
        environment_id: "env-desk".to_owned(),
        label: "Desk".to_owned(),
        origin: "https://env-desk.example.test".to_owned(),
        current: true,
    }];
    app.machines.current = Some("env-desk".to_owned());
    if let Some(main) = app.main_mut() {
        main.set_config(&config());
    }
}

/// An issue's page with the runs about it.
pub fn issue_runs(app: &mut App, dark: bool) {
    issues_scenes::open(app, dark);
    switched_on(app);
    let Some(main) = app.main_mut() else { return };
    let detail = issues_scenes::detail();
    let text = |key: &str| detail[key].as_str().unwrap_or_default();
    let Some(id) = main.issues.selected() else {
        return;
    };
    let reference = main.issues.opened(id).map(|one| one.reference.clone());
    let Some(reference) = reference else { return };
    let item = about::issue(&reference, text("url"), text("host"));
    main.set_runs_about(&item, &about_runs());
}

/// A pull request's page with the runs about it.
pub fn pull_runs(app: &mut App, dark: bool) {
    pulls_scenes::chosen(app, dark);
    switched_on(app);
    let Some(main) = app.main_mut() else { return };
    let Some(shown) = main.shown_pull() else {
        return;
    };
    let url = (main.pull_page())
        .and_then(|page| page.detail.as_ref())
        .map(|detail| detail.url.clone());
    let text = |key: &str| shown.payload[key].as_str();
    let (Some(url), Some(project), Some(repository)) = (url, text("projectId"), text("repository"))
    else {
        return;
    };
    let item = about::pull(project, text("host"), repository, shown.number, &url);
    main.set_runs_about(&item, &about_runs());
}
