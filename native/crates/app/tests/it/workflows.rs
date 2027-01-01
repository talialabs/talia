//! The workflows page: the list, a run and its steps, a question, and following what goes on.

use std::sync::atomic::{AtomicI64, Ordering::SeqCst};

use rune::{CloseResponse, Env, Key, KeyEvent, Mods, QuitResponse, Runtime, Shell};
use serde_json::{Value, json};
use talia_native::app::pages::Page;
use talia_native::app::right::Surface;
use talia_native::app::{App, close_requested, quit_requested};
use talia_native::workflows_scenes::{files, list, release, ship};
use talia_native::{SIZE, host_with, scenes};
use talia_native_client::{Action, Event, NOT_REACHED, News, Refusal, Store, settings};
use talia_native_testing::{Home, PATIENCE, Server, call};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use crate::one_list::{pair_both, started};
use crate::server::{now, until, until_within};
use crate::starts::press_beside;
use crate::threads::{say_to, wait_out_a_double_click};
use crate::window::{actions, main_of};
use crate::{FRAME, enter, scene, scene_timed, settle};

fn click(runtime: &mut Runtime<App>, key: &str) {
    runtime.click(key);
    settle(runtime);
}

fn said(runtime: &Runtime<App>) -> String {
    let words = (runtime.elements().into_iter())
        .filter_map(|element| element.text.or(element.accessible_name));
    words.collect::<Vec<_>>().join("\n")
}

/// Answers the latest read of the definition files.
fn answer_read(runtime: &mut Runtime<App>, files: Value) {
    let (number, _) = calls(runtime, "workflows.getDefinition")
        .pop()
        .expect("read");
    answered(runtime, number, files);
}

fn follows(runtime: &Runtime<App>) -> Vec<u64> {
    (actions(runtime).iter())
        .filter_map(|action| match action {
            Action::Follow { number, follow } if follow.method == "workflows.subscribe" => {
                Some(*number)
            }
            _ => None,
        })
        .collect()
}

/// The runs `workflows.get` was asked for, with the number of each call.
fn reads(runtime: &Runtime<App>) -> Vec<(u64, String)> {
    (actions(runtime).iter())
        .filter_map(|action| match action {
            Action::Call { number, call } if call.method == "workflows.get" => Some((
                *number,
                call.payload["runId"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
            )),
            _ => None,
        })
        .collect()
}

/// The calls of a method, with their numbers.
pub(crate) fn calls(runtime: &Runtime<App>, method: &str) -> Vec<(u64, Value)> {
    (actions(runtime).iter())
        .filter_map(|action| match action {
            Action::Call { number, call } if call.method == method => {
                Some((*number, call.payload.clone()))
            }
            _ => None,
        })
        .collect()
}

fn refused(runtime: &mut Runtime<App>, number: u64, text: &str) {
    let refusal = Refusal {
        tag: "EnvironmentAuthorizationError".to_owned(),
        text: text.to_owned(),
    };
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered {
        number,
        answer: Err(refusal),
    });
    settle(runtime);
}

fn told(runtime: &mut Runtime<App>, value: Value) {
    let number = *follows(runtime).last().expect("followed");
    let news = News::Values(vec![value]);
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Streamed { number, news });
    settle(runtime);
}

pub(crate) fn answered(runtime: &mut Runtime<App>, number: u64, value: Value) {
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered {
        number,
        answer: Ok(value),
    });
    settle(runtime);
}

#[test]
fn the_button_is_there_only_with_workflows_on_and_the_list_is_followed_while_shown() {
    let runtime = scene("limits");
    assert!(runtime.find("open-workflows").is_none());

    let mut runtime = scene("workflows");
    assert!(follows(&runtime).len() == 1);
    click(&mut runtime, "page-back");
    assert_eq!(main_of(&runtime).page(), None);
    let number = follows(&runtime)[0];
    assert!(
        (actions(&runtime).iter())
            .any(|action| matches!(action, Action::Unfollow { number: one } if *one == number))
    );
    click(&mut runtime, "open-workflows");
    assert_eq!(main_of(&runtime).page(), Some(Page::Workflows));
    assert_eq!(follows(&runtime).len(), 2);
}

#[test]
fn a_picked_run_is_read_and_read_again_when_it_moves() {
    let mut runtime = scene("workflows");
    let words = said(&runtime);
    for wanted in [
        "Ship the lamp catalogue",
        "Release 2.4 of the foghorn",
        "1 waiting on you",
        "5 runs",
        "review",
        "fix-links",
        "#41",
    ] {
        assert!(words.contains(wanted), "{wanted} not in {words}");
    }
    click(&mut runtime, "workflow-row-run:r-nightly");
    let (number, asked) = reads(&runtime).pop().expect("read");
    assert_eq!(asked, "r-nightly");
    answered(
        &mut runtime,
        number,
        talia_native::workflows_scenes::nightly(),
    );
    let words = said(&runtime);
    assert!(words.contains("Paused at publish"), "{words}");
    assert!(words.contains("the tide service did not answer"), "{words}");

    // A run that ended is not read again when something else changes.
    click(&mut runtime, "workflow-row-run:r-docs");
    let (number, _) = reads(&runtime).pop().expect("read");
    let mut over = ship();
    over["run"] = list()["runs"][3].clone();
    over["steps"] = json!([]);
    answered(&mut runtime, number, over);
    let before = reads(&runtime).len();
    told(
        &mut runtime,
        json!({"_tag": "changed", "runs": [], "removed": [],
        "questions": [], "closed": []}),
    );
    assert_eq!(reads(&runtime).len(), before);

    // A run under way is; one read at a time, and once more if it moved meanwhile.
    click(&mut runtime, "workflow-row-run:r-ship");
    let before = reads(&runtime).len();
    let moved = json!({"_tag": "changed", "runs": [], "removed": [], "questions": [],
        "closed": []});
    told(&mut runtime, moved.clone());
    told(&mut runtime, moved);
    assert_eq!(reads(&runtime).len(), before);
    let (number, _) = reads(&runtime).pop().expect("read");
    answered(&mut runtime, number, ship());
    assert_eq!(reads(&runtime).len(), before + 1);
}

#[test]
fn needs_you_lists_the_questions_and_opens_the_run_that_asks() {
    let mut runtime = scene("workflows");
    click(&mut runtime, "workflows-needs-you");
    let words = said(&runtime);
    assert!(words.contains("Ship 2.4 of the foghorn?"), "{words}");
    assert!(!words.contains("Triage of the new reports"), "{words}");
    let (number, asked) = reads(&runtime).pop().expect("read");
    assert_eq!(asked, "r-release");
    answered(&mut runtime, number, release());
    assert!(said(&runtime).contains("What the run did"));
    click(&mut runtime, "workflow-open-run");
    // The decision stands with the question, so the run shown over it has no card of its own.
    assert!(runtime.find("workflow-step:ship").is_some());
    assert!(runtime.find("workflow-asks-ship").is_none());
    click(&mut runtime, "workflow-to-question");
    assert!(runtime.find("workflow-open-run").is_some());
}

