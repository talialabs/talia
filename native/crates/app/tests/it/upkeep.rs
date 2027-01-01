//! Cleaning up and finding faults: the pages Worktrees, Maintenance and Diagnostics.

use std::path::{Path, PathBuf};
use std::process::Command;

use rune::{Env, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::settings::Page;
use talia_native::app::upkeep::Field;
use talia_native::app::{App, Main, Server};
use talia_native::{SIZE, host_with, scenes};
use talia_native_client::attached::{File, Source};
use talia_native_client::threads::actions::archive;
use talia_native_client::upkeep::Age;
use talia_native_client::{Action, Event, Machine, Refusal, Store};
use talia_native_testing::{Home, PROJECT, Server as Talia, call};

use crate::server::{now, until};
use crate::window::main_of;
use crate::{FRAME, scene, settle};

const RUN: &str = "server.runStorageCleanup";
const UPDATE: &str = "server.updateSettings";
const SIGNAL: &str = "server.signalProcess";
const RECLAIM: &str = "server.reclaimDatabaseSpace";

/// The calls that were made, oldest first: number, method, payload.
fn asked(runtime: &Runtime<App>) -> Vec<(u64, &'static str, Value)> {
    asked_of(main_of(runtime))
}

fn asked_of(main: &Main) -> Vec<(u64, &'static str, Value)> {
    let Server::Scripted(actions) = &main.server else {
        panic!("a scene has no server");
    };
    actions
        .iter()
        .filter_map(|action| match action {
            Action::Call { number, call }
                if [RUN, UPDATE, SIGNAL, RECLAIM].contains(&call.method) =>
            {
                Some((*number, call.method, call.payload.clone()))
            }
            _ => None,
        })
        .collect()
}

fn refuse(runtime: &mut Runtime<App>, number: u64, why: &str) {
    let answer = Err(Refusal {
        tag: "EnvironmentAuthorizationError".to_owned(),
        text: why.to_owned(),
    });
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Answered { number, answer });
    });
    settle(runtime);
}

/// Scrolls what is named into view, as a person does before pressing it.
fn show(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    let named = key.to_owned();
    runtime.update(move |_, tx| tx.scroll_into_view(named));
    settle(runtime);
}

fn click(runtime: &mut Runtime<App>, key: &str) {
    show(runtime, key);
    runtime.click(key);
    settle(runtime);
}

/// Opens the page Maintenance from the list of pages, which is longer than the window is high.
fn to_maintenance(runtime: &mut Runtime<App>) {
    for _ in 0..30 {
        if runtime.try_click("nav-maintenance").is_ok() {
            settle(runtime);
            return;
        }
        // Over the list, wherever the sheet stands in the window.
        let (x, _) = runtime.find("nav-maintenance").expect("the page's entry");
        runtime.wheel(x, 500.0, -60.0);
        settle(runtime);
    }
    panic!("Maintenance is not in the list of pages");
}

/// Everything the window says.
fn said(runtime: &Runtime<App>) -> String {
    let elements = runtime.elements();
    let words = elements
        .iter()
        .flat_map(|one| [one.label.clone(), one.text.clone()]);
    words.flatten().collect::<Vec<_>>().join("\n")
}

/// Lets the time of a double click pass, after which the question takes an answer.
fn wait_out_a_double_click(runtime: &mut Runtime<App>) {
    for _ in 0..8 {
        runtime.frame(0.1);
    }
    settle(runtime);
}

fn type_in(runtime: &mut Runtime<App>, words: &str) {
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

#[test]
fn delete_now_asks_first_and_says_what_goes_and_what_stays() {
    let mut runtime = scene("settings-maintenance");
    click(&mut runtime, "delete-now");
    let words = said(&runtime);
    assert!(words.contains("Delete now on workshop?"), "{words}");
    assert!(
        words.contains("Worktrees whose pull request is merged"),
        "{words}"
    );
    assert!(words.contains("more than 45 days"), "{words}");
    assert!(
        words.contains("Browser artifacts older than 30 days"),
        "{words}"
    );
    assert!(
        words.contains("Branches and thread history are kept."),
        "{words}"
    );
    assert!(
        words.contains("edits or untracked files is kept"),
        "{words}"
    );
    assert!(!words.contains("Rotated logs older"), "{words}");

    click(&mut runtime, "delete-now-cancel");
    assert!(runtime.find("delete-now-question").is_none());
    assert!(asked(&runtime).is_empty());

    // The second press of a double click does not answer it.
    runtime.click("delete-now");
    runtime.frame(FRAME);
    runtime.click("delete-now-confirm");
    settle(&mut runtime);
    assert!(asked(&runtime).is_empty());
    assert!(runtime.find("delete-now-question").is_some());
    click(&mut runtime, "delete-now-cancel");

    // Escape says no and leaves the page where it is.
    click(&mut runtime, "delete-now");
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(runtime.find("delete-now-question").is_none());
    assert_eq!(main_of(&runtime).settings_page(), Some(Page::Maintenance));
    assert!(asked(&runtime).is_empty());

    click(&mut runtime, "delete-now");
    wait_out_a_double_click(&mut runtime);
    click(&mut runtime, "delete-now-confirm");
    let [(number, RUN, payload)] = &asked(&runtime)[..] else {
        panic!("one run: {:?}", asked(&runtime));
    };
    assert_eq!(*payload, json!({}));
    assert!(said(&runtime).contains("Deleting…"));
    click(&mut runtime, "delete-now");
    assert!(runtime.find("delete-now-question").is_none());

    refuse(&mut runtime, *number, "Not yours to do.");
    let words = said(&runtime);
    assert!(
        words.contains("Could not run cleanup on workshop"),
        "{words}"
    );
    assert!(words.contains("Not yours to do."), "{words}");
    assert!(!words.contains("Deleting…"), "{words}");
}

#[test]
fn a_rule_is_shown_as_sent_and_taken_back_when_refused() {
    let mut runtime = scene("settings-maintenance");
    click(&mut runtime, "upkeep-worktreeOnDelete");
    let (number, method, payload) = asked(&runtime)[0].clone();
    assert_eq!(method, UPDATE);
    assert_eq!(
        payload,
        json!({"patch": {"storageCleanup": {"worktreeOnDelete": true}}})
    );
    // It is shown as sent, and taken back when the server refuses.
    assert!(main_of(&runtime).cleanup_rules().deleted);
    refuse(&mut runtime, number, "Locked by your organisation.");
    assert!(!main_of(&runtime).cleanup_rules().deleted);
    let words = said(&runtime);
    assert!(words.contains("Setting not saved"), "{words}");

    click(&mut runtime, "age-inactive-trigger");
    // The list is longer than what it shows: Home goes to "Off".
    runtime.key(KeyEvent::from(Key::Home));
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(
        asked(&runtime)[1].2,
        json!({"patch": {"storageCleanup": {"worktreeAfterDays": null}}})
    );
}

#[test]
fn a_custom_age_is_saved_when_a_number_is_typed() {
    let mut runtime = scene("settings-maintenance");
    // 45 days are no preset: the field stands there, with them in it.
    assert_eq!(
        main_of(&runtime)
            .upkeep_field(talia_native::app::upkeep::Field::Days(
                talia_native_client::upkeep::Age::Inactive
            ))
            .text,
        "45"
    );
    click(&mut runtime, "age-logs-trigger");
    // Choosing it saves nothing.
    runtime.key(KeyEvent::from(Key::End));
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert!(asked(&runtime).is_empty());
    click(&mut runtime, "days-logs");
    runtime.key(KeyEvent::from(Key::End));
    for _ in 0..4 {
        runtime.key(KeyEvent::from(Key::Backspace));
    }
    type_in(&mut runtime, "21");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    let calls = asked(&runtime);
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(
        calls[0].2,
        json!({"patch": {"storageCleanup": {"logsAfterDays": 21}}})
    );
}

#[test]
fn the_prefix_example_does_not_name_the_other_app() {
    let mut runtime = scene("settings-worktrees");
    show(&mut runtime, "row-branch-prefix");
    let said = said(&runtime);
    assert!(said.contains("produces talia/add-search"), "{said}");
}

#[test]
fn a_typed_prefix_is_saved_by_return_and_by_escape_which_goes_back_to_the_list() {
    let mut runtime = scene("settings-worktrees");
    click(&mut runtime, "branch-prefix");
    runtime.key(KeyEvent::from(Key::End));
    type_in(&mut runtime, "x");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    let calls = asked(&runtime);
    assert_eq!(calls.len(), 1, "{calls:?}");
    let prefix = calls[0].2["patch"]["branchNamePrefix"].as_str();
    assert!(
        prefix.is_some_and(|prefix| prefix.contains('x')),
        "{calls:?}"
    );

    type_in(&mut runtime, "y");
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).settings_page(), Some(Page::Home));
    let calls = asked(&runtime);
    assert_eq!(calls.len(), 2, "{calls:?}");
    let prefix = calls[1].2["patch"]["branchNamePrefix"].as_str();
    assert!(
        prefix.is_some_and(|prefix| prefix.contains("xy")),
        "{calls:?}"
    );
}

