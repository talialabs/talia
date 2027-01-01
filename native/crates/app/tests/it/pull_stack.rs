//! Merging, arming and rebasing a whole stack from the page of one of its pull requests.

use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};

use rune::{Env, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::right::Surface;
use talia_native::app::{App, Screen};
use talia_native::issues_scenes;
use talia_native::pull_review_scenes::talk_activity;
use talia_native::pull_stack_scenes::{detail, stack};
use talia_native::scenes::NOW;
use talia_native::{SIZE, host_with};
use talia_native_client::connection::State;
use talia_native_client::{NOT_CONNECTED, NOT_REACHED, Refusal, Store};
use talia_native_testing::{Home, Server};

use crate::issues::{GitHub, Says, scripted_gh};
use crate::pull_review::typed;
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
    // The visible part begins at 148, and a button's middle is 12 under its top.
    if !(160.0..750.0).contains(&found.1) {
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
fn a_quick_second_press_merges_no_stack() {
    let mut runtime = scene();
    reach(&mut runtime, "pull-stack-merge");
    wait_out_a_double_click(&mut runtime);
    press(&mut runtime, "stack-cancel");
    wait_out_a_double_click(&mut runtime);
    // Asked anew. The first press comes before the question takes an answer, the second right
    // after: by then the question would take it, but it is the same place and the same hand.
    runtime.click("pull-stack-merge");
    runtime.frame(FRAME);
    for pause in [0.1, 0.45] {
        crate::double_press::wait(&mut runtime, pause);
        runtime.click("stack-confirm");
    }
    settle(&mut runtime);
    assert!(runtime.find("stack-question").is_some());
    assert!(sent(&runtime).is_empty());
    wait_out_a_double_click(&mut runtime);
    press(&mut runtime, "stack-confirm");
    assert!(runtime.find("stack-question").is_none());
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
    // It came by itself, so a key that was on its way does not send it away unread.
    for key in [Key::Enter, Key::Escape] {
        runtime.key(KeyEvent::from(key));
        runtime.frame(FRAME);
        assert!(says(&runtime, "The stack changed while you were asked."));
    }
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
fn while_it_is_not_known_how_a_merge_ended_no_page_of_the_stack_offers_another() {
    let mut runtime = in_a_tab();
    confirm(&mut runtime, "pull-stack-merge");
    read(&mut runtime, detail(), stack());
    let lost = refusal(NOT_REACHED, "The connection was lost.");
    answered(&mut runtime, "pullRequests.runAction", Err(lost));
    read(&mut runtime, detail(), stack());
    // The layer above, opened in the same card, and then the same one through another project.
    for other_project in [false, true] {
        if other_project {
            open_tab(&mut runtime, "p2");
            read(&mut runtime, detail(), stack());
            let read_for = asked(&runtime, "pullRequests.detail");
            assert_eq!(read_for.last().expect("a read")["projectId"], "p2");
        } else {
            go_above(&mut runtime);
        }
        assert!(says(&runtime, "Last stack merge"));
        assert!(says(
            &runtime,
            "#43 Read the lamp's state from disk: unknown: it may have been merged"
        ));
        assert!(says(
            &runtime,
            "A stack action that covers this pull request"
        ));
        assert!(dimmed(&runtime, "pull-stack-merge"));
        assert!(dimmed(&runtime, "pull-do:close"));
        reach(&mut runtime, "pull-stack-merge");
        assert!(runtime.find("stack-question").is_none());
        assert_eq!(sent(&runtime).len(), 1);
    }
    reach(&mut runtime, "pull-stack-dismiss");
    assert!(!dimmed(&runtime, "pull-stack-merge"));
    assert!(!dimmed(&runtime, "pull-do:close"));
}

#[test]
fn a_refused_merge_whose_stack_is_not_read_again_is_not_said_to_be_left_alone() {
    let line = "#43 Read the lamp's state from disk: unknown: it may have been merged";
    for detail_fails in [true, false] {
        let mut runtime = scene();
        confirm(&mut runtime, "pull-stack-merge");
        read(&mut runtime, detail(), stack());
        let no = refusal(
            "PullRequestOperationError",
            "GitHub refused the stack merge.",
        );
        answered(&mut runtime, "pullRequests.runAction", Err(no));
        assert!(says(&runtime, &format!("{line} (reading the stack again)")));
        let lost = Err(refusal(NOT_REACHED, "The connection was lost."));
        answered(&mut runtime, "pullRequests.invalidate", Ok(Value::Null));
        if detail_fails {
            answered(&mut runtime, "pullRequests.detail", lost);
        } else {
            answered(&mut runtime, "pullRequests.detail", Ok(detail()));
            answered(&mut runtime, "pullRequests.stack", lost);
        }
        assert!(says(
            &runtime,
            &format!("{line} (the stack could not be read again)")
        ));
    }
}

/// The page of #44 in a tab of the thread, where a press on a layer opens that one.
fn in_a_tab() -> Runtime<App> {
    let runtime = scene_timed("pull-stack-tab", || NOW);
    assert!(says(
        &runtime,
        "#44 Keep the lamp lit across restarts, Open, this one"
    ));
    runtime
}

fn open_tab(runtime: &mut Runtime<App>, project: &str) {
    let surface = Surface::PullRequest {
        project: Some(project.to_owned()),
        host: Some("github.com".into()),
        repository: "Harbour/Lighthouse".into(),
        number: 44,
    };
    runtime.update(move |app, _| {
        app.main_mut().expect("main").open_surface(surface);
    });
    settle(runtime);
}

/// Presses the layer above and answers its page, which is then the one shown.
fn go_above(runtime: &mut Runtime<App>) {
    reach(runtime, "pull-stack-layer:45");
    read(runtime, above(), stack());
    assert!(says(
        runtime,
        "#45 Show since when it is lit, Open, this one"
    ));
}

/// The page of the layer above, as the host answers for it.
fn above() -> Value {
    let mut above = detail();
    above["number"] = 45.into();
    above["headSha"] = "9d8e7f6".into();
    above
}

#[test]
fn close_with_comment_does_not_get_past_a_stack_merge() {
    static CLOCK: AtomicI64 = AtomicI64::new(0);
    let mut runtime = scene_timed("pull-stack-tab", || NOW + CLOCK.load(Ordering::SeqCst));
    let twice = |runtime: &mut Runtime<App>| {
        reach(runtime, "pull-comment-close");
        CLOCK.fetch_add(800, Ordering::SeqCst);
        wait_out_a_double_click(runtime);
        reach(runtime, "pull-comment-close");
    };
    // The comment is on its way when the merge begins: the close after it is not sent.
    typed(&mut runtime, "pull-draft", "Superseded");
    twice(&mut runtime);
    assert_eq!(asked(&runtime, "pullRequests.comment").len(), 1);
    confirm(&mut runtime, "pull-stack-merge");
    read(&mut runtime, detail(), stack());
    answered(&mut runtime, "pullRequests.comment", Ok(Value::Null));
    assert_eq!(sent(&runtime), [wanted("merge", 44, &[BELOW, HERE])]);
    assert!(newest(&runtime).1.contains("The comment was posted."));
    // The page is read again for the comment.
    read(&mut runtime, detail(), stack());
    // Nor is another layer closed with one meanwhile.
    go_above(&mut runtime);
    typed(&mut runtime, "pull-draft", "Superseded");
    assert!(dimmed(&runtime, "pull-comment-close"));
    twice(&mut runtime);
    assert_eq!(asked(&runtime, "pullRequests.comment").len(), 1);
    assert_eq!(sent(&runtime).len(), 1);
}

#[test]
fn a_layer_on_screen_while_the_stack_s_merge_ends_is_read_again_and_stays() {
    let mut runtime = in_a_tab();
    confirm(&mut runtime, "pull-stack-merge");
    read(&mut runtime, detail(), stack());
    go_above(&mut runtime);
    let reads = asked(&runtime, "pullRequests.invalidate").len();
    answered(&mut runtime, "pullRequests.runAction", Ok(Value::Null));
    assert!(!says(&runtime, "Loading pull request"));
    assert!(says(
        &runtime,
        "#45 Show since when it is lit, Open, this one"
    ));
    assert!(says(&runtime, "Last stack merge"));
    // Both the page it was sent from and the one on screen are read from the host.
    assert_eq!(asked(&runtime, "pullRequests.invalidate").len(), reads + 2);
}

#[test]
fn a_conflicting_pull_request_says_why_its_stack_is_not_merged() {
    let mut runtime = scene();
    let mut conflicting = detail();
    conflicting["mergeability"] = "conflicting".into();
    runtime.state.main_mut().expect("main").refresh_pull();
    read(&mut runtime, conflicting, stack());
    assert!(says(
        &runtime,
        "Resolve the conflicts with main before merging."
    ));
    assert!(runtime.find("pull-stack-merge").is_none());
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

/// A stack of #5, #6 and #7, the last at `head`, as the reads of it answer.
fn of_three(name: &str, asked: &[(String, Value)], head: &str) -> Option<Value> {
    let titled = name.ends_with("/stacks/3");
    let layer = |number: u64, sha: &str, title: &str| {
        let mut layer = json!({"number": number, "state": "open",
            "head": {"ref": format!("feature/{number}"), "sha": sha}});
        if titled {
            layer["title"] = title.into();
            layer["draft"] = false.into();
        }
        layer
    };
    let stack = json!({"number": 3, "url": "https://api.github.com/repos/Acme/App/stacks/3",
    "base": {"ref": "main"}, "pull_requests": [
        layer(5, &"5".repeat(40), "Dig"),
        layer(6, &"6".repeat(40), "Lay the ground"),
        layer(7, head, "Add the thing"),
    ]});
    if titled {
        return Some(stack);
    }
    if name.contains("/stacks?pull_request=") {
        return Some(json!([stack]));
    }
    let mut answer = github_says(name, asked)?;
    if name == "PullRequestCore" {
        answer["data"]["repository"]["pullRequest"]["headRefOid"] = head.into();
    }
    Some(answer)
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

/// The app beside the page of #7 on a real server, whose `gh` is a script, with its stack read.
fn on_the_real_server(says: Says, run: impl FnOnce(&mut Runtime<App>, &GitHub)) {
    on_the_real_server_again(says, |runtime, github, _, _| run(runtime, github));
}

/// The same, with a way to another pairing link of that server, and to the app started again on
/// what the first one kept.
fn on_the_real_server_again(
    says: Says,
    run: impl FnOnce(&mut Runtime<App>, &GitHub, &dyn Fn() -> String, &dyn Fn() -> Runtime<App>),
) {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    std::fs::create_dir_all(home.path().join("project")).expect("a folder");
    let github = scripted_gh(&home, says);
    let (server, session, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, session, link)
    });
    let start = || {
        let store = Store::in_home(&home.path().join("home"));
        host_with(store, now).headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0))
    };
    let mut runtime = start();
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    open_seven(&mut runtime);
    until(&mut runtime, "the stack", ready("pull-stack-merge"));
    let another = || tokio.block_on(server.new_pairing_url(&session));
    run(&mut runtime, &github, &another, &start);
    drop(runtime);
    tokio.block_on(server.kill());
}

/// The page of #7 beside the thread, once that is open.
fn open_seven(runtime: &mut Runtime<App>) {
    until(
        runtime,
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
}

fn ready(key: &'static str) -> impl Fn(&Runtime<App>) -> bool {
    move |runtime| {
        let mut all = runtime.elements().into_iter();
        all.any(|one| one.key.as_deref() == Some(key) && !one.disabled && !one.exiting)
    }
}

/// The merge's question, open.
fn asks(runtime: &mut Runtime<App>) {
    reach(runtime, "pull-stack-merge");
    until(runtime, "the question", ready("stack-confirm"));
    wait_out_a_double_click(runtime);
}

#[test]
fn a_whole_stack_is_merged_on_the_real_server_with_the_commits_that_were_named() {
    on_the_real_server(github_says, |runtime, github| {
        assert!(says(runtime, "#6 Lay the ground, Open"));
        assert!(says(runtime, "Synced just now"));
        asks(runtime);
        assert!(says(runtime, "Merge 2 pull requests?"));
        assert!(says(runtime, "Not merged, above #7: #8 Use the thing."));
        // The server's own default method.
        assert!(says(runtime, "into main using squash."));
        runtime.click("stack-confirm");
        until(runtime, "what became of it", |runtime| {
            says(runtime, "#6 Lay the ground: merged") && says(runtime, "#7 Add the thing: merged")
        });
        let sent = github
            .sent("PUT /repos/Acme/App/pulls/7/merge-async")
            .expect("merged on the host");
        assert_eq!(
            sent,
            json!({"merge_method": "squash", "merge_action": "default", "sha": HEAD})
        );
    });
}

/// How often GitHub was asked to merge the three, which it refuses.
static REFUSED: AtomicUsize = AtomicUsize::new(0);

#[test]
fn a_merge_of_three_layers_the_host_refuses_is_asked_once_and_none_is_said_to_be_merged() {
    fn github(name: &str, asked: &[(String, Value)]) -> Option<Value> {
        if name.contains("/merge-async") {
            REFUSED.fetch_add(1, Ordering::SeqCst);
            return Some(json!({"status": "failed",
                "details": {"message": "#6 is not ready"}}));
        }
        of_three(name, asked, HEAD)
    }
    on_the_real_server(github, |runtime, _| {
        asks(runtime);
        assert!(says(runtime, "Merge 3 pull requests?"));
        for words in ["#5 Dig", "#6 Lay the ground", "#7 Add the thing"] {
            assert!(says(runtime, words), "{words}");
        }
        runtime.click("stack-confirm");
        until(runtime, "what became of it", |runtime| {
            says(runtime, "#5 Dig: not merged")
                && says(runtime, "#6 Lay the ground: not merged")
                && says(runtime, "#7 Add the thing: not merged")
        });
        assert_eq!(REFUSED.load(Ordering::SeqCst), 1);
    });
}

static PUSHED: AtomicBool = AtomicBool::new(false);
static MERGES: AtomicUsize = AtomicUsize::new(0);
const NEWER: &str = "2222222222222222222222222222222222222222";

#[test]
fn a_commit_pushed_to_the_third_layer_between_the_question_and_the_yes_stops_the_merge() {
    fn github(name: &str, asked: &[(String, Value)]) -> Option<Value> {
        if name.contains("/merge-async") {
            MERGES.fetch_add(1, Ordering::SeqCst);
            return Some(json!({"status": "merged", "details": {}}));
        }
        let head = if PUSHED.load(Ordering::SeqCst) {
            NEWER
        } else {
            HEAD
        };
        of_three(name, asked, head)
    }
    on_the_real_server(github, |runtime, _| {
        asks(runtime);
        PUSHED.store(true, Ordering::SeqCst);
        runtime.click("stack-confirm");
        until(runtime, "the refusal", |runtime| {
            main_of(runtime).notices_said().iter().any(|(_, _, text)| {
                text.as_deref()
                    .is_some_and(|text| text.contains("Nothing was sent."))
            })
        });
        until(runtime, "the page as it is now", |runtime| {
            says(runtime, "There are commits you have not seen")
        });
        assert_eq!(MERGES.load(Ordering::SeqCst), 0);
    });
}

static UNANSWERED: AtomicUsize = AtomicUsize::new(0);

#[test]
fn a_merge_on_its_way_through_a_new_pairing_is_unknown_and_stays_so_after_a_quit() {
    fn github(name: &str, asked: &[(String, Value)]) -> Option<Value> {
        if name.contains("/merge-async") {
            if name.starts_with("PUT ") {
                UNANSWERED.fetch_add(1, Ordering::SeqCst);
            }
            // Never done, so the server keeps asking for as long as the test runs.
            return Some(json!({"status": "pending", "details": {"uuid": "u1"}}));
        }
        of_three(name, asked, HEAD)
    }
    let line = "#5 Dig: unknown: it may have been merged";
    on_the_real_server_again(github, |runtime, _, another, start| {
        asks(runtime);
        runtime.click("stack-confirm");
        until(runtime, "the merge at the host", |_| {
            UNANSWERED.load(Ordering::SeqCst) == 1
        });

        let link = another();
        runtime.update(|app, _| app.add_machine());
        runtime.frame(FRAME);
        runtime.click("link");
        enter(runtime, &link);
        open_seven(runtime);
        until(runtime, "what is known of it", |runtime| {
            says(runtime, line)
        });
        until(runtime, "the stack", |runtime| {
            says(runtime, "#5 Dig, Open")
        });
        assert!(dimmed(runtime, "pull-stack-merge"));

        // Quit with it still not known, and started again.
        *runtime = start();
        runtime.frame(FRAME);
        open_seven(runtime);
        // A tab brought back may have been read before the server was reached.
        until(runtime, "the connection", |runtime| {
            let view = &main_of(runtime).view;
            matches!(view.connection, State::Connected { .. })
        });
        settle(runtime);
        runtime.state.main_mut().expect("main").refresh_pull();
        until(runtime, "what was kept", |runtime| says(runtime, line));
        until(runtime, "the stack", |runtime| {
            says(runtime, "#5 Dig, Open")
        });
        assert!(dimmed(runtime, "pull-stack-merge"));
        assert_eq!(UNANSWERED.load(Ordering::SeqCst), 1);
    });
}

#[test]
fn a_stack_is_rebased_from_the_bottom_after_its_question() {
    let mut runtime = scene();
    runtime.state.main_mut().expect("main").refresh_pull();
    read(&mut runtime, detail(), merged(1));
    reach(&mut runtime, "pull-stack-rebase");
    for words in [
        "Rebase 2 pull requests?",
        "Rebase the remote branches from bottom to top onto main.",
        "If a layer fails, earlier updates remain.",
        "Already merged, not rebased: #43 Read the lamp's state from disk.",
    ] {
        assert!(says(&runtime, words), "{words}");
    }
    wait_out_a_double_click(&mut runtime);
    press(&mut runtime, "stack-confirm");
    assert!(says(&runtime, "Rebasing stack..."));
    read(&mut runtime, detail(), merged(1));
    let heads = [HERE, (45, "9d8e7f6")];
    assert_eq!(sent(&runtime), [wanted("update-branch", 45, &heads)]);
    let stopped = "Stack rebase stopped at PR #45 while pushing its branch. 1 layers were \
                   rebased. Pushed: #44.";
    let answer = refusal("PullRequestOperationError", stopped);
    answered(&mut runtime, "pullRequests.runAction", Err(answer));
    assert_eq!(newest(&runtime).0, "Could not rebase the stack");
    assert!(newest(&runtime).1.contains("stopped at PR #45"));
    let mut after = merged(1);
    after["layers"][1]["headSha"] = "5555555".into();
    let mut moved = detail();
    moved["headSha"] = "5555555".into();
    read(&mut runtime, moved, after);
    assert!(says(
        &runtime,
        "#44 Keep the lamp lit across restarts: has a new head, 5555555"
    ));
    assert!(says(
        &runtime,
        "#45 Show since when it is lit: no new head seen yet"
    ));
    assert!(says(&runtime, "while pushing its branch"));
}

#[test]
fn what_a_rebase_of_one_s_own_moved_is_not_marked_as_unseen() {
    let mut runtime = scene();
    reach(&mut runtime, "pull-stack-rebase");
    wait_out_a_double_click(&mut runtime);
    press(&mut runtime, "stack-confirm");
    read(&mut runtime, detail(), stack());
    answered(&mut runtime, "pullRequests.runAction", Ok(Value::Null));
    // The host's stack still has the heads from before.
    read(&mut runtime, detail(), stack());
    assert!(says(&runtime, "no new head seen yet"));
    let mut after = stack();
    after["layers"][2]["headSha"] = "6666666".into();
    runtime.state.main_mut().expect("main").refresh_pull();
    read(&mut runtime, detail(), after);
    assert!(says(&runtime, "rebased, now at 6666666"));
    assert!(!says(&runtime, "new commits you have not seen"));
}

#[test]
fn a_rebase_whose_end_is_not_known_keeps_the_stack_out_of_reach() {
    let lost = refusal(NOT_REACHED, "The connection was lost.");
    let push = refusal(
        "PullRequestOperationError",
        "Stack rebase stopped at PR #45 while pushing. 1 layers were rebased. Whether that push \
         arrived is not known; look at its branch on GitHub. Pushed: #44.",
    );
    for (answer, title) in [
        (lost, "No answer came; it may have been done"),
        (push, "It may still be done"),
    ] {
        let mut runtime = scene();
        reach(&mut runtime, "pull-stack-rebase");
        wait_out_a_double_click(&mut runtime);
        press(&mut runtime, "stack-confirm");
        read(&mut runtime, detail(), stack());
        answered(&mut runtime, "pullRequests.runAction", Err(answer));
        assert_eq!(newest(&runtime).0, title);
        read(&mut runtime, detail(), stack());
        assert!(says(
            &runtime,
            "#45 Show since when it is lit: unknown: it may have been done"
        ));
        assert!(dimmed(&runtime, "pull-stack-rebase"));
        assert!(dimmed(&runtime, "pull-stack-merge"));
        assert_eq!(sent(&runtime).len(), 1);
    }
}

#[test]
fn a_rebase_waits_for_a_moved_layer_and_not_for_a_check() {
    // A layer moved between the question and the yes: asked again, nothing sent.
    let mut runtime = scene();
    reach(&mut runtime, "pull-stack-rebase");
    wait_out_a_double_click(&mut runtime);
    press(&mut runtime, "stack-confirm");
    read(&mut runtime, detail(), changed("headSha", "7777777".into()));
    assert!(sent(&runtime).is_empty());
    assert!(says(&runtime, "The stack changed while you were asked."));

    // A check that failed meanwhile does not stop it.
    let mut runtime = scene();
    reach(&mut runtime, "pull-stack-rebase");
    wait_out_a_double_click(&mut runtime);
    press(&mut runtime, "stack-confirm");
    let mut red = detail();
    red["checks"] = json!([{"name": "test", "status": "failure", "description": "Failed"}]);
    read(&mut runtime, red, stack());
    assert_eq!(sent(&runtime).len(), 1);
}

#[test]
fn a_stack_with_a_closed_layer_is_not_rebased() {
    let mut runtime = scene();
    let mut closed = stack();
    closed["layers"][2]["state"] = "closed".into();
    runtime.state.main_mut().expect("main").refresh_pull();
    read(&mut runtime, detail(), closed);
    assert!(dimmed(&runtime, "pull-stack-rebase"));
    assert!(!dimmed(&runtime, "pull-stack-merge"));
    reach(&mut runtime, "pull-stack-rebase");
    assert!(runtime.find("stack-question").is_none());
}

/// The three layers, with what a rebase asks about their branches.
fn may_push(name: &str, asked: &[(String, Value)]) -> Option<Value> {
    if name != "PullRequestBranchAccess" {
        return of_three(name, asked, HEAD);
    }
    let layer = json!({"defaultBranchRef": {"name": "main"}, "pullRequest":
        {"headRepository": {"nameWithOwner": "Acme/App", "viewerPermission": "WRITE"},
         "maintainerCanModify": false}});
    Some(json!({"data": {"layer0": layer, "layer1": layer, "layer2": layer}}))
}

#[test]
fn a_rebase_goes_to_the_real_server_and_its_reason_for_stopping_is_shown() {
    // The server's git may not speak `https`, so it stops before it reaches anything.
    on_the_real_server(may_push, |runtime, _| {
        reach(runtime, "pull-stack-rebase");
        until(runtime, "the question", ready("stack-confirm"));
        wait_out_a_double_click(runtime);
        assert!(says(runtime, "Rebase 3 pull requests?"));
        runtime.click("stack-confirm");
        until(runtime, "the reason", |runtime| {
            says(runtime, "Stack rebase stopped at PR #5")
                && says(runtime, "#7 Add the thing: no new head seen yet")
        });
    });
}