#[test]
fn a_skipped_run_shows_when_asked_for_and_a_filter_narrows() {
    let mut runtime = scene("workflows");
    assert!(runtime.find("workflows-skipped").is_none());
    let mut skipped = list()["runs"][3].clone();
    skipped["runId"] = "r-skip".into();
    skipped["title"] = "Nothing to triage".into();
    skipped["status"] = "skipped".into();
    told(
        &mut runtime,
        json!({"_tag": "changed", "runs": [skipped], "removed": [],
        "questions": [], "closed": []}),
    );
    assert!(runtime.find("workflow-row-run:r-skip").is_none());
    click(&mut runtime, "workflows-skipped");
    assert!(runtime.find("workflow-row-run:r-skip").is_some());

    runtime.click("workflows-filter");
    for letter in "tide".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    assert!(runtime.find("workflow-row-run:r-nightly").is_some());
    assert!(runtime.find("workflow-row-run:r-ship").is_none());
}

#[test]
fn a_paused_run_is_resumed_and_a_refusal_is_said() {
    let mut runtime = scene("workflows-paused");
    click(&mut runtime, "workflow-resume");
    let (number, payload) = calls(&runtime, "workflows.resume").pop().expect("asked");
    assert_eq!(payload, json!({"runId": "r-nightly"}));
    // Not twice while the first is under way.
    click(&mut runtime, "workflow-resume");
    assert_eq!(calls(&runtime, "workflows.resume").len(), 1);
    refused(&mut runtime, number, "the version is gone");
    let words = said(&runtime);
    assert!(
        words.contains("Could not resume the run: the version is gone"),
        "{words}"
    );
}

#[test]
fn a_run_is_cancelled_only_once_a_person_says_so() {
    let mut runtime = scene("workflows");
    click(&mut runtime, "workflow-row-run:r-ship");
    let (number, _) = reads(&runtime).pop().expect("read");
    answered(&mut runtime, number, ship());
    click(&mut runtime, "workflow-stop");
    let words = said(&runtime);
    assert!(words.contains("Cancel Ship the lamp catalogue?"), "{words}");
    click(&mut runtime, "workflow-stop-no");
    assert!(runtime.find("workflow-stop-yes").is_none());
    assert!(calls(&runtime, "workflows.cancel").is_empty());
    click(&mut runtime, "workflow-stop");
    say_to(&mut runtime, "workflow-stop-yes");
    let (_, payload) = calls(&runtime, "workflows.cancel").pop().expect("asked");
    assert_eq!(payload, json!({"runId": "r-ship"}));
}

#[test]
fn a_question_is_answered_with_the_reason_it_needs() {
    let mut runtime = scene("workflows-question");
    click(&mut runtime, "workflow-choice-Ship");
    let (number, payload) = calls(&runtime, "workflows.answer").pop().expect("sent");
    assert_eq!(
        payload,
        json!({"runId": "r-release", "name": "ship", "choice": "Ship"})
    );
    refused(&mut runtime, number, "the run is busy");
    let words = said(&runtime);
    assert!(
        words.contains("Not answered: the run is busy. Nothing changed; try again."),
        "{words}"
    );

    click(&mut runtime, "workflow-choice-Hold");
    assert_eq!(calls(&runtime, "workflows.answer").len(), 1);
    assert!(said(&runtime).contains("Hold needs a reason."));
    runtime.click("workflow-reason");
    enter(&mut runtime, "fog");
    settle(&mut runtime);
    let (number, payload) = calls(&runtime, "workflows.answer").pop().expect("sent");
    assert_eq!(
        payload,
        json!({"runId": "r-release", "name": "ship", "choice": "Hold", "reason": "fog"})
    );
    answered(&mut runtime, number, Value::Null);
    let words = said(&runtime);
    assert!(
        words.contains("Answered Hold. The run goes on without you."),
        "{words}"
    );
    // The server closes it; it keeps its place here.
    told(
        &mut runtime,
        json!({"_tag": "changed", "runs": [], "removed": [], "questions": [],
        "closed": [{"runId": "r-release", "name": "ship"}]}),
    );
    let words = said(&runtime);
    assert!(words.contains("Queue clear."), "{words}");
    assert!(words.contains("Answered Hold"), "{words}");
    assert!(runtime.find("workflow-choice-Ship").is_none());
}