fn git(folder: &Path, args: &[&str]) {
    let done = Command::new("git")
        .arg("-C")
        .arg(folder)
        .args(["-c", "user.name=t", "-c", "user.email=t@t.invalid"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .status()
        .expect("git runs");
    assert!(done.success(), "git {args:?}");
}

/// A worktree where the server makes its own, on a branch of its own.
fn worktree(home: &Home, name: &str) -> PathBuf {
    let folder = home.path().join("base/worktrees/project").join(name);
    let project = home.path().join("project");
    let folder_name = folder.to_str().expect("a path");
    git(
        &project,
        &["worktree", "add", "-q", "-b", name, folder_name],
    );
    folder
}

#[test]
fn a_real_server_deletes_a_merged_worktree_and_keeps_one_with_local_changes() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    // Everything it deletes is in this folder.
    let home = Home::new();
    let project = home.path().join("project");
    git(&project, &["init", "-q", "-b", "main"]);
    git(&project, &["commit", "-q", "--allow-empty", "-m", "first"]);
    let merged = worktree(&home, "merged");
    std::fs::write(merged.join("lamp"), "lit").expect("a file");
    git(&merged, &["add", "lamp"]);
    git(&merged, &["commit", "-q", "-m", "lamp"]);
    git(&project, &["merge", "-q", "--ff-only", "merged"]);
    let changed = worktree(&home, "changed");
    std::fs::write(changed.join("horn"), "loud").expect("a file");

    let (server, link) = tokio.block_on(async {
        let server = Talia::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        for (name, folder) in [("merged", &merged), ("changed", &changed)] {
            let thread = json!({
                "type": "thread.create", "createdBy": "user", "creationSource": "web",
                "commandId": format!("command-{name}"), "threadId": name,
                "projectId": PROJECT, "title": name,
                "modelSelection": {"instanceId": "claudeAgent", "model": "claude-opus-5-5"},
                "runtimeMode": "full-access", "interactionMode": "default",
                "branch": name, "worktreePath": folder,
            });
            call(&session, "orchestration.dispatchCommand", &thread).await;
            let done = archive(&format!("command-archive-{name}"), name);
            call(&session, "orchestration.dispatchCommand", &done).await;
        }
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let host = host_with(Store::in_home(&home.path().join("home")), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    crate::enter(&mut runtime, &link);
    until(&mut runtime, "the window", |runtime| {
        runtime.find("open-settings").is_some()
    });
    runtime.click("open-settings");
    until(&mut runtime, "the settings", |runtime| {
        runtime.find("settings-pages").is_some()
    });
    to_maintenance(&mut runtime);
    until(&mut runtime, "the rules", |runtime| {
        runtime.find("upkeep-worktreeUnchanged").is_some()
    });
    // All rules are off until one is turned on.
    assert!(merged.exists() && changed.exists());
    runtime.click("upkeep-worktreeUnchanged");
    until(&mut runtime, "the merged worktree to go", |_| {
        !merged.exists()
    });
    assert!(changed.exists(), "local changes are kept");

    until(&mut runtime, "a button to press", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.may_delete_now() && main.cleanup_report().is_some())
    });
    runtime.click("delete-now");
    until(&mut runtime, "the question", |runtime| {
        runtime.find("delete-now-confirm").is_some()
    });
    wait_out_a_double_click(&mut runtime);
    runtime.click("delete-now-confirm");
    until(&mut runtime, "the run", |runtime| {
        said(runtime).contains("Cleanup finished")
    });
    assert!(changed.exists(), "local changes are kept");
    assert!(changed.join("horn").exists());
    runtime.click("last-run");
    until(&mut runtime, "why it was kept", |runtime| {
        let main = runtime.state.main();
        let report = main.and_then(|main| main.cleanup_report());
        report.is_some_and(|report| {
            report
                .entries
                .iter()
                .any(|one| one.outcome == "kept" && one.thread_title.as_deref() == Some("changed"))
        })
    });
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn a_long_trace_id_of_a_log_stays_in_its_column() {
    let runtime = scene("settings-diagnostics");
    let rect = |key: &str| {
        let elements = runtime.elements();
        let found = elements.iter().find(|one| one.key.as_deref() == Some(key));
        found.unwrap_or_else(|| panic!("no {key}")).rect
    };
    let [x, _, width, _] = rect("copy-log-0");
    // The messages of all rows start at one place: the list's cause column is further right.
    let messages = runtime.elements();
    let message = messages
        .iter()
        .find(|one| one.key.as_deref() == Some("Message"))
        .expect("the head of the messages");
    assert!(width > 0.0);
    assert!(
        x + width <= message.rect[0],
        "{x} {width} {:?}",
        message.rect
    );
}

#[test]
fn a_process_is_stopped_only_after_a_question_that_names_it() {
    let mut runtime = scene("settings-diagnostics");
    click(&mut runtime, "SIGKILL-700");
    let words = said(&runtime);
    assert!(
        words.contains("Send SIGKILL to lamp-agent (PID 700)?"),
        "{words}"
    );
    assert!(asked(&runtime).is_empty());
    click(&mut runtime, "signal-cancel");
    assert!(runtime.find("signal-question").is_none());

    // The second press of a double click does not answer it.
    runtime.click("SIGINT-700");
    runtime.frame(FRAME);
    runtime.click("signal-confirm");
    settle(&mut runtime);
    assert!(asked(&runtime).is_empty());
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(runtime.find("signal-question").is_none());
    assert_eq!(main_of(&runtime).settings_page(), Some(Page::Diagnostics));

    click(&mut runtime, "SIGINT-700");
    wait_out_a_double_click(&mut runtime);
    click(&mut runtime, "signal-confirm");
    let [(number, SIGNAL, payload)] = &asked(&runtime)[..] else {
        panic!("one signal: {:?}", asked(&runtime));
    };
    assert_eq!(
        *payload,
        json!({"pid": 700, "startTimeMs": 1000, "signal": "SIGINT"})
    );
    // Nothing more is sent to it while the answer is awaited.
    click(&mut runtime, "SIGKILL-700");
    assert!(runtime.find("signal-question").is_none());

    refuse(&mut runtime, *number, "Not yours to stop.");
    let words = said(&runtime);
    assert!(words.contains("Could not send SIGINT"), "{words}");
    assert!(words.contains("Not yours to stop."), "{words}");
}

#[test]
fn background_activity_is_saved_as_the_web_app_writes_it() {
    let mut runtime = scene("settings-maintenance-background");
    let words = said(&runtime);
    assert!(words.contains("Background Activity"), "{words}");
    click(&mut runtime, "pauseWhenOnBattery");
    let calls = asked(&runtime);
    let patch = &calls[0].2["patch"]["backgroundActivity"];
    assert_eq!(patch["schemaVersion"], 1, "{calls:?}");
    assert!(patch["overrides"].is_object(), "{calls:?}");

    click(&mut runtime, "background-done");
    assert!(runtime.find("background-dialog").is_none());
    click(&mut runtime, "keep-awake");
    let calls = asked(&runtime);
    assert_eq!(
        calls.last().map(|one| one.2.clone()),
        Some(json!({"patch": {"keepAwakeWhileAgentsWork": false}})),
        "{calls:?}"
    );
}

#[test]
fn new_worktrees_start_from_the_remote_and_populate_submodules_as_chosen() {
    let mut runtime = scene("settings-worktrees");
    click(&mut runtime, "start-from-remote");
    assert_eq!(
        asked(&runtime)[0].2,
        json!({"patch": {"newWorktreesStartFromOrigin": false}})
    );
    assert!(runtime.find("worktree-submodules-trigger").is_none());
    click(&mut runtime, "creation-advanced");
    click(&mut runtime, "worktree-submodules-trigger");
    runtime.key(KeyEvent::from(Key::End));
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(
        asked(&runtime)[1].2,
        json!({"patch": {"worktreeSubmodules": "none"}})
    );
}

#[test]
fn the_updates_switches_are_saved_and_put_back() {
    let mut runtime = scene("settings-maintenance");
    // Both are on unless switched off, so there is nothing to put back.
    assert!(runtime.find("reset-provider-checks").is_none());
    click(&mut runtime, "provider-checks");
    click(&mut runtime, "continue-threads");
    let calls = asked(&runtime);
    assert_eq!(
        calls.iter().map(|one| one.2.clone()).collect::<Vec<_>>(),
        [
            json!({"patch": {"enableProviderUpdateChecks": false}}),
            json!({"patch": {"continueThreadsAfterServerUpdate": false}}),
        ]
    );
    click(&mut runtime, "reset-continue-threads");
    assert_eq!(
        asked(&runtime)[2].2,
        json!({"patch": {"continueThreadsAfterServerUpdate": true}})
    );
}

#[test]
fn a_real_server_fills_the_page_diagnostics() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, link) = tokio.block_on(async {
        let server = Talia::start(&home, 0).await;
        let session = server.pair().await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let host = host_with(Store::in_home(&home.path().join("home")), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    crate::enter(&mut runtime, &link);
    until(&mut runtime, "the window", |runtime| {
        runtime.find("open-settings").is_some()
    });
    runtime.click("open-settings");
    until(&mut runtime, "the settings", |runtime| {
        runtime.find("nav-maintenance").is_some()
    });
    to_maintenance(&mut runtime);
    // The last cleanup, which every server does as it starts, and the size of its database come after
    // the page is drawn and make it longer above the way there.
    until(&mut runtime, "the way there", |runtime| {
        let main = runtime.state.main();
        runtime.find("view-diagnostics").is_some()
            && main.is_some_and(|main| {
                main.cleanup_report().is_some() && main.database_size().is_some()
            })
    });
    show(&mut runtime, "view-diagnostics");
    runtime.click("view-diagnostics");
    until(&mut runtime, "every answer", |runtime| {
        runtime.state.main().is_some_and(|main| {
            let page = main.diagnostics();
            page.processes.data.is_some()
                && page.traces.data.is_some()
                && page.history.data.is_some()
        })
    });
    let page = main_of(&runtime).diagnostics();
    for error in [
        &page.processes.error,
        &page.traces.error,
        &page.history.error,
    ] {
        assert_eq!(*error, None);
    }
    let traces = page.traces.data.as_ref().expect("the traces");
    assert!(traces.record_count > 0, "{traces:?}");
    drop(runtime);
    tokio.block_on(server.kill());
}

/// What the server says of its settings, with `storage` as the rules.
fn told(runtime: &mut Runtime<App>, storage: Value) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut config = main.server_config().value().clone();
        config["settings"]["storageCleanup"] = storage;
        main.set_config(&config);
    });
    settle(runtime);
}

fn clear_field(runtime: &mut Runtime<App>, key: &str) {
    click(runtime, key);
    runtime.key(KeyEvent::from(Key::End));
    for _ in 0..4 {
        runtime.key(KeyEvent::from(Key::Backspace));
    }
    settle(runtime);
}

/// `StorageSettings.tsx:279-283`: going from the field to the list beside it saves nothing.
#[test]
fn review_going_to_the_list_beside_a_half_typed_age_saves_nothing() {
    let mut runtime = scene("settings-maintenance");
    clear_field(&mut runtime, "days-inactive");
    type_in(&mut runtime, "1");
    click(&mut runtime, "age-inactive-trigger");
    let calls = asked(&runtime);
    assert!(
        calls.is_empty(),
        "the server deletes by it at once: {calls:?}"
    );
}

#[test]
fn review_off_is_sent_while_the_age_before_it_is_still_being_saved() {
    let mut runtime = scene("settings-maintenance");
    told(
        &mut runtime,
        json!({ "worktreeKeepWhen": "uncommitted-changes" }),
    );
    let choose = |runtime: &mut Runtime<App>, id: &str| {
        let id = id.to_owned();
        runtime.update(move |app, _| {
            let main = app.main_mut().expect("the main screen");
            main.choose_age(talia_native_client::upkeep::Age::Inactive, &id);
        });
        settle(runtime);
    };
    choose(&mut runtime, "1");
    choose(&mut runtime, "off");
    let calls = asked(&runtime);
    assert_eq!(calls.len(), 2, "\"Off\" was never sent: {calls:?}");
}

#[test]
fn review_a_second_press_of_a_switch_takes_the_first_back() {
    let mut runtime = scene("settings-maintenance");
    click(&mut runtime, "upkeep-worktreeOnDelete");
    click(&mut runtime, "upkeep-worktreeOnDelete");
    let calls = asked(&runtime);
    let sent: Vec<Value> = { calls.iter() }
        .map(|one| one.2["patch"]["storageCleanup"]["worktreeOnDelete"].clone())
        .collect();
    assert_ne!(sent, [json!(true), json!(true)]);
}

#[test]
fn review_a_question_whose_rules_changed_is_not_answered_by_the_press_for_the_old_ones() {
    let mut runtime = scene("settings-maintenance");
    told(&mut runtime, json!({ "logsAfterDays": 90 }));
    click(&mut runtime, "delete-now");
    wait_out_a_double_click(&mut runtime);
    assert!(said(&runtime).contains("No worktree is deleted."));
    // Another client, or this page's own save that is answered only now.
    told(&mut runtime, json!({ "worktreeAfterDays": 1 }));
    click(&mut runtime, "delete-now-confirm");
    let calls = asked(&runtime);
    assert!(
        calls.is_empty(),
        "it ran by rules nobody was asked about: {calls:?}"
    );
}

#[test]
fn review_an_answer_that_never_came_is_not_called_not_saved() {
    let mut runtime = scene("settings-maintenance");
    click(&mut runtime, "upkeep-worktreeOnDelete");
    let number = asked(&runtime)[0].0;
    let answer = Err(Refusal {
        tag: "NotReached".to_owned(),
        text: "The connection broke before the server answered.".to_owned(),
    });
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Answered { number, answer });
    });
    settle(&mut runtime);
    assert!(!said(&runtime).contains("Setting not saved"));
}

