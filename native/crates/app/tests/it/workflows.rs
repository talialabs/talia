//! The workflows page: the list, a run and its steps, a question, and following what goes on.

use rune::{Env, Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::pages::Page;
use talia_native::workflows_scenes::{files, list, release, ship};
use talia_native::{SIZE, host_with};
use talia_native_client::{Action, Event, News, Refusal, Store, settings};
use talia_native_testing::{Home, Server, call};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use crate::server::{now, until};
use crate::window::{actions, main_of};
use crate::{FRAME, enter, scene, settle};

fn click(runtime: &mut Runtime<App>, key: &str) {
    runtime.click(key);
    settle(runtime);
}

fn said(runtime: &Runtime<App>) -> String {
    let words = (runtime.elements().into_iter())
        .filter_map(|element| element.text.or(element.accessible_name));
    words.collect::<Vec<_>>().join("\n")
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
fn calls(runtime: &Runtime<App>, method: &str) -> Vec<(u64, Value)> {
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
        tag: "WorkflowError".to_owned(),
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

fn answered(runtime: &mut Runtime<App>, number: u64, value: Value) {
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
    click(&mut runtime, "workflow-stop-yes");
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
    answered(&mut runtime, number, json!({}));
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
    click(&mut runtime, "definition-delete-yes");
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
        assert!(start.elapsed() < talia_native_testing::PATIENCE, "no hook");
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
    runtime.click("definition-delete-yes");
    until(&mut runtime, "the list again", |runtime| {
        runtime.find("definition-ship.ts").is_some()
            && runtime.find("definition-tides.ts").is_none()
    });
    assert!(!home.path().join("base/workflows/tides.ts").exists());
    drop(server);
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
    assert_eq!(
        main_of(&runtime).notice.as_deref(),
        Some("Could not stop workflow: it is not running")
    );

    click(&mut runtime, "thread-workflow-agent-node:review-0");
    assert_eq!(main_of(&runtime).thread_id(), Some("thread-sources"));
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
    until(&mut runtime, "the workflow with its agents", |runtime| {
        workflow(runtime).is_some_and(|one| one.stoppable() && one.members().count() == 2)
    });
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
    other["runId"] = "r-nightly".into();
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