fn type_in(runtime: &mut Runtime<App>, text: &str) {
    for letter in text.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

#[test]
fn a_definition_is_edited_saved_and_refused() {
    let mut runtime = scene("workflows");
    click(&mut runtime, "workflows-definitions");
    let (number, _) = calls(&runtime, "workflows.getDefinition")
        .pop()
        .expect("read");
    answered(&mut runtime, number, files());
    let words = said(&runtime);
    for wanted in ["/harbor/workflows", "ship.ts", "Does not load"] {
        assert!(words.contains(wanted), "{wanted} not in {words}");
    }
    click(&mut runtime, "definition-ship.ts");
    // Nothing written yet, nothing to save.
    click(&mut runtime, "definition-save");
    assert!(calls(&runtime, "workflows.saveDefinition").is_empty());
    runtime.click("definition-editor");
    type_in(&mut runtime, "// ");
    assert!(said(&runtime).contains("Unsaved changes"));
    click(&mut runtime, "definition-save");
    let (number, payload) = calls(&runtime, "workflows.saveDefinition")
        .pop()
        .expect("saved");
    assert_eq!(payload["name"], "ship.ts");
    let source = payload["source"].as_str().expect("a source").to_owned();
    assert!(source.contains("// "), "{source}");
    assert!(said(&runtime).contains("Checking…"));
    answered(
        &mut runtime,
        number,
        json!({"changed": false,
            "problems": [{"message": "not a workflow", "file": "ship.ts", "line": 3}]}),
    );
    // What is on disk is read again, and Save waits for it.
    answer_read(&mut runtime, files());
    let words = said(&runtime);
    assert!(
        words.contains("Not saved. Nothing changed on the server."),
        "{words}"
    );
    assert!(words.contains("Line 3: not a workflow"), "{words}");

    click(&mut runtime, "definition-save");
    let (number, _) = calls(&runtime, "workflows.saveDefinition")
        .pop()
        .expect("saved");
    answered(
        &mut runtime,
        number,
        json!({"changed": true, "problems": []}),
    );
    assert!(said(&runtime).contains("Saved and running"));
}

#[test]
fn a_draft_is_not_lost_or_deleted_without_a_word() {
    let mut runtime = scene("workflows-definition");
    runtime.click("definition-editor");
    type_in(&mut runtime, "x");
    // The disk moves on under the draft.
    let mut moved = files();
    moved["files"][0]["source"] = "// elsewhere\n".into();
    let main = runtime.state.main_mut().expect("the main screen");
    main.set_definitions(&moved);
    settle(&mut runtime);
    assert!(said(&runtime).contains("The file changed on disk while you were editing."));
    // Leaving asks, and staying keeps the draft.
    click(&mut runtime, "workflows-crumb");
    assert!(said(&runtime).contains("Leave without saving?"));
    click(&mut runtime, "definition-leave-no");
    assert!(said(&runtime).contains("Unsaved changes"));
    // So does the page's own way out: the draft is there on return.
    click(&mut runtime, "page-back");
    click(&mut runtime, "open-workflows");
    assert!(said(&runtime).contains("Unsaved changes"));

    click(&mut runtime, "definition-adopt");
    assert!(!said(&runtime).contains("Unsaved changes"));

    click(&mut runtime, "definition-delete");
    assert!(said(&runtime).contains("Delete ship.ts?"));
    click(&mut runtime, "definition-delete-no");
    assert!(calls(&runtime, "workflows.deleteDefinition").is_empty());
    click(&mut runtime, "definition-delete");
    say_to(&mut runtime, "definition-delete-yes");
    let (number, payload) = calls(&runtime, "workflows.deleteDefinition")
        .pop()
        .expect("asked");
    assert_eq!(payload, json!({"name": "ship.ts"}));
    answered(
        &mut runtime,
        number,
        json!({"changed": true, "problems": []}),
    );
    assert!(runtime.find("definition-new").is_some());
}

/// A workflow that pauses at its last step the first time.
fn ship_file(marker: &std::path::Path) -> String {
    format!(
        r#"import {{ existsSync, writeFileSync }} from "node:fs";

const {{ workflow, step, title, webhook }} = T3;

export default workflow(
  "ship",
  {{ version: 1, payload: T3.WebhookRequest, triggers: [webhook("go")] }},
  Effect.fn(function* (request) {{
    yield* title(`Ship ${{request.body}}`);
    yield* step("check", {{ returns: Schema.String }}, Effect.succeed("checked"));
    yield* step(
      "publish",
      {{ returns: Schema.String }},
      Effect.suspend(() => {{
        if (existsSync({marker:?})) return Effect.succeed("published");
        writeFileSync({marker:?}, "");
        return Effect.fail(new Error("the registry said no"));
      }}),
    );
  }}),
);
"#
    )
}

/// The secret of a webhook, which only the server's database holds.
fn hook_token(home: &Home, hook: &str) -> Option<String> {
    let database = home.path().join("base/userdata/statev2.sqlite");
    let script = "const { DatabaseSync } = require('node:sqlite');\n\
        const db = new DatabaseSync(process.argv[1], { readOnly: true });\n\
        const row = db.prepare('select token from workflow_hooks where hook_id = ?')\
        .get(process.argv[2]);\n\
        process.stdout.write(row?.token ?? '');";
    let out = std::process::Command::new("node")
        .args(["-e", script])
        .arg(database)
        .arg(hook)
        .output()
        .expect("node runs");
    let token = String::from_utf8(out.stdout).expect("text");
    (!token.is_empty()).then_some(token)
}

/// Delivers a webhook.
async fn deliver(origin: &str, path: &str, body: &str) {
    let host = origin.strip_prefix("http://").expect("an origin");
    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\
         Content-Length: {}\r\n\r\n{body}",
        body.len()
    );
    let mut socket = tokio::net::TcpStream::connect(host)
        .await
        .expect("the server listens");
    socket.write_all(request.as_bytes()).await.expect("sent");
    let mut answer = String::new();
    socket.read_to_string(&mut answer).await.expect("text");
    assert!(answer.starts_with("HTTP/1.1 202"), "{answer}");
}

#[test]
fn a_real_servers_run_is_followed_to_where_it_pauses() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let folder = home.path().join("base/workflows");
    std::fs::create_dir_all(&folder).expect("a folder");
    let file = ship_file(&home.path().join("tried"));
    std::fs::write(folder.join("ship.ts"), file).expect("the workflow");
    let (server, session, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        let on = settings::patch("workflowsEnabled", true.into());
        call(&session, settings::UPDATE, &on).await;
        let link = server.new_pairing_url(&session).await;
        (server, session, link)
    });
    let host = host_with(Store::in_home(&home.path().join("home")), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the button of workflows", |runtime| {
        runtime.find("open-workflows").is_some()
    });
    runtime.click("open-workflows");
    until(&mut runtime, "the workflow", |runtime| {
        let main = runtime.state.main();
        let snapshot = main.and_then(|main| main.workflows());
        // The server runs definitions with the `node` on `PATH`, and says so where there is none.
        if let Some(problem) = snapshot.and_then(|snapshot| snapshot.problem.as_deref()) {
            panic!("the server's workflows: {problem}");
        }
        snapshot.is_some_and(|snapshot| !snapshot.workflows.is_empty())
    });
    // The hook is registered a moment after the file is loaded.
    let mut token = None;
    let start = std::time::Instant::now();
    while token.is_none() {
        assert!(start.elapsed() < PATIENCE, "no hook");
        token = hook_token(&home, "wf-ship.go");
        runtime.frame(FRAME);
    }
    let path = format!("/api/hooks/wf-ship.go/{}", token.expect("just read"));
    tokio.block_on(deliver(&session.origin, &path, "today"));
    until(&mut runtime, "the pause with its step", |runtime| {
        let words = said(runtime);
        words.contains("Ship today")
            && words.contains("Paused at publish")
            && words.contains("the registry said no")
    });
    assert!(runtime.find("workflow-step:publish").is_some());
    // The second try goes through.
    runtime.click("workflow-resume");
    until(&mut runtime, "the run's end", |runtime| {
        said(runtime).contains("published") && runtime.find("workflow-resume").is_none()
    });

    // A new file from the template, saved and then deleted.
    runtime.click("workflows-definitions");
    until(&mut runtime, "the files", |runtime| {
        runtime.find("definition-ship.ts").is_some()
    });
    runtime.click("definition-new");
    until(&mut runtime, "the name's field", |runtime| {
        runtime.find("definition-name").is_some()
    });
    runtime.click("definition-name");
    enter(&mut runtime, "tides");
    until(&mut runtime, "the editor", |runtime| {
        runtime.find("definition-editor").is_some()
    });
    runtime.click("definition-save");
    until(&mut runtime, "the save", |runtime| {
        said(runtime).contains("Saved and running")
    });
    assert!(home.path().join("base/workflows/tides.ts").exists());
    // Once the list has the new file, it can be deleted.
    until(&mut runtime, "the delete button", |runtime| {
        runtime.find("definition-delete").is_some()
    });
    runtime.click("definition-delete");
    until(&mut runtime, "the question", |runtime| {
        runtime.find("definition-delete-yes").is_some()
    });
    say_to(&mut runtime, "definition-delete-yes");
    until(&mut runtime, "the list again", |runtime| {
        runtime.find("definition-ship.ts").is_some()
            && runtime.find("definition-tides.ts").is_none()
    });
    assert!(!home.path().join("base/workflows/tides.ts").exists());
    drop(server);
}