#[test]
fn review_an_untouched_custom_age_does_not_look_like_a_rule_that_is_on() {
    let mut runtime = scene("settings-maintenance");
    click(&mut runtime, "age-logs-trigger");
    runtime.key(KeyEvent::from(Key::End));
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    click(&mut runtime, "days-logs");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    let sent = asked(&runtime).len();
    click(&mut runtime, "days-inactive");
    let shown = main_of(&runtime).custom_age(talia_native_client::upkeep::Age::Logs);
    assert!(
        sent == 1 || !shown,
        "\"Custom 8 days\" is shown and the rule is off"
    );
}

#[test]
fn review_a_session_that_could_not_be_read_is_asked_for_again() {
    let mut runtime = scene("settings-worktrees");
    click(&mut runtime, "settings-back");
    to_maintenance(&mut runtime);
    let fetches = |runtime: &Runtime<App>| {
        let Server::Scripted(actions) = &main_of(runtime).server else {
            panic!("a scene has no server");
        };
        let numbers = actions.iter().filter_map(|action| match action {
            Action::Fetch { number, .. } => Some(*number),
            _ => None,
        });
        numbers.collect::<Vec<_>>()
    };
    let number = *fetches(&runtime).last().expect("the session is read");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let file = Err(Refusal {
            tag: "NotReached".to_owned(),
            text: "Not connected.".to_owned(),
        });
        main.heard(Event::Fetched { number, file });
    });
    settle(&mut runtime);
    let before = fetches(&runtime).len();
    // The connection is back: the report's stream begins anew.
    let follow = { main_of(&runtime) };
    let Server::Scripted(actions) = &follow.server else {
        panic!("a scene has no server");
    };
    let stream = actions.iter().rev().find_map(|action| match action {
        Action::Follow { number, follow } if follow.method == "server.getStorageCleanupReport" => {
            Some(*number)
        }
        _ => None,
    });
    let number = stream.expect("the report is followed");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Streamed {
            number,
            news: talia_native_client::News::Again,
        });
    });
    settle(&mut runtime);
    assert!(
        fetches(&runtime).len() > before,
        "\"Delete now\" stays grey, without a word"
    );
}

