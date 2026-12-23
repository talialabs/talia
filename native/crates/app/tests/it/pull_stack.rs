//! Merging, arming and rebasing a whole stack from the page of one of its pull requests.

use rune::{Env, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::right::Surface;
use talia_native::app::{App, Screen};
use talia_native::issues_scenes;
use talia_native::pull_review_scenes::talk_activity;
use talia_native::pull_stack_scenes::{detail, stack};
use talia_native::scenes::NOW;
use talia_native::{SIZE, host_with};
use talia_native_client::{NOT_CONNECTED, NOT_REACHED, Refusal, Store};
use talia_native_testing::{Home, Server};

use crate::issues::scripted_gh;
use crate::pulls::{asked, press, says};
use crate::server::{now, until};
use crate::threads::wait_out_a_double_click;
use crate::window::main_of;
use crate::{FRAME, enter, scene_timed, settle};

fn scene() -> Runtime<App> {
    scene_timed("pull-stack", || NOW)
}

fn reach(runtime: &mut Runtime<App>, key: &str) {
    let found = runtime.find(key).unwrap_or_else(|| panic!("no {key}"));
    if !(100.0..750.0).contains(&found.1) {
        runtime.wheel(1100.0, 450.0, 450.0 - found.1);
        settle(runtime);
    }
    press(runtime, key);
}

fn answered(runtime: &mut Runtime<App>, method: &str, value: Result<Value, Refusal>) {
    let main = runtime.state.main_mut().expect("the main screen");
    issues_scenes::answer(main, method, value);
    settle(runtime);
}

/// Answers a read of the page: the pull request and then its stack.
fn read(runtime: &mut Runtime<App>, detail: Value, stack: Value) {
    answered(runtime, "pullRequests.invalidate", Ok(Value::Null));
    answered(runtime, "pullRequests.detail", Ok(detail));
    answered(runtime, "pullRequests.activity", Ok(talk_activity()));
    answered(runtime, "pullRequests.stack", Ok(stack));
}

/// The button of the card, and the question's yes once it takes one.
fn confirm(runtime: &mut Runtime<App>, button: &str) {
    reach(runtime, button);
    wait_out_a_double_click(runtime);
    press(runtime, "stack-confirm");
}

fn sent(runtime: &Runtime<App>) -> Vec<Value> {
    asked(runtime, "pullRequests.runAction")
}

fn newest(runtime: &Runtime<App>) -> (String, String) {
    let (_, title, text) = main_of(runtime)
        .notices_said()
        .into_iter()
        .next()
        .expect("a notice");
    (title, text.unwrap_or_default())
}

fn refusal(tag: &str, text: &str) -> Refusal {
    Refusal {
        tag: tag.to_owned(),
        text: text.to_owned(),
    }
}

fn dimmed(runtime: &Runtime<App>, key: &str) -> bool {
    let mut found = runtime.elements().into_iter();
    let one = found.find(|one| one.key.as_deref() == Some(key));
    one.unwrap_or_else(|| panic!("no {key}")).disabled
}

fn wanted(action: &str, number: u64, heads: &[(u64, &str)]) -> Value {
    let heads: Vec<Value> = { heads.iter() }
        .map(|(number, head)| json!({"number": number, "headSha": head}))
        .collect();
    let mut wanted = json!({"projectId": "p1", "host": "github.com",
        "repository": "Harbour/Lighthouse", "number": number, "stackNumber": 9,
        "expectedStackHeads": heads, "action": action});
    if action == "update-branch" {
        wanted["updateMethod"] = "rebase".into();
    } else {
        wanted["expectedHeadSha"] = "4f1c2ab".into();
        wanted["mergeMethod"] = "merge".into();
    }
    wanted
}

const BELOW: (u64, &str) = (43, "1a2b3c4");
const HERE: (u64, &str) = (44, "4f1c2ab");

/// The stack with the layer below at another commit, or a draft.
fn changed(key: &str, value: Value) -> Value {
    let mut stack = stack();
    stack["layers"][0][key] = value;
    stack
}

fn merged(upto: usize) -> Value {
    let mut stack = stack();
    for at in 0..upto {
        stack["layers"][at]["state"] = "merged".into();
    }
    stack
}

#[test]
fn a_stack_is_merged_after_a_question_that_names_every_layer() {
    let mut runtime = scene();
    assert!(says(&runtime, "#43 Read the lamp's state from disk, Open"));
    assert!(says(&runtime, "3 pull requests"));
    reach(&mut runtime, "pull-stack-merge");
    wait_out_a_double_click(&mut runtime);
    press(&mut runtime, "stack-cancel");
    // The second press of a double click on the button that opened it answers nothing.
    runtime.click("pull-stack-merge");
    runtime.frame(FRAME);
    runtime.click("stack-confirm");
    runtime.click("stack-cancel");
    settle(&mut runtime);
    assert!(runtime.find("stack-question").is_some());
    for words in [
        "Merge 2 pull requests?",
        "Merge #44 and its unmerged layers below into main using merge.",
        "#43 Read the lamp's state from disk",
        "#44 Keep the lamp lit across restarts",
        "at 1a2b3c4",
        "Not merged, above #44: #45 Show since when it is lit.",
    ] {
        assert!(says(&runtime, words), "{words}");
    }
    // Return says no.
    wait_out_a_double_click(&mut runtime);
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    wait_out_a_double_click(&mut runtime);
    assert!(runtime.find("stack-question").is_none());
    assert!(sent(&runtime).is_empty());

    confirm(&mut runtime, "pull-stack-merge");
    assert!(sent(&runtime).is_empty());
    assert!(says(&runtime, "Merging stack..."));
    assert!(dimmed(&runtime, "pull-stack-merge"));
    read(&mut runtime, detail(), stack());
    assert_eq!(sent(&runtime), [wanted("merge", 44, &[BELOW, HERE])]);
    // Nothing of it goes a second time.
    reach(&mut runtime, "pull-stack-merge");
    assert!(runtime.find("stack-question").is_none());
    assert_eq!(sent(&runtime).len(), 1);

    answered(&mut runtime, "pullRequests.runAction", Ok(Value::Null));
    assert_eq!(newest(&runtime).0, "Stack merge request completed");
    read(&mut runtime, detail(), merged(1));
    assert!(says(
        &runtime,
        "#43 Read the lamp's state from disk: merged"
    ));
    assert!(says(
        &runtime,
        "#44 Keep the lamp lit across restarts: not merged yet"
    ));
    reach(&mut runtime, "pull-stack-dismiss");
    assert!(runtime.find("pull-stack-report").is_none());
}

#[test]
fn a_stack_that_changes_between_the_question_and_the_yes_is_asked_about_again() {
    let moved = changed("headSha", "7777777".into());
    // Read again after the yes.
    let mut runtime = scene();
    confirm(&mut runtime, "pull-stack-merge");
    read(&mut runtime, detail(), moved.clone());
    assert!(sent(&runtime).is_empty());
    assert!(says(&runtime, "The stack changed while you were asked."));
    assert!(says(&runtime, "at 7777777"));
    // The page's own read of it is answered, and then the new question.
    read(&mut runtime, detail(), moved.clone());
    wait_out_a_double_click(&mut runtime);
    press(&mut runtime, "stack-confirm");
    read(&mut runtime, detail(), moved.clone());
    let heads = [(43, "7777777"), HERE];
    assert_eq!(sent(&runtime), [wanted("merge", 44, &heads)]);

    // Read again while the question is up.
    let mut runtime = scene();
    reach(&mut runtime, "pull-stack-merge");
    runtime.state.main_mut().expect("main").refresh_pull();
    read(&mut runtime, detail(), moved);
    wait_out_a_double_click(&mut runtime);
    press(&mut runtime, "stack-confirm");
    assert!(says(&runtime, "The stack changed while you were asked."));
    assert!(sent(&runtime).is_empty());
}

#[test]
fn nothing_is_sent_where_what_was_read_after_the_yes_is_not_what_was_asked_about() {
    let mut pushed = detail();
    pushed["headSha"] = "9999999".into();
    let mut conflicting = detail();
    conflicting["mergeability"] = "conflicting".into();
    let mut queued = detail();
    queued["mergeQueue"] = json!({"state": "queued", "position": 1});
    for (detail_then, stack_then) in [
        (pushed, stack()),
        (conflicting, stack()),
        (queued, stack()),
        (detail(), changed("isDraft", true.into())),
        (detail(), changed("state", "closed".into())),
        (detail(), changed("headSha", Value::Null)),
        (detail(), Value::Null),
    ] {
        let mut runtime = scene();
        confirm(&mut runtime, "pull-stack-merge");
        read(&mut runtime, detail_then.clone(), stack_then.clone());
        assert!(sent(&runtime).is_empty(), "{detail_then} {stack_then}");
        assert_eq!(newest(&runtime).0, "Could not merge the stack");
        assert!(newest(&runtime).1.contains("Nothing was sent."));
        assert!(runtime.find("stack-question").is_none());
    }
    // Neither when the server is not there to be asked.
    let mut runtime = scene();
    confirm(&mut runtime, "pull-stack-merge");
    let offline = refusal(NOT_REACHED, NOT_CONNECTED);
    answered(&mut runtime, "pullRequests.invalidate", Err(offline));
    assert!(sent(&runtime).is_empty());
    assert!(newest(&runtime).1.contains("Nothing was sent."));
}

#[test]
fn a_lost_answer_is_said_to_be_unknown_and_nothing_is_asked_again_by_itself() {
    for (answer, title) in [
        (
            refusal(NOT_REACHED, "The connection was lost."),
            "No answer came; it may have been done",
        ),
        (
            refusal(
                "PullRequestOperationError",
                "The merge may still be running on GitHub. Check its status there before \
                 submitting another request.",
            ),
            "It may still be done",
        ),
    ] {
        let mut runtime = scene();
        confirm(&mut runtime, "pull-stack-merge");
        read(&mut runtime, detail(), stack());
        answered(&mut runtime, "pullRequests.runAction", Err(answer));
        assert_eq!(newest(&runtime).0, title);
        read(&mut runtime, detail(), merged(1));
        assert!(says(
            &runtime,
            "#43 Read the lamp's state from disk: merged"
        ));
        assert!(says(
            &runtime,
            "#44 Keep the lamp lit across restarts: unknown: it may have been merged"
        ));
        assert!(dimmed(&runtime, "pull-stack-merge"));
        assert_eq!(sent(&runtime).len(), 1);
        reach(&mut runtime, "pull-stack-dismiss");
        assert!(!dimmed(&runtime, "pull-stack-merge"));
    }
}

#[test]
fn a_refused_merge_says_so_layer_by_layer() {
    let mut runtime = scene();
    confirm(&mut runtime, "pull-stack-merge");
    read(&mut runtime, detail(), stack());
    let no =
        "GitHub refused the stack merge. Check the stack's branch rules and merge requirements.";
    let answer = refusal("PullRequestOperationError", no);
    answered(&mut runtime, "pullRequests.runAction", Err(answer));
    assert_eq!(newest(&runtime).0, "Could not merge the stack");
    assert!(
        newest(&runtime)
            .1
            .contains("GitHub refused the stack merge.")
    );
    read(&mut runtime, detail(), stack());
    assert!(says(
        &runtime,
        "#43 Read the lamp's state from disk: not merged"
    ));
    assert!(!dimmed(&runtime, "pull-stack-merge"));
}

#[test]
fn a_layer_that_is_not_ready_stops_the_merge_and_says_why() {
    for (stack_now, words) in [
        (
            changed("isDraft", true.into()),
            "Every layer being merged must be open and ready for review.",
        ),
        (
            changed("state", "closed".into()),
            "Every layer being merged must be open and ready for review.",
        ),
        (
            changed("headSha", Value::Null),
            "The host did not say the commit of every layer.",
        ),
    ] {
        let mut runtime = scene();
        runtime.state.main_mut().expect("main").refresh_pull();
        read(&mut runtime, detail(), stack_now);
        assert!(says(&runtime, words), "{words}");
        assert!(dimmed(&runtime, "pull-stack-merge"));
        reach(&mut runtime, "pull-stack-merge");
        assert!(runtime.find("stack-question").is_none());
    }
    // Commits of the page's own that nobody saw.
    let mut runtime = scene();
    let mut pushed = detail();
    pushed["headSha"] = "9999999".into();
    let mut after = stack();
    after["layers"][1]["headSha"] = "9999999".into();
    runtime.state.main_mut().expect("main").refresh_pull();
    read(&mut runtime, pushed, after);
    assert!(says(&runtime, "There are commits you have not seen"));
    assert!(dimmed(&runtime, "pull-stack-merge"));
}

#[test]
fn a_question_does_not_follow_to_another_page() {
    let mut runtime = scene();
    reach(&mut runtime, "pull-stack-merge");
    assert!(runtime.find("stack-question").is_some());
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    wait_out_a_double_click(&mut runtime);
    assert!(runtime.find("stack-question").is_none());
    assert!(sent(&runtime).is_empty());
}

const HEAD: &str = "1111111111111111111111111111111111111111";

/// A stack of #6, #7 and #8 as GitHub lists it; #6 and #7 merged once a merge was asked for.
fn listed(asked: &[(String, Value)], titled: bool) -> Value {
    let merged = asked.iter().any(|(name, _)| name.contains("/merge-async"));
    let layer = |number: u64, head: &str, title: &str| {
        let gone = merged && number < 8;
        let mut layer = json!({"number": number, "state": if gone { "merged" } else { "open" },
            "head": {"ref": format!("feature/{number}"), "sha": head}});
        if titled {
            layer["title"] = title.into();
            layer["draft"] = false.into();
        }
        layer
    };
    json!({"number": 3, "url": "https://api.github.com/repos/Acme/App/stacks/3",
    "base": {"ref": "main"}, "pull_requests": [
        layer(6, &"6".repeat(40), "Lay the ground"),
        layer(7, HEAD, "Add the thing"),
        layer(8, &"8".repeat(40), "Use the thing"),
    ]})
}

/// The recorded reads of #7, in a stack.
fn github_says(name: &str, asked: &[(String, Value)]) -> Option<Value> {
    const RECORDED: &str = include_str!("../upstream/pull_page.json");
    let recorded: Value = serde_json::from_str(RECORDED).expect("the recorded answers");
    if name.contains("/stacks?pull_request=") {
        return Some(json!([listed(asked, false)]));
    }
    if name.ends_with("/stacks/3") {
        return Some(listed(asked, true));
    }
    if name.starts_with("PUT ") && name.ends_with("/pulls/7/merge-async") {
        return Some(json!({"status": "merged", "details": {}}));
    }
    Some(match name {
        "PullRequestCore" => recorded["core"].clone(),
        "ViewerPermissions"
        | "PullRequestViewerAccess"
        | "ViewerAccess"
        | "PullRequestBaseMergeRules" => recorded["access"].clone(),
        _ => return None,
    })
}

#[test]
fn a_whole_stack_is_merged_on_the_real_server_with_the_commits_that_were_named() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    std::fs::create_dir_all(home.path().join("project")).expect("a folder");
    let github = scripted_gh(&home, github_says);
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(
        &mut runtime,
        "opening the thread",
        |runtime| matches!(&runtime.state.screen, Screen::Main(main) if main.thread().is_some()),
    );
    runtime.update(|app, _| {
        if let Some(main) = app.main_mut() {
            main.open_surface(Surface::PullRequest {
                project: None,
                host: Some("github.com".into()),
                repository: "Acme/App".into(),
                number: 7,
            });
        }
    });
    let ready = |key: &'static str| {
        move |runtime: &Runtime<App>| {
            let mut all = runtime.elements().into_iter();
            all.any(|one| one.key.as_deref() == Some(key) && !one.disabled && !one.exiting)
        }
    };
    until(&mut runtime, "the stack", ready("pull-stack-merge"));
    assert!(says(&runtime, "#6 Lay the ground, Open"));
    reach(&mut runtime, "pull-stack-merge");
    until(&mut runtime, "the question", ready("stack-confirm"));
    assert!(says(&runtime, "Merge 2 pull requests?"));
    assert!(says(&runtime, "Not merged, above #7: #8 Use the thing."));
    // The server's own default method.
    assert!(says(&runtime, "into main using squash."));
    wait_out_a_double_click(&mut runtime);
    runtime.click("stack-confirm");
    until(&mut runtime, "what became of it", |runtime| {
        says(runtime, "#6 Lay the ground: merged") && says(runtime, "#7 Add the thing: merged")
    });
    let sent = github
        .sent("PUT /repos/Acme/App/pulls/7/merge-async")
        .expect("merged on the host");
    assert_eq!(
        sent,
        json!({"merge_method": "squash", "merge_action": "default", "sha": HEAD})
    );

    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn a_stack_is_armed_after_its_question_and_taken_back_by_its_number() {
    let mut runtime = scene();
    reach(&mut runtime, "pull-stack-arm");
    for words in [
        "Auto-merge 2 pull requests?",
        "into main using merge once every one of them meets the requirements on GitHub.",
        "This may happen immediately.",
        "#43 Read the lamp's state from disk",
    ] {
        assert!(says(&runtime, words), "{words}");
    }
    wait_out_a_double_click(&mut runtime);
    press(&mut runtime, "stack-confirm");
    read(&mut runtime, detail(), stack());
    assert_eq!(
        sent(&runtime),
        [wanted("enable-auto-merge", 44, &[BELOW, HERE])]
    );
    answered(&mut runtime, "pullRequests.runAction", Ok(Value::Null));
    assert_eq!(newest(&runtime).0, "Stack auto-merge enabled");
    let mut armed = detail();
    armed["autoMergeEnabled"] = true.into();
    read(&mut runtime, armed, stack());
    assert!(says(
        &runtime,
        "#43 Read the lamp's state from disk: set to merge once ready"
    ));
    assert!(runtime.find("pull-stack-merge").is_none());
    assert!(runtime.find("pull-stack-arm").is_none());
    reach(&mut runtime, "pull-stack-disarm");
    let off = json!({"projectId": "p1", "host": "github.com",
        "repository": "Harbour/Lighthouse", "number": 44, "stackNumber": 9,
        "action": "disable-auto-merge"});
    assert_eq!(sent(&runtime).last(), Some(&off));
}