#[test]
fn another_servers_runs_are_picked_on_the_page() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second, own) = (Home::new(), Home::new(), Home::new());
    let serve = |home: &Home, thread: &str, title: &str| {
        tokio.block_on(async {
            let server = Server::start(home, 0).await;
            let session = server.pair().await;
            server.create_project(home, &session).await;
            server.create_thread(&session, thread, title).await;
            let on = settings::patch("workflowsEnabled", true.into());
            call(&session, settings::UPDATE, &on).await;
            let link = server.new_pairing_url(&session).await;
            (server, link)
        })
    };
    let (a, link_a) = serve(&first, "one", "First thread");
    let (b, link_b) = serve(&second, "two", "Second thread");
    let store = Store::in_home(&own.path().join("home"));
    let (id_a, id_b) = pair_both(&store, &link_a, &link_b);
    let mut runtime = started(&store);
    until(&mut runtime, "the button of workflows", |runtime| {
        runtime.find("open-workflows").is_some()
    });
    runtime.click("open-workflows");
    until(&mut runtime, "the picker of servers", |runtime| {
        runtime.find("workflows-server-trigger").is_some()
    });
    assert_eq!(runtime.state.machines.current.as_ref(), Some(&id_b));
    click(&mut runtime, "workflows-server-trigger");
    let other = (runtime.elements().into_iter())
        .find(|one| one.role == "option" && one.path.contains(&id_a))
        .expect("the other server");
    click(&mut runtime, &other.path);
    until(&mut runtime, "its page", |runtime| {
        runtime.state.machines.current.as_ref() == Some(&id_a)
            && main_of(runtime).workflows().is_some()
    });
    assert_eq!(main_of(&runtime).page(), Some(Page::Workflows));
    // The server that was left no longer follows its list.
    let left = runtime.state.machines.parked(&id_b).expect("kept");
    assert_eq!(left.page(), None);
    drop((a, b));
}

#[test]
fn a_threads_own_workflow_unfolds_stops_and_opens_its_agents() {
    let mut runtime = scene("workflows-thread");
    let thread = main_of(&runtime).thread().expect("a thread").id.clone();
    let words = said(&runtime);
    for wanted in [
        "signal-review",
        "Read",
        "read the tests",
        "1/2 agents",
        "Judge",
    ] {
        assert!(words.contains(wanted), "{wanted} not in {words}");
    }
    // A person closes a phase that is at work.
    click(&mut runtime, "thread-workflow-phase-node:review-0");
    assert!(!said(&runtime).contains("read the tests"));
    click(&mut runtime, "thread-workflow-phase-node:review-0");

    click(&mut runtime, "thread-workflow-stop-node:review");
    let (number, payload) = calls(&runtime, "orchestration.stopWorkflow")
        .pop()
        .expect("asked");
    assert_eq!(
        payload,
        json!({"threadId": thread, "subagentId": "node:review"})
    );
    refused(&mut runtime, number, "it is not running");
    let words = said(&runtime);
    assert!(words.contains("Could not stop workflow"), "{words}");
    assert!(words.contains("it is not running"), "{words}");

    click(&mut runtime, "thread-workflow-agent-node:review-0");
    // The list does not have it: it opens beside, and the thread stays.
    assert_eq!(main_of(&runtime).thread_id(), Some(&*thread));
    let beside = Surface::Side("thread-sources".into());
    assert_eq!(main_of(&runtime).surface(), Some(&beside));
}

#[test]
fn a_real_agents_workflow_is_seen_and_stopped() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    // The scripted claude that can run a workflow of its own.
    let home = Home::new().streaming();
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let host = host_with(Store::in_home(&home.path().join("home")), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the thread", |runtime| {
        runtime
            .state
            .main()
            .is_some_and(|main| main.thread().is_some())
    });
    runtime.click("message");
    enter(&mut runtime, "workflow of your own");
    let workflow = |runtime: &Runtime<App>| {
        let thread = runtime.state.main()?.thread()?;
        thread.workflows.first().cloned()
    };
    // The server starts the agent in this wait, which takes the longer the busier the machine
    // is: a third of a second alone, 24 seconds beside 256 busy threads.
    until_within(
        &mut runtime,
        PATIENCE * 4,
        "the workflow with its agents",
        |runtime| {
            workflow(runtime).is_some_and(|one| one.stoppable() && one.members().count() == 2)
        },
    );
    let id = workflow(&runtime).expect("just seen").id.clone();
    let fold = format!("thread-workflow-fold-{id}");
    until(&mut runtime, "its row", |runtime| {
        runtime.find(&fold).is_some()
    });
    runtime.click(&fold);
    until(&mut runtime, "the agents", |runtime| {
        said(runtime).contains("read the sources")
    });
    runtime.click(&format!("thread-workflow-stop-{id}"));
    until(&mut runtime, "the stop", |runtime| {
        workflow(runtime).is_some_and(|one| one.state.is_over())
            && runtime
                .find(&format!("thread-workflow-stop-{id}"))
                .is_none()
    });
    drop(runtime);
    tokio.block_on(server.kill());
}

fn press(runtime: &mut Runtime<App>, key: Key) {
    let mods = Mods::default();
    runtime.key(KeyEvent { key, mods });
    settle(runtime);
}

fn typed(runtime: &mut Runtime<App>, letter: &str) {
    press(runtime, Key::Text(letter.into()));
}

#[test]
fn the_keys_move_through_the_questions_and_answer_only_on_return() {
    let mut runtime = scene("workflows");
    click(&mut runtime, "workflows-needs-you");
    let mut other = list()["questions"][0].clone();
    other["runId"] = "r-ship".into();
    told(
        &mut runtime,
        json!({"_tag": "changed", "runs": [], "removed": [],
        "questions": [other], "closed": []}),
    );
    let picked = |runtime: &Runtime<App>| main_of(runtime).picked_workflow_row().map(|row| row.key);
    let first = picked(&runtime);
    typed(&mut runtime, "j");
    let second = picked(&runtime);
    assert_ne!(first, second);
    typed(&mut runtime, "k");
    assert_eq!(picked(&runtime), first);
    typed(&mut runtime, "o");
    assert!(runtime.find("workflow-to-question").is_some());
    press(&mut runtime, Key::Escape);
    assert!(runtime.find("workflow-open-run").is_some());

    // A number picks and sends nothing; Escape takes it back.
    typed(&mut runtime, "1");
    assert!(
        said(&runtime).contains("Press Enter to answer"),
        "{}",
        said(&runtime)
    );
    press(&mut runtime, Key::Escape);
    assert!(!said(&runtime).contains("Press Enter to answer"));
    press(&mut runtime, Key::Enter);
    assert!(!said(&runtime).contains("Sending"));
    typed(&mut runtime, "1");
    press(&mut runtime, Key::Enter);
    assert!(said(&runtime).contains("Sending"), "{}", said(&runtime));
}