/// `StorageSettings.tsx:279-283`: a field that is left is saved. If it is not, what it shows is not
/// what the server deletes by.
#[test]
fn review_an_age_that_is_left_by_tab_is_saved() {
    let mut runtime = scene("settings-maintenance");
    clear_field(&mut runtime, "days-inactive");
    type_in(&mut runtime, "300");
    runtime.key(KeyEvent::from(Key::Tab));
    settle(&mut runtime);
    let calls = asked(&runtime);
    assert_eq!(calls.len(), 1, "300 is shown, the server goes on with 45");
}

#[test]
fn a_typed_age_is_saved_after_its_list_was_opened_and_shut() {
    let mut runtime = scene("settings-maintenance");
    clear_field(&mut runtime, "days-inactive");
    type_in(&mut runtime, "300");
    click(&mut runtime, "age-inactive-trigger");
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(asked(&runtime).is_empty());
    runtime.key(KeyEvent::from(Key::Tab));
    runtime.key(KeyEvent::from(Key::Tab));
    settle(&mut runtime);
    let calls = asked(&runtime);
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(
        calls[0].2,
        json!({"patch": {"storageCleanup": {"worktreeAfterDays": 300}}})
    );
}

#[test]
fn off_takes_back_a_half_typed_age() {
    let mut runtime = scene("settings-maintenance");
    clear_field(&mut runtime, "days-inactive");
    type_in(&mut runtime, "1");
    click(&mut runtime, "age-inactive-trigger");
    runtime.key(KeyEvent::from(Key::Home));
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    runtime.key(KeyEvent::from(Key::Tab));
    settle(&mut runtime);
    let calls = asked(&runtime);
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(
        calls[0].2,
        json!({"patch": {"storageCleanup": {"worktreeAfterDays": null}}})
    );
}

/// The server takes the change of call `number`: its settings now have `key` of the rules so.
fn taken(runtime: &mut Runtime<App>, number: u64, key: &'static str, value: Value) {
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut settings = main.server_config().settings().clone();
        settings["storageCleanup"][key] = value;
        let answer = Ok(settings);
        main.heard(Event::Answered { number, answer });
    });
    settle(runtime);
}

#[test]
fn delete_now_waits_for_a_rule_that_is_on_its_way() {
    let mut runtime = scene("settings-maintenance");
    // The merged rule is on; the server has not heard yet that it is off.
    click(&mut runtime, "upkeep-worktreeOnMerge");
    let number = asked(&runtime)[0].0;
    assert!(said(&runtime).contains("Saving the rules…"));
    click(&mut runtime, "delete-now");
    assert!(runtime.find("delete-now-question").is_none());

    taken(&mut runtime, number, "worktreeOnMerge", json!(false));
    assert!(!said(&runtime).contains("Saving the rules…"));
    click(&mut runtime, "delete-now");
    wait_out_a_double_click(&mut runtime);

    // A change that is sent while the question is up holds it too.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.set_cleanup_flag(talia_native_client::upkeep::Flag::Merged, true);
    });
    settle(&mut runtime);
    let number = asked(&runtime)[1].0;
    assert!(said(&runtime).contains("Saving the rules…"));
    click(&mut runtime, "delete-now-confirm");
    // Nor is a press that gets past the grey button taken.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.confirm_delete_now(1e9, 0.5);
    });
    settle(&mut runtime);
    assert_eq!(asked(&runtime).len(), 2, "{:?}", asked(&runtime));
    assert!(runtime.find("delete-now-question").is_some());

    taken(&mut runtime, number, "worktreeOnMerge", json!(true));
    // The rules are not those it was asked about: asked again, then taken.
    wait_out_a_double_click(&mut runtime);
    click(&mut runtime, "delete-now-confirm");
    assert!(said(&runtime).contains("The rules changed while you were asked."));
    assert_eq!(asked(&runtime).len(), 2);
    wait_out_a_double_click(&mut runtime);
    click(&mut runtime, "delete-now-confirm");
    let calls = asked(&runtime);
    assert_eq!(calls.last().map(|one| one.1), Some(RUN), "{calls:?}");
}

/// What changed is said over what goes, and is in sight wherever that was read to.
#[test]
fn what_changed_is_in_sight_when_delete_now_asks_again_in_a_low_window() {
    let mut runtime = crate::scene_in("settings-maintenance-ask", (400.0, 360.0), || scenes::NOW);
    wait_out_a_double_click(&mut runtime);
    for _ in 0..20 {
        runtime.key(KeyEvent::from(Key::PageDown));
        runtime.frame(FRAME);
    }
    settle(&mut runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.set_cleanup_flag(talia_native_client::upkeep::Flag::Merged, false);
    });
    settle(&mut runtime);
    let whole = |runtime: &Runtime<App>, key: &str| {
        let mut all = runtime.elements().into_iter();
        let one = all.find(|one| one.key.as_deref() == Some(key));
        let one = one.unwrap_or_else(|| panic!("no {key}"));
        { one.rect.iter().zip(one.visible) }.all(|(a, b)| (a - b).abs() < 1.0)
    };
    assert!(whole(&runtime, "delete-now-saving"));
    let number = asked(&runtime)[0].0;
    taken(&mut runtime, number, "worktreeOnMerge", json!(false));
    for _ in 0..20 {
        runtime.key(KeyEvent::from(Key::PageDown));
        runtime.frame(FRAME);
    }
    wait_out_a_double_click(&mut runtime);
    click(&mut runtime, "delete-now-confirm");
    assert!(whole(&runtime, "delete-now-changed"));
    assert_eq!(asked(&runtime).len(), 1, "{:?}", asked(&runtime));

    // Once more, with the same words: they come into sight again.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.set_cleanup_flag(talia_native_client::upkeep::Flag::Merged, true);
    });
    settle(&mut runtime);
    let number = asked(&runtime)[1].0;
    taken(&mut runtime, number, "worktreeOnMerge", json!(true));
    wait_out_a_double_click(&mut runtime);
    for _ in 0..20 {
        runtime.key(KeyEvent::from(Key::PageDown));
        runtime.frame(FRAME);
    }
    settle(&mut runtime);
    assert!(!whole(&runtime, "delete-now-changed"), "it was read away");
    click(&mut runtime, "delete-now-confirm");
    assert!(whole(&runtime, "delete-now-changed"));
    assert_eq!(asked(&runtime).len(), 2, "{:?}", asked(&runtime));
}

/// With the question `question` up, ⌘K does nothing, Tab stays in it and Escape ends it.
fn holds_the_keys(runtime: &mut Runtime<App>, question: &str) {
    runtime.update(|app, _| {
        let rule = |command: &str, key: &str| {
            json!({"command": command, "shortcut": {"key": key, "metaKey": false,
                "ctrlKey": false, "shiftKey": false, "altKey": false, "modKey": true}})
        };
        let rules = json!([rule("commandPalette.toggle", "k")]);
        // Not a whole configuration: that is a new connection, which takes a question away.
        let event = json!({"version": 1, "type": "keybindingsUpdated",
            "payload": {"keybindings": rules, "issues": []}});
        app.main_mut().expect("the main screen").configured(&event);
    });
    settle(runtime);
    assert!(runtime.find(question).is_some(), "no {question}");
    let page = main_of(runtime).settings_page();

    crate::keyboard::letter(runtime, 'k');
    assert!(main_of(runtime).palette().is_none(), "{question}");
    assert_eq!(main_of(runtime).settings_page(), page, "{question}");
    assert!(runtime.find(question).is_some(), "{question}");

    let mut stops = std::collections::BTreeSet::new();
    for _ in 0..3 {
        runtime.key(KeyEvent::from(Key::Tab));
        settle(runtime);
        let focused = { runtime.elements().into_iter() }.find(|element| element.focused);
        let path = focused.map(|element| element.path).unwrap_or_default();
        assert!(path.contains(question), "{question}: {path}");
        stops.insert(path);
    }
    assert!(stops.len() > 1, "{question}: {stops:?}");

    runtime.key(KeyEvent::from(Key::Escape));
    settle(runtime);
    assert!(runtime.find(question).is_none(), "{question}");
    // The keys are the app's again.
    crate::keyboard::letter(runtime, 'k');
    assert!(main_of(runtime).palette().is_some(), "{question}");
}

#[test]
fn no_key_reaches_beneath_the_question_of_delete_now() {
    let mut runtime = scene("settings-maintenance");
    click(&mut runtime, "delete-now");
    holds_the_keys(&mut runtime, "delete-now-question");
}

#[test]
fn no_key_reaches_beneath_the_question_of_a_signal() {
    let mut runtime = scene("settings-diagnostics");
    click(&mut runtime, "SIGINT-700");
    holds_the_keys(&mut runtime, "signal-question");
}

#[test]
fn no_key_reaches_beneath_the_question_of_an_update() {
    let mut runtime = scene("update-desktop");
    // The scene answers only the newest question about the session, which need not be the
    // updates': answer them all, then press "Update".
    let asked: Vec<u64> = { crate::window::actions(&runtime).iter() }
        .filter_map(|action| match action {
            Action::Fetch {
                number,
                source: Source::Own(_),
                ..
            } => Some(*number),
            _ => None,
        })
        .collect();
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        for number in asked {
            let session = json!({"authenticated": true,
                "permissions": ["environment:maintain", "providers:manage"]});
            let file = Ok(File {
                bytes: session.to_string().into_bytes().into(),
                decoded: None,
            });
            main.heard(Event::Fetched { number, file });
        }
        main.update_server();
    });
    settle(&mut runtime);
    holds_the_keys(&mut runtime, "update-question");
}

fn manage(runtime: &mut Runtime<App>, locked: &[&str]) {
    let main = runtime.state.main_mut().expect("the main screen");
    let mut config = main.server_config().value().clone();
    config["managedPolicy"] = json!({"organization": "Example Corp", "lockedSettings": locked});
    main.set_config(&config);
    settle(runtime);
}

/// Whether what has this key takes no press, and says who decides.
fn is_locked(runtime: &Runtime<App>, key: &str) -> bool {
    let elements = runtime.elements();
    let one = elements
        .iter()
        .find(|one| one.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("no {key}"));
    // The reason is on what wraps the control, so its own help is not asked for.
    let why = Some("Managed by Example Corp.");
    one.disabled && elements.iter().any(|one| one.help.as_deref() == why)
}

#[test]
fn a_policy_locks_the_settings_of_these_pages() {
    let mut runtime = scene("settings-maintenance");
    let all = [
        "storageCleanup.worktreeOnMerge",
        "storageCleanup.browserArtifactsAfterDays",
        "enableProviderUpdateChecks",
        "keepAwakeWhileAgentsWork",
    ];
    manage(&mut runtime, &all);
    for key in [
        "upkeep-worktreeOnMerge",
        "age-artifacts-trigger",
        "provider-checks",
        "keep-awake",
    ] {
        assert!(is_locked(&runtime, key), "{key}");
        click(&mut runtime, key);
    }
    assert!(asked(&runtime).is_empty(), "{:?}", asked(&runtime));
    assert!(runtime.find("age-artifacts-list").is_none());
    // Only what is named: the rest is changed as before.
    for key in [
        "upkeep-worktreeOnDelete",
        "age-logs-trigger",
        "continue-threads",
    ] {
        assert!(!is_locked(&runtime, key), "{key}");
    }
    click(&mut runtime, "continue-threads");
    assert_eq!(asked(&runtime).len(), 1);
    // A lock on a project's rules locks the machine's too, as in the web app.
    manage(&mut runtime, &["worktreeCleanup"]);
    for key in ["upkeep-worktreeOnDelete", "age-inactive-trigger"] {
        assert!(is_locked(&runtime, key), "{key}");
    }
    assert!(!is_locked(&runtime, "age-logs-trigger"));
}