/// The calls that got no answer because the connection went.
fn unanswered(runtime: &mut Runtime<App>, number: u64) {
    let refusal = Refusal {
        tag: NOT_REACHED.to_owned(),
        text: "the connection was lost".to_owned(),
    };
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered {
        number,
        answer: Err(refusal),
    });
    settle(runtime);
}

/// `ship.ts` in the editor with the files read, and its text as it is on disk.
pub(crate) fn editing() -> (Runtime<App>, String) {
    let mut runtime = scene("workflows");
    click(&mut runtime, "workflows-definitions");
    answer_read(&mut runtime, files());
    click(&mut runtime, "definition-ship.ts");
    let source = files()["files"][0]["source"].as_str().map(str::to_owned);
    (runtime, source.expect("a source"))
}

fn draft(runtime: &Runtime<App>) -> String {
    let editor = main_of(runtime).definition_editor();
    editor.expect("an editor").text.clone()
}

pub(crate) fn write_more(runtime: &mut Runtime<App>, text: &str) {
    runtime.click("definition-editor");
    type_in(runtime, text);
}

/// Saves, and gives the call's number and the text it writes.
fn save(runtime: &mut Runtime<App>) -> (u64, String) {
    click(runtime, "definition-save");
    let (number, payload) = calls(runtime, "workflows.saveDefinition")
        .pop()
        .expect("saved");
    let source = payload["source"].as_str().expect("a source").to_owned();
    (number, source)
}

/// The files with another text in `ship.ts`.
fn on_disk(source: &str) -> Value {
    let mut files = files();
    files["files"][0]["source"] = source.into();
    files
}

fn changed() -> Value {
    json!({"changed": true, "problems": []})
}

#[test]
fn the_app_does_not_go_while_a_draft_is_unsaved_without_being_asked() {
    let (mut runtime, _) = editing();
    let quit = |runtime: &mut Runtime<App>| {
        let mut said = None;
        runtime.update(|app, tx| said = Some(quit_requested(app, tx)));
        settle(runtime);
        said.expect("asked")
    };
    let close = |runtime: &mut Runtime<App>| {
        let mut said = None;
        runtime.update(|app, tx| said = Some(close_requested(app, tx)));
        settle(runtime);
        said.expect("asked")
    };
    assert_eq!(quit(&mut runtime), QuitResponse::Quit);
    assert_eq!(close(&mut runtime), CloseResponse::Close);
    write_more(&mut runtime, "x");
    assert_eq!(quit(&mut runtime), QuitResponse::Defer);
    assert!(said(&runtime).contains("Quit without saving?"));
    click(&mut runtime, "parting-no");
    assert!(runtime.find("parting-yes").is_none());
    assert_eq!(close(&mut runtime), CloseResponse::Defer);
    assert!(said(&runtime).contains("Close without saving?"));
    assert!(said(&runtime).contains("ship.ts on "), "{}", said(&runtime));
    assert!(draft(&runtime).contains('x'));
    press(&mut runtime, Key::Escape);
    assert!(runtime.find("parting-yes").is_none());
    assert_eq!(close(&mut runtime), CloseResponse::Defer);
    runtime.take_shell_request();
    wait_out_a_double_click(&mut runtime);
    runtime.click("parting-yes");
    assert_eq!(runtime.take_shell_request(), Some(Shell::Close));
}

/// It is made apart from the other questions, and may lie over the window before anything else does.
#[test]
fn a_press_that_was_not_meant_for_it_neither_quits_nor_keeps_the_app_open() {
    for (closing, gone) in [(false, Shell::Quit), (true, Shell::Close)] {
        let (mut runtime, _) = editing();
        write_more(&mut runtime, "x");
        runtime.take_shell_request();
        runtime.update(|app, tx| {
            if closing {
                assert_eq!(close_requested(app, tx), CloseResponse::Defer);
            } else {
                assert_eq!(quit_requested(app, tx), QuitResponse::Defer);
            }
        });
        settle(&mut runtime);
        // The second press of a double click whose first one closed the window, and one beside it.
        runtime.click("parting-yes");
        settle(&mut runtime);
        assert!(runtime.find("parting-yes").is_some(), "closing: {closing}");
        assert_eq!(runtime.take_shell_request(), None, "closing: {closing}");
        press_beside(&mut runtime);
        assert!(runtime.find("parting-yes").is_some(), "closing: {closing}");
        assert_eq!(runtime.take_shell_request(), None, "closing: {closing}");
        // It still asks, and is heard.
        say_to(&mut runtime, "parting-yes");
        assert_eq!(runtime.take_shell_request(), Some(gone));
    }
}

#[test]
fn a_late_save_or_delete_is_not_taken_for_a_later_opening_of_the_file() {
    let (mut runtime, source) = editing();
    write_more(&mut runtime, "// ");
    let (number, sent) = save(&mut runtime);
    click(&mut runtime, "definitions-crumb");
    say_to(&mut runtime, "definition-leave-yes");
    click(&mut runtime, "definition-ship.ts");
    // One save of a file at a time.
    write_more(&mut runtime, "y");
    click(&mut runtime, "definition-save");
    assert_eq!(calls(&runtime, "workflows.saveDefinition").len(), 1);
    answered(&mut runtime, number, changed());
    answer_read(&mut runtime, on_disk(&sent));
    let words = said(&runtime);
    assert!(words.contains("The file changed on disk"), "{words}");

    // And a delete asked before closes nothing that was written since.
    let (mut runtime, _) = editing();
    click(&mut runtime, "definition-delete");
    say_to(&mut runtime, "definition-delete-yes");
    let (number, _) = calls(&runtime, "workflows.deleteDefinition")
        .pop()
        .expect("asked");
    click(&mut runtime, "definitions-crumb");
    click(&mut runtime, "definition-ship.ts");
    write_more(&mut runtime, "kept");
    answered(&mut runtime, number, changed());
    assert!(draft(&runtime).contains("kept"), "{source}");

    // Left while "Checking…" and opened again: the saved text read before the save's answer is
    // another's change to this opening, which takes it.
    let (mut runtime, _) = editing();
    write_more(&mut runtime, "// ");
    let (number, sent) = save(&mut runtime);
    click(&mut runtime, "definitions-crumb");
    say_to(&mut runtime, "definition-leave-yes");
    click(&mut runtime, "definition-ship.ts");
    let main = runtime.state.main_mut().expect("the main screen");
    main.set_definitions(&on_disk(&sent));
    settle(&mut runtime);
    answered(&mut runtime, number, changed());
    assert_eq!(draft(&runtime), sent);
}