#[test]
fn a_locked_field_takes_no_typing_and_has_no_way_back() {
    let mut runtime = scene("settings-worktrees");
    assert!(runtime.find("reset-branch-prefix").is_none());
    click(&mut runtime, "branch-prefix");
    type_in(&mut runtime, "x");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    let before = asked(&runtime).len();
    assert_eq!(before, 1, "{:?}", asked(&runtime));

    manage(&mut runtime, &["branchNamePrefix", "branchNamingMode"]);
    let field = |runtime: &Runtime<App>| main_of(runtime).upkeep_field(Field::Prefix).text.clone();
    let held = field(&runtime);
    assert!(is_locked(&runtime, "branch-naming-trigger"));
    // The setting was changed above, and the arrow that takes that back is gone.
    assert!(runtime.find("reset-branch-prefix").is_none());
    click(&mut runtime, "branch-prefix");
    type_in(&mut runtime, "y");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(field(&runtime), held);
    assert_eq!(asked(&runtime).len(), before, "{:?}", asked(&runtime));
}

/// The three GiB the scene's database holds are offered back.
fn status(runtime: &mut Runtime<App>, can: bool, failure: Option<&str>) {
    let mut status = json!({
        "databaseBytes": 8_589_934_592_u64, "reclaimableBytes": 3_221_225_472_u64,
        "incrementalVacuumEnabled": false, "canReclaim": can,
        "compactCommand": "sqlite3 'there.sqlite' 'VACUUM'",
    });
    if let Some(failure) = failure {
        status["reclaimFailure"] = json!(failure);
    }
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        main.set_database_status(status);
    });
    settle(runtime);
}

#[test]
fn the_database_is_rewritten_only_after_the_question() {
    let mut runtime = scene("settings-maintenance-database");
    show(&mut runtime, "database-reclaim");
    let words = said(&runtime);
    assert!(words.contains("3.0 GiB on workshop"), "{words}");
    click(&mut runtime, "database-reclaim");
    let words = said(&runtime);
    assert!(words.contains("Reclaim 3.0 GiB on workshop?"), "{words}");
    assert!(words.contains("about 3 min"), "{words}");
    click(&mut runtime, "database-cancel");
    assert!(runtime.find("database-question").is_none());

    // Leaving the page takes the question away.
    click(&mut runtime, "database-reclaim");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_settings(Page::Diagnostics);
    });
    settle(&mut runtime);
    assert!(!main_of(&runtime).asking_reclaim());
    assert!(asked(&runtime).is_empty());

    let mut runtime = scene("settings-maintenance-database");
    show(&mut runtime, "database-reclaim");
    // The second press of a double click does not answer it.
    runtime.click("database-reclaim");
    runtime.frame(FRAME);
    runtime.click("database-confirm");
    settle(&mut runtime);
    assert!(asked(&runtime).is_empty());
    wait_out_a_double_click(&mut runtime);
    click(&mut runtime, "database-confirm");
    let [(number, RECLAIM, payload)] = &asked(&runtime)[..] else {
        panic!("one rewrite: {:?}", asked(&runtime));
    };
    assert_eq!(*payload, json!({}));
    let number = *number;
    assert!(said(&runtime).contains("Reclaiming…"));
    click(&mut runtime, "database-reclaim");
    assert!(runtime.find("database-question").is_none());

    refuse(
        &mut runtime,
        number,
        r#"{"_tag":"DatabaseReclaimError","reason":"Wait until no agent works, then try again."}"#,
    );
    let words = said(&runtime);
    assert!(
        words.contains("Could not reclaim space on workshop"),
        "{words}"
    );
    assert!(
        words.contains("Wait until no agent works, then try again."),
        "{words}"
    );
    assert!(!words.contains("Reclaiming…"), "{words}");
    assert!(!words.contains("DatabaseReclaimError"), "{words}");

    status(&mut runtime, true, Some("The disk is full."));
    assert!(said(&runtime).contains("The last attempt failed: The disk is full."));
}

/// What it deletes does not come back: nothing is sent before the answer to the question.
#[test]
fn old_tool_calls_are_deleted_only_after_the_question() {
    let mut runtime = scene("settings-maintenance-database");
    show(&mut runtime, "old-tool-calls");
    let words = said(&runtime);
    assert!(words.contains("Database: 8.0 GiB."), "{words}");
    click(&mut runtime, "old-tool-calls");
    let words = said(&runtime);
    for part in ["deleted for good", "30 days", "2 days"] {
        assert!(words.contains(part), "{words}");
    }
    click(&mut runtime, "old-tool-calls-cancel");
    assert!(runtime.find("old-tool-calls-question").is_none());

    // The second press of a double click does not answer it.
    show(&mut runtime, "old-tool-calls");
    runtime.click("old-tool-calls");
    runtime.frame(FRAME);
    runtime.click("old-tool-calls-confirm");
    settle(&mut runtime);
    assert!(asked(&runtime).is_empty());
    wait_out_a_double_click(&mut runtime);
    click(&mut runtime, "old-tool-calls-confirm");
    let patch = |on: bool| json!({"patch": {"deleteOldToolCalls": on}});
    let sent = |runtime: &Runtime<App>| -> Vec<Value> {
        { asked(runtime).into_iter() }
            .map(|(_, method, payload)| {
                assert_eq!(method, UPDATE);
                payload
            })
            .collect()
    };
    assert_eq!(sent(&runtime), [patch(true)]);
    // Off needs no question.
    click(&mut runtime, "old-tool-calls");
    assert!(runtime.find("old-tool-calls-question").is_none());
    assert_eq!(sent(&runtime), [patch(true), patch(false)]);
}

#[test]
fn a_server_that_cannot_delete_old_tool_calls_has_no_switch_for_it() {
    let mut runtime = scene("settings-maintenance");
    show(&mut runtime, "old-tool-calls");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.set_config(&json!({
            "environment": {"environmentId": "environment-workshop", "label": "workshop"},
            "settings": {},
        }));
    });
    settle(&mut runtime);
    assert!(runtime.find("old-tool-calls").is_none());
    // A project's page has nothing of the whole machine.
    let runtime = scene("settings-maintenance-project");
    assert!(runtime.find("old-tool-calls").is_none());
}

#[test]
fn a_database_the_session_cannot_rewrite_gives_the_command_and_can_be_put_away() {
    let mut runtime = scene("settings-maintenance-database");
    status(&mut runtime, false, None);
    assert!(runtime.find("database-reclaim").is_none());
    show(&mut runtime, "database-copy");
    assert!(said(&runtime).contains("sqlite3 'there.sqlite' 'VACUUM'"));
    click(&mut runtime, "database-dismiss");
    assert!(runtime.find("database-copy").is_none());
    // And it stays away.
    status(&mut runtime, true, None);
    assert!(runtime.find("database-reclaim").is_none());

    let runtime = scene("settings-maintenance");
    assert!(runtime.find("database-head").is_none());
}

/// As picking "Lighthouse" in the head does.
fn pick_project(runtime: &mut Runtime<App>, project: Option<&str>) {
    let project = project.map(str::to_owned);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.set_settings_scope(project);
    });
    settle(runtime);
}

fn choose_mode(runtime: &mut Runtime<App>, mode: &str) {
    click(runtime, "worktree-cleanup-mode-trigger");
    click(runtime, &format!("worktree-cleanup-mode-option-{mode}"));
}