#[test]
fn a_save_waits_for_the_files_to_be_read() {
    let (mut runtime, _) = editing();
    write_more(&mut runtime, "// ");
    click(&mut runtime, "page-back");
    click(&mut runtime, "open-workflows");
    click(&mut runtime, "definition-save");
    assert!(calls(&runtime, "workflows.saveDefinition").is_empty());
    answer_read(&mut runtime, on_disk("// elsewhere\n"));
    assert!(said(&runtime).contains("The file changed on disk"));
    save(&mut runtime);
}

#[test]
fn a_change_read_while_a_save_was_out_is_still_said_after_it() {
    let (mut runtime, _) = editing();
    write_more(&mut runtime, "// ");
    let (number, sent) = save(&mut runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    main.set_definitions(&on_disk("// elsewhere\n"));
    settle(&mut runtime);
    answered(&mut runtime, number, changed());
    answer_read(&mut runtime, on_disk(&sent));
    let words = said(&runtime);
    assert!(words.contains("The file changed on disk"), "{words}");
}

#[test]
fn a_change_with_no_answer_is_not_said_to_have_failed() {
    let (mut runtime, _) = editing();
    write_more(&mut runtime, "// ");
    let (number, sent) = save(&mut runtime);
    unanswered(&mut runtime, number);
    let words = said(&runtime);
    assert!(
        words.contains("No answer came; it may have been done"),
        "{words}"
    );
    assert!(!words.contains("Could not save"), "{words}");
    // It did land: nothing is left to warn of.
    answer_read(&mut runtime, on_disk(&sent));
    let words = said(&runtime);
    assert!(!words.contains("No answer came"), "{words}");
    assert!(!words.contains("changed on disk"), "{words}");
    assert!(!words.contains("Unsaved changes"), "{words}");

    let mut runtime = scene("workflows-question");
    click(&mut runtime, "workflow-choice-Ship");
    let (number, _) = calls(&runtime, "workflows.answer").pop().expect("sent");
    unanswered(&mut runtime, number);
    let words = said(&runtime);
    assert!(
        words.contains("No answer came; it may have been done"),
        "{words}"
    );
    assert!(!words.contains("Nothing changed"), "{words}");
}

#[test]
fn a_refusal_is_heard_after_the_file_was_left() {
    let (mut runtime, _) = editing();
    write_more(&mut runtime, "// ");
    let (number, _) = save(&mut runtime);
    click(&mut runtime, "definitions-crumb");
    say_to(&mut runtime, "definition-leave-yes");
    refused(&mut runtime, number, "the disk is full");
    let words = said(&runtime);
    assert!(words.contains("ship.ts could not be saved"), "{words}");
    assert!(words.contains("the disk is full"), "{words}");
}

/// The clock of the test below.
static LATER: AtomicI64 = AtomicI64::new(0);

/// Two questions under "Needs you", the older one picked.
fn two_questions(runtime: &mut Runtime<App>) {
    click(runtime, "workflows-needs-you");
    let mut other = list()["questions"][0].clone();
    other["runId"] = "r-ship".into();
    told(
        runtime,
        json!({"_tag": "changed", "runs": [], "removed": [],
        "questions": [other], "closed": []}),
    );
}

#[test]
fn a_question_that_came_into_place_by_itself_is_not_answered_at_once() {
    let mut runtime = scene_timed("workflows", || scenes::NOW + LATER.load(SeqCst));
    two_questions(&mut runtime);
    click(&mut runtime, "workflow-choice-Ship");
    let (number, _) = calls(&runtime, "workflows.answer").pop().expect("sent");
    answered(&mut runtime, number, Value::Null);
    // The second press of a double click.
    click(&mut runtime, "workflow-choice-Ship");
    assert_eq!(calls(&runtime, "workflows.answer").len(), 1);
    // Nor one after a double click would be over: the question has not stood long enough.
    wait_out_a_double_click(&mut runtime);
    click(&mut runtime, "workflow-choice-Ship");
    assert_eq!(calls(&runtime, "workflows.answer").len(), 1);
    LATER.store(800, SeqCst);
    wait_out_a_double_click(&mut runtime);
    click(&mut runtime, "workflow-choice-Ship");
    let (_, payload) = calls(&runtime, "workflows.answer").pop().expect("sent");
    assert_eq!(payload["runId"], "r-ship");
}

#[test]
fn a_question_closed_elsewhere_keeps_its_place_and_takes_no_answer() {
    let mut runtime = scene("workflows");
    two_questions(&mut runtime);
    told(
        &mut runtime,
        json!({"_tag": "changed", "runs": [], "removed": [], "questions": [],
        "closed": [{"runId": "r-release", "name": "ship"}]}),
    );
    let words = said(&runtime);
    assert!(words.contains("closed somewhere else"), "{words}");
    assert!(words.contains("Closed elsewhere"), "{words}");
    assert!(words.contains("1 waiting"), "{words}");
    assert!(runtime.find("workflow-choice-Ship").is_none());
    typed(&mut runtime, "1");
    press(&mut runtime, Key::Enter);
    assert!(calls(&runtime, "workflows.answer").is_empty());
    typed(&mut runtime, "j");
    assert!(runtime.find("workflow-choice-Ship").is_some());
    assert!(!said(&runtime).contains("Closed elsewhere"));

    // The answer that got no reply may be what closed it.
    let mut runtime = scene("workflows");
    two_questions(&mut runtime);
    click(&mut runtime, "workflow-choice-Ship");
    let (number, _) = calls(&runtime, "workflows.answer").pop().expect("sent");
    unanswered(&mut runtime, number);
    told(
        &mut runtime,
        json!({"_tag": "changed", "runs": [], "removed": [], "questions": [],
        "closed": [{"runId": "r-release", "name": "ship"}]}),
    );
    let words = said(&runtime);
    assert!(words.contains("perhaps by your answer"), "{words}");
    assert!(!words.contains("closed somewhere else"), "{words}");
    assert!(runtime.find("workflow-choice-Ship").is_none());
}

#[test]
fn pairing_again_keeps_a_definition_being_written() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, first, second) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        let on = settings::patch("workflowsEnabled", true.into());
        call(&session, settings::UPDATE, &on).await;
        let first = server.new_pairing_url(&session).await;
        let second = server.new_pairing_url(&session).await;
        (server, first, second)
    });
    let host = host_with(Store::in_home(&home.path().join("home")), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &first);
    let shows = |key: &'static str| move |runtime: &Runtime<App>| runtime.find(key).is_some();
    until(&mut runtime, "the button", shows("open-workflows"));
    runtime.click("open-workflows");
    until(&mut runtime, "the page", shows("workflows-definitions"));
    runtime.click("workflows-definitions");
    until(&mut runtime, "the files", shows("definition-new"));
    runtime.click("definition-new");
    until(&mut runtime, "the name's field", shows("definition-name"));
    runtime.click("definition-name");
    enter(&mut runtime, "tides");
    until(&mut runtime, "the editor", shows("definition-editor"));
    runtime.click("definition-editor");
    type_in(&mut runtime, "// half written");
    let written = draft(&runtime);
    assert!(written.contains("half written"), "{written}");

    crate::machines::pair_another(&mut runtime);
    until(&mut runtime, "the form", shows("link"));
    runtime.click("link");
    enter(&mut runtime, &second);
    // The page's tab is there again.
    until(&mut runtime, "the draft", shows("definition-editor"));
    assert_eq!(draft(&runtime), written);
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn a_draft_on_a_server_that_is_not_shown_is_asked_about() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (home, away) = (Home::new(), Home::new());
    let (server, other, first, second) = tokio.block_on(async {
        let mut links = Vec::new();
        let server = Server::start(&home, 0).await;
        let other = Server::start(&away, 0).await;
        for one in [&server, &other] {
            let session = one.pair().await;
            let on = settings::patch("workflowsEnabled", true.into());
            call(&session, settings::UPDATE, &on).await;
            links.push(one.new_pairing_url(&session).await);
        }
        let second = links.pop().expect("a link");
        (server, other, links.pop().expect("a link"), second)
    });
    let host = host_with(Store::in_home(&home.path().join("home")), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &first);
    let shows = |key: &'static str| move |runtime: &Runtime<App>| runtime.find(key).is_some();
    until(&mut runtime, "the button", shows("open-workflows"));
    runtime.click("open-workflows");
    until(&mut runtime, "the page", shows("workflows-definitions"));
    runtime.click("workflows-definitions");
    until(&mut runtime, "the files", shows("definition-new"));
    runtime.click("definition-new");
    until(&mut runtime, "the name's field", shows("definition-name"));
    runtime.click("definition-name");
    enter(&mut runtime, "tides");
    until(&mut runtime, "the editor", shows("definition-editor"));
    runtime.click("definition-editor");
    type_in(&mut runtime, "// half written");

    crate::machines::pair_another(&mut runtime);
    until(&mut runtime, "the form", shows("link"));
    runtime.click("link");
    enter(&mut runtime, &second);
    until(&mut runtime, "the other server", shows("open-workflows"));
    let mut asked = None;
    runtime.update(|app, tx| asked = Some(close_requested(app, tx)));
    settle(&mut runtime);
    assert_eq!(asked, Some(CloseResponse::Defer));
    assert!(
        said(&runtime).contains("tides.ts on "),
        "{}",
        said(&runtime)
    );
    drop(runtime);
    tokio.block_on(async {
        server.kill().await;
        other.kill().await;
    });
}