#[test]
fn a_project_is_given_rules_of_its_own_or_none() {
    let mut runtime = scene("settings-maintenance");
    assert!(runtime.find("worktree-cleanup-mode-trigger").is_none());
    pick_project(&mut runtime, Some("p1"));
    // It inherits: there are no rules to set, and what all projects share is not changed here.
    assert!(runtime.find("upkeep-worktreeOnMerge").is_none());
    assert!(runtime.find("keep-awake").is_none());
    assert!(runtime.find("provider-checks").is_none());
    assert!(said(&runtime).contains("Set for all projects"));
    // What deletes for the whole machine is not on a project's page.
    assert!(runtime.find("delete-now").is_none());
    assert!(!said(&runtime).contains("Delete old rotated logs"));

    choose_mode(&mut runtime, "custom");
    let patch = asked(&runtime)[0].2["patch"].clone();
    let written = &patch["projectSettingsOverrides"]["p1"]["worktreeCleanup"];
    assert_eq!(written["mode"], "custom", "{patch}");
    assert_eq!(written["rules"]["worktreeAfterDays"], 45, "{patch}");
    assert!(patch["storageCleanup"].is_null(), "{patch}");

    // A rule is the project's, built on what was just sent.
    click(&mut runtime, "upkeep-worktreeOnMerge");
    let patch = asked(&runtime)[1].2["patch"].clone();
    let written = &patch["projectSettingsOverrides"]["p1"]["worktreeCleanup"];
    assert_eq!(written["rules"]["worktreeOnMerge"], false, "{patch}");
    assert_eq!(written["rules"]["worktreeAfterDays"], 45, "{patch}");
    assert!(patch["storageCleanup"].is_null(), "{patch}");

    choose_mode(&mut runtime, "off");
    let patch = asked(&runtime)[2].2["patch"].clone();
    let written = &patch["projectSettingsOverrides"]["p1"]["worktreeCleanup"];
    assert_eq!(written["mode"], "off", "{patch}");
    assert!(runtime.find("upkeep-worktreeOnMerge").is_none());

    // All projects are not touched by any of it.
    pick_project(&mut runtime, None);
    assert!(runtime.find("worktree-cleanup-mode-trigger").is_none());
    assert!(runtime.find("keep-awake").is_some());
}

#[test]
fn a_switch_in_a_project_is_the_projects() {
    let mut runtime = scene("settings-maintenance");
    pick_project(&mut runtime, Some("p1"));
    click(&mut runtime, "continue-threads");
    let patch = asked(&runtime)[0].2["patch"].clone();
    assert_eq!(
        patch["projectSettingsOverrides"]["p1"]["continueThreadsAfterServerUpdate"], false,
        "{patch}"
    );
    assert!(
        patch["continueThreadsAfterServerUpdate"].is_null(),
        "{patch}"
    );
    assert!(said(&runtime).contains("Set for this project"));
}

#[test]
fn a_delete_question_does_not_outlive_what_it_was_asked_about() {
    let mut runtime = scene("settings-maintenance");
    click(&mut runtime, "delete-now");
    assert!(runtime.find("delete-now-question").is_some());
    pick_project(&mut runtime, Some("p1"));
    assert!(runtime.find("delete-now-question").is_none());
    // Nor does it come back with all projects.
    pick_project(&mut runtime, None);
    assert!(runtime.find("delete-now-question").is_none());
    assert!(asked(&runtime).is_empty());
}

/// The list of the two, which a scene's store does not keep across a switch.
fn name_the_machines(runtime: &mut Runtime<App>) {
    runtime.update(|app, _| {
        let current = app.machines.current.clone();
        let known = |label: &str| {
            let environment_id = format!("environment-{label}");
            Machine {
                current: current.as_ref() == Some(&environment_id),
                environment_id,
                label: label.to_owned(),
                origin: format!("https://{label}.example.test"),
            }
        };
        app.machines.known = vec![known("workshop"), known("attic")];
    });
    settle(runtime);
}

/// "workshop" shown with "attic" connected beside it.
fn two_machines() -> Runtime<App> {
    let mut runtime = scene("settings-maintenance");
    runtime.update(|app, _| {
        app.put_aside_scripted("environment-attic");
        let (_, fill) = { scenes::ALL.iter() }
            .find(|(name, _)| *name == "settings-maintenance")
            .expect("the scene");
        fill(app);
        let attic = app.scripted_aside("environment-attic").expect("attic");
        attic.close_settings();
        attic.environment = "attic".into();
        app.machines.current = Some("environment-workshop".to_owned());
    });
    name_the_machines(&mut runtime);
    runtime
}

/// The attic's screen, which is not shown.
fn attic<T>(runtime: &mut Runtime<App>, look: impl FnOnce(&Main) -> T) -> T {
    look(
        runtime
            .state
            .scripted_aside("environment-attic")
            .expect("attic"),
    )
}

fn shown_and_about(runtime: &Runtime<App>) -> (Option<String>, Option<String>) {
    (
        runtime.state.machines.current.clone(),
        main_of(runtime).settings_about().map(str::to_owned),
    )
}

#[test]
fn picking_another_machine_shows_its_page_and_leaves_the_window_where_it_is() {
    let workshop = Some("environment-workshop".to_owned());
    let mut runtime = two_machines();
    click(&mut runtime, "delete-now");
    // Nothing is picked: it is asked about both.
    let words = said(&runtime);
    assert!(words.contains(" and attic?"), "{words}");
    runtime.update(|app, _| app.open_settings_of("environment-attic", Page::Maintenance));
    settle(&mut runtime);
    let about = Some("environment-attic".to_owned());
    assert_eq!(shown_and_about(&runtime), (workshop.clone(), about));
    assert_eq!(
        attic(&mut runtime, Main::settings_page),
        Some(Page::Maintenance)
    );
    assert!(runtime.find("delete-now-question").is_none());
    assert!(asked(&runtime).is_empty());

    // What is pressed now is asked of the attic, and of nothing else.
    click(&mut runtime, "delete-now");
    // Both screens are filled alike, so both call their machine by the same name.
    assert!(runtime.find("delete-now-question").is_some());
    wait_out_a_double_click(&mut runtime);
    click(&mut runtime, "delete-now-confirm");
    let there: Vec<_> = attic(&mut runtime, asked_of);
    assert_eq!(there.len(), 1, "{there:?}");
    assert!(asked(&runtime).is_empty(), "{:?}", asked(&runtime));

    // Back by the picker itself: the attic keeps no page.
    name_the_machines(&mut runtime);
    click(&mut runtime, "settings-machine-trigger");
    click(&mut runtime, "settings-machine-option-environment-workshop");
    assert_eq!(shown_and_about(&runtime), (workshop, None));
    assert_eq!(main_of(&runtime).settings_page(), Some(Page::Maintenance));
    assert_eq!(attic(&mut runtime, Main::settings_page), None);
    assert!(asked(&runtime).is_empty());
}

/// A field's text is handed out rather than lent, so typing takes another way than pressing.
#[test]
fn what_is_typed_on_another_machines_page_is_that_machines() {
    let mut runtime = two_machines();
    runtime.update(|app, _| app.open_settings_of("environment-attic", Page::Worktrees));
    settle(&mut runtime);
    let prefix = |main: &Main| main.upkeep_field(Field::Prefix).text.clone();
    let here = prefix(main_of(&runtime));
    click(&mut runtime, "branch-prefix");
    runtime.key(KeyEvent::from(Key::End));
    type_in(&mut runtime, "x");
    assert!(attic(&mut runtime, prefix).ends_with('x'));
    assert_eq!(prefix(main_of(&runtime)), here);
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    let there = attic(&mut runtime, asked_of);
    assert_eq!(there.len(), 1, "{there:?}");
    assert!(asked(&runtime).is_empty(), "{:?}", asked(&runtime));
}