#[test]
fn a_narrow_window_shows_the_list_or_the_picked_row() {
    let folder = crate::scene_folder();
    let host = host_with(Store::new(folder), || scenes::NOW);
    let mut runtime = host.headless_runtime((760.0, 600.0), Env::new(false, 1.0));
    let (_, fill) = { scenes::ALL.iter() }
        .find(|(scene, _)| *scene == "workflows")
        .expect("a scene");
    fill(&mut runtime.state);
    settle(&mut runtime);
    assert!(runtime.find("workflow-row-run:r-ship").is_some());
    assert!(runtime.find("workflows-detail").is_none());
    click(&mut runtime, "workflow-row-run:r-ship");
    assert!(runtime.find("workflows-detail").is_some());
    assert!(runtime.find("workflow-row-run:r-ship").is_none());
    click(&mut runtime, "workflow-to-list");
    // J and K move without opening; Return opens, Escape goes back.
    typed(&mut runtime, "j");
    assert!(runtime.find("workflows-detail").is_none());
    press(&mut runtime, Key::Enter);
    assert!(runtime.find("workflows-detail").is_some());
    press(&mut runtime, Key::Escape);
    assert!(runtime.find("workflow-row-run:r-ship").is_some());
}

#[test]
fn the_questions_are_narrowed_by_kind_and_ordered_and_the_runs_by_workflow() {
    let mut runtime = scene("workflows");
    two_questions(&mut runtime);
    let order = |runtime: &Runtime<App>| {
        let rows = main_of(runtime).workflow_rows().0;
        rows.into_iter().map(|row| row.run_id).collect::<Vec<_>>()
    };
    assert_eq!(order(&runtime), ["r-release", "r-ship"]);
    for wanted in ["workflows-by-kind-trigger", "workflows-order-trigger"] {
        assert!(runtime.find(wanted).is_some(), "{wanted}");
    }
    let main = runtime.state.main_mut().expect("the main screen");
    main.filter_kind(Some("no such kind"));
    settle(&mut runtime);
    assert!(order(&runtime).is_empty());
    assert!(said(&runtime).contains("No question matches the filter."));

    click(&mut runtime, "workflows-all");
    let all = order(&runtime).len();
    let names = main_of(&runtime).workflow_names();
    assert!(names.len() > 1, "{names:?}");
    let main = runtime.state.main_mut().expect("the main screen");
    main.filter_workflow(Some(&names[0]));
    settle(&mut runtime);
    let narrowed = order(&runtime).len();
    assert!(narrowed > 0 && narrowed < all, "{narrowed} of {all}");
}

#[test]
fn a_linked_issue_stands_beside_the_question_and_the_keys_close_and_open_it() {
    let mut runtime = scene("workflows-linked");
    let words = said(&runtime);
    assert!(words.contains("The lamp stays dark"), "{words}");
    // The decision stays with the item in front of one.
    assert!(runtime.find("workflow-choice-Ship").is_some());
    assert!(runtime.find("workflow-linked-back").is_some());
    press(&mut runtime, Key::Escape);
    assert!(runtime.find("workflow-linked-back").is_none());
    assert!(runtime.find("workflow-open-run").is_some());
    typed(&mut runtime, "l");
    assert!(runtime.find("workflow-linked-back").is_some());
    click(&mut runtime, "workflow-linked-back");
    assert!(main_of(&runtime).workflow_beside().is_none());

    // A thread is read where the run was, and no longer once it is put away.
    click(&mut runtime, "workflow-ref-thread-thread-notes");
    let threads = |runtime: &Runtime<App>| {
        (actions(runtime).iter())
            .filter_map(|action| match action {
                Action::Follow { number, follow }
                    if follow.payload["threadId"] == "thread-notes" =>
                {
                    Some(*number)
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let number = *threads(&runtime).last().expect("followed");
    press(&mut runtime, Key::Escape);
    assert!(
        (actions(&runtime).iter())
            .any(|action| matches!(action, Action::Unfollow { number: one } if *one == number))
    );
}

#[test]
fn a_runs_pull_request_opens_beside_it_and_on_its_own_page() {
    let mut runtime = scene("workflows");
    let chip = "workflow-ref-pullRequest-harbor/lamps#41";
    click(&mut runtime, chip);
    assert!(!calls(&runtime, "pullRequests.detail").is_empty());
    assert!(said(&runtime).contains("Back to run"));
    // The whole page: where it is, where it stands and what can be done with it.
    let main = runtime.state.main_mut().expect("the main screen");
    let detail = talia_native::pull_branch_scenes::behind();
    let activity = talia_native::pull_review_scenes::talk_activity();
    scenes::answer_pull(main, &detail, &activity);
    settle(&mut runtime);
    for key in [
        "pull-head",
        "pull-sentence",
        "pull-more-actions",
        "pull-auto",
    ] {
        assert!(runtime.find(key).is_some(), "no {key}");
    }
    // Another run has no subject: nothing of this one stays beside it.
    click(&mut runtime, "workflow-row-run:r-nightly");
    assert!(main_of(&runtime).workflow_beside().is_none());
    click(&mut runtime, "workflow-row-run:r-ship");
    click(&mut runtime, chip);
    click(&mut runtime, "workflow-linked-page");
    assert_eq!(main_of(&runtime).page(), Some(Page::Pulls));
}

#[test]
fn a_workflows_own_thread_opens_with_its_plan_in_place_of_the_script() {
    let mut runtime = scene("workflows-opening");
    let words = said(&runtime);
    for wanted in [
        "Workflow started",
        "signal-review",
        "3 agents · 2 working · 1 done",
        "read the sources",
        "The sources read well.",
        "Show full script",
    ] {
        assert!(words.contains(wanted), "{wanted} not in {words}");
    }
    // The end of a long script shows when asked for.
    assert!(!words.contains("phase('Judge')"), "{words}");
    click(&mut runtime, "opening-script");
    let words = said(&runtime);
    assert!(words.contains("Show less"), "{words}");
    // The agents are on the thread above, which is followed.
    assert!((actions(&runtime).iter()).any(|action| matches!(action,
        Action::Follow { follow, .. } if follow.payload["threadId"] == "thread-parent")));
    click(&mut runtime, "opening-agent-0");
    assert_eq!(main_of(&runtime).thread_id(), Some("thread-sources"));
}

#[test]
fn a_press_on_a_problem_goes_to_its_line() {
    let mut runtime = scene("workflows-problem");
    click(&mut runtime, "definition-unloaded-0");
    let editor = main_of(&runtime).definition_editor().expect("open");
    // The second line, which is empty: the end of the text.
    assert_eq!(editor.range(), (editor.text.len(), editor.text.len()));
}

#[test]
fn a_kind_that_no_question_has_any_more_says_what_it_hides() {
    let mut runtime = scene("workflows");
    click(&mut runtime, "workflows-needs-you");
    runtime.update(|app, _| {
        app.main_mut().expect("main").filter_kind(Some("gone-kind"));
    });
    settle(&mut runtime);
    let words = said(&runtime);
    assert!(
        words.contains("1 more waits outside this filter."),
        "{words}"
    );
    assert!(runtime.find("workflow-choice-Ship").is_none());
    typed(&mut runtime, "1");
    press(&mut runtime, Key::Enter);
    assert!(calls(&runtime, "workflows.answer").is_empty());
    click(&mut runtime, "workflows-show-all");
    assert!(runtime.find("workflow-choice-Ship").is_some());
}

fn about_calls(runtime: &Runtime<App>) -> Vec<(u64, Value)> {
    calls(runtime, "workflows.about")
}

#[test]
fn an_issues_page_asks_for_the_runs_about_it_and_a_press_opens_one() {
    let mut runtime = scene("issue-runs");
    let words = said(&runtime);
    for wanted in [
        "Workflow runs",
        "Release 2.4 of the foghorn",
        "Ship 2.4 of the foghorn?",
        "Needs you",
        "Ship the lamp catalogue",
    ] {
        assert!(words.contains(wanted), "{wanted} not in {words}");
    }
    let (_, item) = about_calls(&runtime).pop().expect("asked");
    assert!(item["subject"].is_string(), "{item}");
    assert_eq!(item["issue"]["tracker"], "github", "{item}");
    assert_eq!(item["issue"]["scope"], "Harbour/Lighthouse");

    // A run the list does not hold is opened all the same, from what is read of it.
    click(&mut runtime, "workflow-about:env-desk:r-release");
    assert_eq!(main_of(&runtime).page(), Some(Page::Workflows));
    told(&mut runtime, {
        let mut list = list();
        list["runs"].as_array_mut().expect("runs").remove(1);
        list["questions"] = json!([]);
        list
    });
    let (number, asked) = reads(&runtime).pop().expect("read");
    assert_eq!(asked, "r-release");
    answered(&mut runtime, number, release());
    assert!(said(&runtime).contains("Release 2.4 of the foghorn"));
    assert!(runtime.find("workflow-step:ship").is_some());
}

#[test]
fn a_pull_requests_page_asks_for_its_runs_and_shows_nothing_while_there_are_none() {
    let mut runtime = scene("pull-runs");
    assert!(said(&runtime).contains("Workflow runs"));
    let (number, item) = about_calls(&runtime).pop().expect("asked");
    assert!(item["pullRequest"]["number"].is_u64(), "{item}");
    assert!(item["pullRequest"]["host"].is_string(), "{item}");
    answered(&mut runtime, number, json!({"runs": [], "questions": []}));
    assert!(!said(&runtime).contains("Workflow runs"));
    // A refusal leaves what was said before.
    let main = runtime.state.main_mut().expect("the main screen");
    main.set_runs_about(&item, &talia_native::workflows_scenes::about_runs());
    settle(&mut runtime);
    assert!(said(&runtime).contains("Workflow runs"));
}

#[test]
fn an_agents_step_has_the_logo_of_the_program_that_ran_it_on_its_line_and_its_card() {
    let mut runtime = scene("workflows");
    let logos = |runtime: &Runtime<App>, place: &str| {
        let elements = runtime.elements();
        let inside =
            { elements.iter() }.filter(|one| one.path.split('/').any(|part| part == place));
        inside
            .filter(|one| one.key.as_deref() == Some("sign-claude"))
            .count()
    };
    // The step "fix-links" ran in a thread of this machine, which runs on Claude.
    click(&mut runtime, "workflow-row-run:r-nightly");
    let (number, _) = reads(&runtime).pop().expect("read");
    answered(
        &mut runtime,
        number,
        talia_native::workflows_scenes::nightly(),
    );
    click(&mut runtime, "workflow-row-run:r-ship");
    let (number, _) = reads(&runtime).pop().expect("read");
    let mut detail = ship();
    detail["steps"][2]["threadId"] = "t1".into();
    answered(&mut runtime, number, detail);
    click(&mut runtime, "workflow-step:fix-links");
    assert_eq!(logos(&runtime, "workflow-step:fix-links"), 1);
    assert_eq!(logos(&runtime, "workflow-agent"), 1);
    // Who ran a step without a thread is not known.
    assert_eq!(logos(&runtime, "workflow-step:review"), 0);
}