#[test]
fn a_button_that_leads_on_from_another_machines_page_leads_there_about_that_machine() {
    let mut runtime = two_machines();
    runtime.update(|app, _| app.open_settings_of("environment-attic", Page::Maintenance));
    settle(&mut runtime);
    click(&mut runtime, "view-diagnostics");
    assert_eq!(main_of(&runtime).settings_page(), Some(Page::Diagnostics));
    assert_eq!(
        main_of(&runtime).settings_about(),
        Some("environment-attic")
    );
    assert_eq!(
        attic(&mut runtime, Main::settings_page),
        Some(Page::Diagnostics)
    );
    click(&mut runtime, "close-settings");
    assert_eq!(main_of(&runtime).settings_page(), None);
    assert_eq!(attic(&mut runtime, Main::settings_page), None);
}

#[test]
fn a_page_without_a_picker_names_its_machine_when_there_are_several() {
    let mut runtime = scene("archive");
    assert_eq!(main_of(&runtime).settings_page(), Some(Page::Archived));
    assert!(runtime.find("settings-machine-named").is_none());
    runtime.update(|app, _| {
        let known = |id: &str, label: &str| Machine {
            environment_id: id.to_owned(),
            label: label.to_owned(),
            origin: format!("https://{label}.example.test"),
            current: id == "environment-workshop",
        };
        app.machines.known = vec![
            known("environment-workshop", "workshop"),
            known("environment-attic", "attic"),
        ];
        app.main_mut().expect("the main screen").environment = "workshop".into();
    });
    settle(&mut runtime);
    let named = { runtime.elements().into_iter() }
        .find(|one| one.key.as_deref() == Some("settings-machine-named"))
        .and_then(|one| one.text);
    assert_eq!(named.as_deref(), Some("on workshop"));
}

#[test]
fn one_machine_is_not_picked() {
    let runtime = scene("settings-maintenance");
    assert!(runtime.find("settings-machine-trigger").is_none());
}

/// Project "p1" given 100 days of inactivity by typing them, after the rule was off: what was sent,
/// and the server's settings before any of it.
fn typed_100_in_a_project() -> (Runtime<App>, Value) {
    let mut runtime = scene("settings-maintenance");
    let before = main_of(&runtime).server_config().settings().clone();
    pick_project(&mut runtime, Some("p1"));
    choose_mode(&mut runtime, "custom");
    click(&mut runtime, "age-inactive-trigger");
    runtime.key(KeyEvent::from(Key::Home));
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    click(&mut runtime, "age-inactive-trigger");
    runtime.key(KeyEvent::from(Key::End));
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    click(&mut runtime, "days-inactive");
    runtime.key(KeyEvent::from(Key::End));
    for _ in 0..4 {
        runtime.key(KeyEvent::from(Key::Backspace));
    }
    type_in(&mut runtime, "100");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(asked(&runtime).len(), 3, "{:?}", asked(&runtime));
    (runtime, before)
}

/// The settings after the server has taken this change of the project.
fn after_it(settings: &mut Value, payload: &Value) -> Value {
    settings["projectSettingsOverrides"]["p1"] =
        payload["patch"]["projectSettingsOverrides"]["p1"].clone();
    settings.clone()
}

fn news(runtime: &mut Runtime<App>, settings: Value) {
    let event = json!({"version": 1, "type": "settingsUpdated", "payload": {"settings": settings}});
    runtime.update(|app, _| app.main_mut().expect("the main screen").configured(&event));
    settle(runtime);
}

fn answered(runtime: &mut Runtime<App>, number: u64, settings: Value) {
    let answer = Ok(settings);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Answered { number, answer });
    });
    settle(runtime);
}

fn inactive_field(runtime: &Runtime<App>) -> String {
    let field = main_of(runtime).upkeep_field(Field::Days(Age::Inactive));
    field.text.clone()
}

/// The field shows the 100 days that hold, and Return in it sends nothing more.
fn holds_100(runtime: &mut Runtime<App>) {
    let rule = main_of(runtime).cleanup_rules().age(Age::Inactive);
    assert_eq!(rule, Some(100));
    assert_eq!(inactive_field(runtime), "100");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(runtime);
    assert_eq!(asked(runtime).len(), 3, "{:?}", asked(runtime));
}

#[test]
fn a_typed_age_of_a_project_stays_when_the_answer_comes_before_the_news() {
    let (mut runtime, mut settings) = typed_100_in_a_project();
    for (number, _, payload) in asked(&runtime) {
        let now = after_it(&mut settings, &payload);
        answered(&mut runtime, number, now);
    }
    holds_100(&mut runtime);
}

#[test]
fn a_typed_age_of_a_project_stays_when_the_news_comes_before_the_answer() {
    let (mut runtime, mut settings) = typed_100_in_a_project();
    for (number, _, payload) in asked(&runtime) {
        let now = after_it(&mut settings, &payload);
        news(&mut runtime, now.clone());
        answered(&mut runtime, number, now);
    }
    holds_100(&mut runtime);
}

#[test]
fn a_refused_age_of_a_project_leaves_the_field_with_what_holds() {
    let (mut runtime, mut settings) = typed_100_in_a_project();
    let calls = asked(&runtime);
    for (number, _, payload) in &calls[..2] {
        let now = after_it(&mut settings, payload);
        answered(&mut runtime, *number, now);
    }
    refuse(&mut runtime, calls[2].0, "not allowed");
    assert_eq!(main_of(&runtime).cleanup_rules().age(Age::Inactive), None);
    assert_ne!(inactive_field(&runtime), "100");
}

#[test]
fn return_in_a_field_nobody_typed_in_saves_nothing_over_a_rule() {
    let mut runtime = scene("settings-maintenance");
    click(&mut runtime, "age-inactive-trigger");
    runtime.key(KeyEvent::from(Key::End));
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    click(&mut runtime, "days-inactive");
    // As a field that was left behind the rule would be.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.upkeep_field_mut(Field::Days(Age::Inactive))
            .replace_text("8".to_owned());
    });
    settle(&mut runtime);
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert!(asked(&runtime).is_empty(), "{:?}", asked(&runtime));
}

#[test]
fn a_number_typed_for_a_project_is_dropped_when_its_rules_are_taken_away_elsewhere() {
    let mut runtime = scene("settings-maintenance");
    let mut settings = main_of(&runtime).server_config().settings().clone();
    pick_project(&mut runtime, Some("p1"));
    choose_mode(&mut runtime, "custom");
    let (number, _, payload) = asked(&runtime)[0].clone();
    let now = after_it(&mut settings, &payload);
    answered(&mut runtime, number, now);
    click(&mut runtime, "age-inactive-trigger");
    runtime.key(KeyEvent::from(Key::End));
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    click(&mut runtime, "days-inactive");
    type_in(&mut runtime, "1");
    let sent = asked(&runtime).len();
    // Another client turns the project's cleanup off.
    settings["projectSettingsOverrides"]["p1"] = json!({"worktreeCleanup": {"mode": "off"}});
    news(&mut runtime, settings);
    pick_project(&mut runtime, None);
    assert_eq!(asked(&runtime).len(), sent, "{:?}", asked(&runtime));
}

#[test]
fn a_pinned_machine_heads_the_picker() {
    let mut runtime = two_machines();
    let top = |runtime: &Runtime<App>, id: &str| {
        let key = format!("settings-machine-option-{id}");
        runtime.find(&key).expect("the option").1
    };
    let (first, second) = {
        let mut known = runtime.state.machines.known.iter();
        let mut id = || known.next().expect("a machine").environment_id.clone();
        (id(), id())
    };
    runtime.update(|app, _| app.pin_machine(&second, true));
    settle(&mut runtime);
    click(&mut runtime, "settings-machine-trigger");
    assert!(top(&runtime, &second) < top(&runtime, &first));
}
