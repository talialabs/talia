//! Bringing a branch up to its base and leaving the merging to the host.

use rune::{Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::pull_branch::Drawn;
use talia_native::app::{App, Main};
use talia_native::issues_scenes;
use talia_native::pull_branch_scenes::{armed, behind};
use talia_native::pull_review_scenes::talk_activity;
use talia_native::scenes::NOW;
use talia_native_client::{NOT_CONNECTED, NOT_REACHED, Refusal};

use crate::held_keys::{has_the_keyboard, tab_to};
use crate::pulls::{asked, press, says};
use crate::window::main_of;
use crate::{scene_timed, settle};

thread_local! {
    static LATER: std::cell::Cell<i64> = const { std::cell::Cell::new(0) };
}

pub(crate) fn timed(name: &str) -> Runtime<App> {
    scene_timed(name, || NOW + LATER.get())
}

pub(crate) fn pass(runtime: &mut Runtime<App>, time: i64) {
    LATER.set(LATER.get() + time);
    // For the pointer too: what comes sooner than a double click at one place is not heard.
    crate::double_press::wait(runtime, time.min(2_000) as f64 / 1_000.0);
    runtime.update(|app, tx| {
        talia_native::app::poll(app, 0.0, tx);
    });
    settle(runtime);
}

/// Opens the menu of more actions.
fn more(runtime: &mut Runtime<App>) {
    press(runtime, "pull-more-actions");
}

pub(crate) fn reach(runtime: &mut Runtime<App>, key: &str) {
    // The buttons that bring a branch up stand in the folded row about conflicts.
    if key.starts_with("pull-update:") && runtime.find(key).is_none() {
        reach(runtime, "pull-conflicts");
    }
    // What does not come next is in the menu of more actions.
    let in_menu = [
        "pull-auto",
        "pull-auto-off",
        "pull-merge",
        "pull-copy-number",
        "pull-copy-checkout",
    ];
    let in_menu = in_menu.contains(&key);
    if in_menu && runtime.find(key).is_none() {
        more(runtime);
        return press(runtime, key);
    }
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

pub(crate) fn read(runtime: &mut Runtime<App>, detail: Value) {
    answered(runtime, "pullRequests.invalidate", Ok(Value::Null));
    answered(runtime, "pullRequests.detail", Ok(detail));
    answered(runtime, "pullRequests.activity", Ok(talk_activity()));
}

/// A press, a moment, and the second press.
fn twice(runtime: &mut Runtime<App>, key: &str) {
    reach(runtime, key);
    pass(runtime, 800);
    reach(runtime, key);
}

fn newest(runtime: &Runtime<App>) -> (String, String) {
    let (_, title, text) = main_of(runtime)
        .notices_said()
        .into_iter()
        .next()
        .expect("a notice");
    (title, text.unwrap_or_default())
}

pub(crate) fn sent(runtime: &Runtime<App>) -> Vec<Value> {
    asked(runtime, "pullRequests.runAction")
}

/// How often the pull request was asked of the host again; the list is asked too.
fn rereads(runtime: &Runtime<App>) -> usize {
    let asked = asked(runtime, "pullRequests.invalidate");
    { asked.iter() }
        .filter(|one| one.get("reference").is_some())
        .count()
}

fn refusal(tag: &str, text: &str) -> Refusal {
    Refusal {
        tag: tag.to_owned(),
        text: text.to_owned(),
    }
}

pub(crate) fn reference(action: &str) -> Value {
    json!({"projectId": "p1", "host": "github.com", "repository": "Harbour/Lighthouse",
        "number": 44, "action": action})
}

#[test]
fn the_page_says_how_far_behind_it_is_and_updates_once() {
    let mut runtime = timed("pull-branch");
    assert!(says(&runtime, "3 commits behind"));
    reach(&mut runtime, "pull-update:rebase");
    assert!(says(
        &runtime,
        "This rewrites branch history and may restart checks."
    ));
    // A quick second press rewrites nothing.
    pass(&mut runtime, 450);
    reach(&mut runtime, "pull-update:rebase");
    assert!(sent(&runtime).is_empty());
    pass(&mut runtime, 800);
    reach(&mut runtime, "pull-update:rebase");
    reach(&mut runtime, "pull-update:rebase");
    reach(&mut runtime, "pull-update:merge");
    let mut wanted = reference("update-branch");
    wanted["updateMethod"] = "rebase".into();
    assert_eq!(sent(&runtime), [wanted]);
    let reads = rereads(&runtime);
    answered(&mut runtime, "pullRequests.runAction", Ok(Value::Null));
    assert_eq!(newest(&runtime).0, "Branch updated with the base branch");
    assert_eq!(rereads(&runtime), reads + 1);
}

#[test]
fn a_refused_rebase_says_what_may_still_work_and_a_lost_one_says_it_may_have_been_done() {
    for (answer, title, words) in [
        (
            refusal("PullRequestOperationError", ""),
            "Could not update this branch",
            "updating with a merge commit may still work",
        ),
        (
            refusal(NOT_REACHED, "The connection broke."),
            "No answer came; it may have been done",
            "look at it",
        ),
        (
            refusal("PullRequestOperationError", "GitHub returned HTTP 502."),
            "No answer came; it may have been done",
            "look at it",
        ),
        (
            refusal(NOT_REACHED, NOT_CONNECTED),
            "Could not update this branch",
            "Nothing was sent.",
        ),
    ] {
        let mut runtime = timed("pull-branch");
        twice(&mut runtime, "pull-update:rebase");
        let reads = rereads(&runtime);
        answered(&mut runtime, "pullRequests.runAction", Err(answer));
        let (said, text) = newest(&runtime);
        assert_eq!(said, title);
        assert!(text.contains(words), "{text}");
        assert_eq!(rereads(&runtime), reads + 1);
    }
}

#[test]
fn auto_merge_takes_a_second_press_and_names_the_head() {
    let mut runtime = timed("pull-branch");
    assert!(runtime.find("pull-merge").is_none());
    reach(&mut runtime, "pull-auto");
    assert!(says(&runtime, "Confirm auto-merge?"));
    // A quick second press.
    pass(&mut runtime, 450);
    reach(&mut runtime, "pull-auto");
    assert!(sent(&runtime).is_empty());
    assert!(says(
        &runtime,
        "This may merge it immediately. 1 of 1 checks running."
    ));
    pass(&mut runtime, 800);
    reach(&mut runtime, "pull-auto");
    // Read again first, as a merge is.
    assert!(sent(&runtime).is_empty());
    assert!(!says(&runtime, "Merging..."));
    read(&mut runtime, behind());
    let mut wanted = reference("enable-auto-merge");
    wanted["mergeMethod"] = "merge".into();
    wanted["expectedHeadSha"] = behind()["headSha"].clone();
    assert_eq!(sent(&runtime), [wanted]);
    assert!(says(&runtime, "Enabling..."));
    reach(&mut runtime, "pull-auto");
    assert_eq!(sent(&runtime).len(), 1);
}

#[test]
fn after_auto_merge_the_page_says_what_became_of_it() {
    let mut merged = behind();
    merged["state"] = "merged".into();
    let mut queued = armed();
    queued["mergeQueue"] = json!({"state": "queued", "position": 1});
    for (after, words) in [
        (merged, "Pull request #44 was merged"),
        (queued, "Pull request #44 is in the merge queue"),
        (armed(), "Auto-merge enabled"),
        (behind(), "auto-merge is not on"),
    ] {
        let mut runtime = timed("pull-branch");
        twice(&mut runtime, "pull-auto");
        read(&mut runtime, behind());
        answered(&mut runtime, "pullRequests.runAction", Ok(Value::Null));
        read(&mut runtime, after);
        let said = newest(&runtime).0;
        assert!(said.contains(words), "{said}");
    }
}

#[test]
fn what_changed_since_the_question_is_not_sent() {
    let mut moved = behind();
    moved["baseBranch"] = "release".into();
    let mut failed = behind();
    failed["checks"] = json!([{"name": "test", "status": "failure"}]);
    let mut switched = armed();
    switched["autoMergeMethod"] = "merge".into();
    for now in [moved, failed, switched] {
        let mut runtime = timed("pull-branch");
        twice(&mut runtime, "pull-auto");
        read(&mut runtime, now);
        assert!(sent(&runtime).is_empty());
        let said = newest(&runtime).0;
        assert!(said.contains("has changed"), "{said}");
        assert!(!says(&runtime, "Enabling..."));
    }
}

#[test]
fn the_question_ends_by_itself_and_with_an_answer() {
    let mut runtime = timed("pull-branch");
    reach(&mut runtime, "pull-auto");
    pass(&mut runtime, 9_000);
    assert!(!says(&runtime, "Confirm auto-merge?"));
    reach(&mut runtime, "pull-auto");
    assert!(sent(&runtime).is_empty());

    // Asked while the pull request is read: the answer takes the question away.
    runtime.state.main_mut().expect("main").refresh_pull();
    settle(&mut runtime);
    pass(&mut runtime, 9_000);
    reach(&mut runtime, "pull-auto");
    assert!(says(&runtime, "Confirm auto-merge?"));
    read(&mut runtime, behind());
    assert!(!says(&runtime, "Confirm auto-merge?"));
}

#[test]
fn a_head_that_was_not_seen_is_not_merged() {
    let mut runtime = timed("pull-branch");
    let mut pushed = behind();
    pushed["headSha"] = "9999999".into();
    runtime.state.main_mut().expect("main").refresh_pull();
    read(&mut runtime, pushed.clone());
    twice(&mut runtime, "pull-auto");
    read(&mut runtime, pushed);
    assert!(sent(&runtime).is_empty());
    assert!(newest(&runtime).0.contains("has changed"));
}

/// Reads `detail` again, of a pull request the host may have in a stack, and the answer.
fn stacked(runtime: &mut Runtime<App>, mut detail: Value, in_one: bool) {
    detail["capabilities"]["stacks"] = true.into();
    detail["capabilities"]["stackActions"] = true.into();
    runtime.state.main_mut().expect("main").refresh_pull();
    read(runtime, detail);
    let stack = if in_one {
        json!({"number": 7})
    } else {
        Value::Null
    };
    answered(runtime, "pullRequests.stack", Ok(stack));
}

#[test]
fn in_a_stack_switching_off_names_the_stack() {
    let mut runtime = timed("pull-armed");
    stacked(&mut runtime, armed(), true);
    reach(&mut runtime, "pull-auto-off");
    let mut wanted = reference("disable-auto-merge");
    wanted["stackNumber"] = 7.into();
    assert_eq!(sent(&runtime), [wanted]);
    // What became of it is said from the read.
    answered(&mut runtime, "pullRequests.runAction", Ok(Value::Null));
    let mut off = armed();
    off["autoMergeEnabled"] = false.into();
    read(&mut runtime, off);
    assert_eq!(newest(&runtime).0, "Auto-merge disabled");

    // In the queue there is nothing to press.
    let mut runtime = timed("pull-armed");
    let mut queued = armed();
    queued["mergeQueue"] = json!({"state": "queued", "position": 2});
    stacked(&mut runtime, queued, true);
    assert!(says(&runtime, "take it out in the browser"));
    more(&mut runtime);
    assert!(runtime.find("pull-auto-off").is_none());

    // Who may not take it back is told why there is no button.
    let mut runtime = timed("pull-armed");
    let mut held = armed();
    held["viewerPermissions"]["actions"] = json!(["merge"]);
    stacked(&mut runtime, held, true);
    assert!(says(&runtime, "You need write access on this repository"));
    more(&mut runtime);
    assert!(runtime.find("pull-auto-off").is_none());
}

#[test]
fn while_the_stack_is_not_known_nothing_is_switched_off() {
    let mut runtime = timed("pull-armed");
    let mut detail = armed();
    detail["capabilities"]["stacks"] = true.into();
    detail["capabilities"]["stackActions"] = true.into();
    runtime.state.main_mut().expect("main").refresh_pull();
    read(&mut runtime, detail);
    assert!(says(&runtime, "Checking stack membership"));
    reach(&mut runtime, "pull-auto-off");
    answered(
        &mut runtime,
        "pullRequests.stack",
        Err(refusal("PullRequestOperationError", "No.")),
    );
    assert!(says(&runtime, "Couldn't check stack membership"));
    reach(&mut runtime, "pull-auto-off");
    assert!(sent(&runtime).is_empty());
}

#[test]
fn a_layer_of_a_stack_is_not_armed_and_its_rebase_says_what_stays() {
    let mut runtime = timed("pull-branch");
    stacked(&mut runtime, behind(), true);
    more(&mut runtime);
    assert!(runtime.find("pull-auto").is_none());
    more(&mut runtime);
    reach(&mut runtime, "pull-update:rebase");
    assert!(says(
        &runtime,
        "The layers above it stay on the old commits."
    ));
}

#[test]
fn a_press_drawn_for_another_page_or_while_something_runs_does_nothing() {
    let mut runtime = timed("pull-branch");
    let drawn = Drawn {
        page: "p1:github.com/harbour/lighthouse#1".to_owned(),
        head: behind()["headSha"].as_str().map(str::to_owned),
    };
    let main = runtime.state.main_mut().expect("main");
    main.update_pull_branch(&drawn, "merge", NOW);
    main.enable_pull_auto_merge(&drawn, NOW);
    main.enable_pull_auto_merge(&drawn, NOW + 500);
    settle(&mut runtime);
    assert!(sent(&runtime).is_empty());
    assert!(!says(&runtime, "Confirm auto-merge?"));

    reach(&mut runtime, "pull-update:merge");
    twice(&mut runtime, "pull-merge");
    assert_eq!(sent(&runtime).len(), 1);
}

#[test]
fn a_method_the_host_is_newly_set_to_wins_over_a_chosen_one() {
    let mut runtime = timed("pull-branch");
    let main = runtime.state.main_mut().expect("main");
    main.choose_merge_method("merge");
    assert_eq!(main.merge_method().as_deref(), Some("merge"));
    main.refresh_pull();
    read(&mut runtime, armed());
    assert_eq!(main_of(&runtime).merge_method().as_deref(), Some("squash"));
}

#[test]
fn with_one_way_of_merging_the_buttons_name_it() {
    let mut runtime = timed("pull-branch");
    let mut one = behind();
    one["mergeCapabilities"] = json!({"merge": false, "squash": true, "rebase": false});
    runtime.state.main_mut().expect("main").refresh_pull();
    read(&mut runtime, one);
    assert!(says(&runtime, "Auto-merge: Squash and merge"));
    more(&mut runtime);
    assert!(says(&runtime, "Merge now"));
}

#[test]
fn what_is_on_is_switched_off_with_one_press() {
    let mut runtime = timed("pull-armed");
    assert!(says(&runtime, "Auto-merge (squash and merge)"));
    assert!(runtime.find("pull-auto").is_none());
    reach(&mut runtime, "pull-auto-off");
    assert_eq!(sent(&runtime), [reference("disable-auto-merge")]);
    answered(&mut runtime, "pullRequests.runAction", Ok(Value::Null));
    let mut off = armed();
    off["autoMergeEnabled"] = false.into();
    read(&mut runtime, off);
    assert_eq!(newest(&runtime).0, "Auto-merge disabled");
    assert!(runtime.find("pull-auto").is_some());
    assert!(runtime.find("pull-auto-off").is_none());
}

#[test]
fn without_the_right_to_write_nothing_is_offered() {
    let mut runtime = timed("pull-branch");
    let main = runtime.state.main_mut().expect("main");
    main.note_pull_session(&json!({"authenticated": true, "permissions": []}));
    settle(&mut runtime);
    assert!(says(&runtime, "3 commits behind"));
    assert!(runtime.find("pull-update:merge").is_none());
    more(&mut runtime);
    assert!(runtime.find("pull-auto").is_none());
    assert!(runtime.find("pull-merge").is_none());
}

#[test]
fn a_key_pressed_right_after_the_question_does_not_answer_it() {
    let mut runtime = timed("pull-branch");
    tab_to(&mut runtime, "pull-do:close");
    let space = |runtime: &mut Runtime<App>| {
        runtime.key(KeyEvent::from(Key::Text(" ".into())));
        runtime.key_up(KeyEvent::from(Key::Text(" ".into())));
        settle(runtime);
    };
    space(&mut runtime);
    assert!(says(&runtime, "Confirm close?"));
    pass(&mut runtime, 200);
    space(&mut runtime);
    assert!(sent(&runtime).is_empty());
    assert!(has_the_keyboard(&runtime, "pull-do:close"));
    pass(&mut runtime, 800);
    space(&mut runtime);
    assert_eq!(sent(&runtime), [reference("close")]);
}

#[test]
fn what_cannot_be_taken_back_asks_twice() {
    let mut runtime = timed("pull-branch");
    reach(&mut runtime, "pull-do:close");
    assert!(says(&runtime, "Confirm close?"));
    // A quick second press closes nothing.
    pass(&mut runtime, 450);
    reach(&mut runtime, "pull-do:close");
    assert!(sent(&runtime).is_empty());
    pass(&mut runtime, 800);
    reach(&mut runtime, "pull-do:close");
    assert_eq!(sent(&runtime), [reference("close")]);
    answered(&mut runtime, "pullRequests.runAction", Ok(Value::Null));
    assert_eq!(newest(&runtime).0, "Pull request closed");

    // A merged one: its branch goes on a second press, under a sentence that names it.
    let mut merged = behind();
    merged["state"] = "merged".into();
    for who in ["capabilities", "viewerPermissions"] {
        merged[who]["actions"] = json!(["revert", "delete-branch"]);
    }
    merged["capabilities"]["deleteBranch"] = true.into();
    runtime.state.main_mut().expect("main").refresh_pull();
    read(&mut runtime, merged);
    reach(&mut runtime, "pull-do:delete-branch");
    assert!(says(
        &runtime,
        "This deletes work/44 from Harbour/Lighthouse."
    ));
    pass(&mut runtime, 450);
    reach(&mut runtime, "pull-do:delete-branch");
    assert_eq!(sent(&runtime), [reference("close")]);
    pass(&mut runtime, 800);
    reach(&mut runtime, "pull-do:delete-branch");
    assert_eq!(sent(&runtime).last(), Some(&reference("delete-branch")));
    answered(&mut runtime, "pullRequests.runAction", Ok(Value::Null));

    runtime.state.main_mut().expect("main").refresh_pull();
    let mut merged = behind();
    merged["state"] = "merged".into();
    for who in ["capabilities", "viewerPermissions"] {
        merged[who]["actions"] = json!(["revert"]);
    }
    read(&mut runtime, merged);
    reach(&mut runtime, "pull-do:revert");
    pass(&mut runtime, 450);
    reach(&mut runtime, "pull-do:revert");
    assert_eq!(sent(&runtime).last(), Some(&reference("delete-branch")));
    pass(&mut runtime, 800);
    reach(&mut runtime, "pull-do:revert");
    assert_eq!(sent(&runtime).last(), Some(&reference("revert")));
}

#[test]
fn a_revert_is_pressed_once_unless_the_host_refused_it() {
    let mut merged = behind();
    merged["state"] = "merged".into();
    for who in ["capabilities", "viewerPermissions"] {
        merged[who]["actions"] = json!(["revert"]);
    }
    for (answer, sends) in [
        (refusal("PullRequestOperationError", "Conflicts."), 2),
        (refusal(NOT_REACHED, "The connection broke."), 1),
    ] {
        let lost = sends == 1;
        let mut runtime = timed("pull-branch");
        runtime.state.main_mut().expect("main").refresh_pull();
        read(&mut runtime, merged.clone());
        pass(&mut runtime, 800);
        twice(&mut runtime, "pull-do:revert");
        answered(&mut runtime, "pullRequests.runAction", Err(answer));
        if lost {
            let (title, text) = newest(&runtime);
            assert_eq!(title, "No answer came; it may have been done");
            assert_eq!(
                text,
                "#44: the browser shows whether its pull request was opened."
            );
        }
        read(&mut runtime, merged.clone());
        pass(&mut runtime, 800);
        twice(&mut runtime, "pull-do:revert");
        assert_eq!(sent(&runtime).len(), sends);
    }
}

#[test]
fn approving_workflows_names_what_runs_and_reopening_is_one_press() {
    let mut waiting = behind();
    for who in ["capabilities", "viewerPermissions"] {
        waiting[who]["actions"] = json!(["approve-workflows", "close", "draft"]);
    }
    waiting["workflowApprovalsRequired"] = 2.into();
    let mut runtime = timed("pull-branch");
    runtime.state.main_mut().expect("main").refresh_pull();
    read(&mut runtime, waiting.clone());
    reach(&mut runtime, "pull-checks");
    reach(&mut runtime, "pull-do:approve-workflows");
    assert!(says(&runtime, "This lets 2 workflow runs of work/44 at"));
    pass(&mut runtime, 450);
    reach(&mut runtime, "pull-do:approve-workflows");
    assert!(sent(&runtime).is_empty());
    pass(&mut runtime, 800);
    reach(&mut runtime, "pull-do:approve-workflows");
    let mut approval = reference("approve-workflows");
    approval["expectedHeadSha"] = waiting["headSha"].clone();
    assert_eq!(sent(&runtime), std::slice::from_ref(&approval));
    // Runs that wait after that may be approved too.
    answered(&mut runtime, "pullRequests.runAction", Ok(Value::Null));
    read(&mut runtime, waiting.clone());
    pass(&mut runtime, 800);
    twice(&mut runtime, "pull-do:approve-workflows");
    assert_eq!(sent(&runtime), [approval.clone(), approval]);
    answered(&mut runtime, "pullRequests.runAction", Ok(Value::Null));
    read(&mut runtime, waiting.clone());

    reach(&mut runtime, "pull-do:draft");
    assert_eq!(sent(&runtime).last(), Some(&reference("draft")));
    answered(&mut runtime, "pullRequests.runAction", Ok(Value::Null));

    let mut closed = behind();
    closed["state"] = "closed".into();
    for who in ["capabilities", "viewerPermissions"] {
        closed[who]["actions"] = json!(["reopen"]);
    }
    read(&mut runtime, closed);
    reach(&mut runtime, "pull-do:reopen");
    assert_eq!(sent(&runtime).last(), Some(&reference("reopen")));
}

#[test]
fn runs_are_not_approved_past_a_head_nobody_saw() {
    let mut waiting = behind();
    for who in ["capabilities", "viewerPermissions"] {
        waiting[who]["actions"] = json!(["approve-workflows"]);
    }
    waiting["workflowApprovalsRequired"] = 1.into();
    let mut pushed = waiting.clone();
    pushed["headSha"] = "9999999".into();
    let mut headless = waiting.clone();
    headless["headSha"] = Value::Null;
    for later in [pushed, headless] {
        let mut runtime = timed("pull-branch");
        runtime.state.main_mut().expect("main").refresh_pull();
        read(&mut runtime, waiting.clone());
        reach(&mut runtime, "pull-checks");
        reach(&mut runtime, "pull-do:approve-workflows");
        assert!(says(&runtime, "This lets 1 workflow run of work/44 at"));
        // Between the question and the yes.
        let drawn = Drawn {
            page: main_of(&runtime).pull_key().expect("a page"),
            head: waiting["headSha"].as_str().map(str::to_owned),
        };
        runtime.state.main_mut().expect("main").refresh_pull();
        read(&mut runtime, later);
        assert!(runtime.find("pull-do:approve-workflows").is_none());
        assert!(!says(&runtime, "This lets 1 workflow run"));
        pass(&mut runtime, 800);
        let main = runtime.state.main_mut().expect("main");
        main.press_pull_action(&drawn, "approve-workflows", NOW + LATER.get());
        settle(&mut runtime);
        assert!(sent(&runtime).is_empty());
    }
}

#[test]
fn deleting_a_branch_says_whose_it_is_and_what_hangs_on_it() {
    let mut closed = behind();
    closed["state"] = "closed".into();
    closed["headRepositoryNameWithOwner"] = "forker/Lighthouse".into();
    for who in ["capabilities", "viewerPermissions"] {
        closed[who]["actions"] = json!(["delete-branch"]);
    }
    closed["capabilities"]["deleteBranch"] = true.into();
    closed["capabilities"]["stacks"] = true.into();
    closed["capabilities"]["stackActions"] = true.into();
    let mut runtime = timed("pull-branch");
    runtime.state.main_mut().expect("main").refresh_pull();
    read(&mut runtime, closed);
    let layers = json!({"number": 7, "layers": [
        {"number": 43, "state": "open"},
        {"number": 44, "state": "closed"},
        {"number": 45, "state": "merged"},
        {"number": 46, "state": "open"},
    ]});
    answered(&mut runtime, "pullRequests.stack", Ok(layers));
    reach(&mut runtime, "pull-do:delete-branch");
    assert!(says(
        &runtime,
        "This deletes work/44 from forker/Lighthouse."
    ));
    assert!(says(&runtime, "It was not merged."));
    assert!(says(
        &runtime,
        "#46, above it in the stack, has work/44 as its base."
    ));
}

#[test]
fn the_checkout_command_is_copied() {
    let mut runtime = timed("pull-branch");
    reach(&mut runtime, "pull-copy-checkout");
    assert_eq!(newest(&runtime).0, "Checkout command copied");
    assert!(
        runtime.find("pull-copy-checkout").is_none(),
        "the menu goes"
    );
    // The notice stands over the button of the menu for a while.
    let mut runtime = timed("pull-branch");
    reach(&mut runtime, "pull-copy-number");
    assert_eq!(newest(&runtime).0, "Number copied");
}

/// A server of the two on the window.
fn on<'a>(runtime: &'a Runtime<App>, id: &str) -> &'a Main {
    if runtime.state.machines.current.as_deref() == Some(id) {
        main_of(runtime)
    } else {
        runtime.state.machines.parked(id).expect(id)
    }
}

/// Presses what has this name in the pane of this server.
fn press_on(runtime: &mut Runtime<App>, id: &str, key: &str) {
    let main = on(runtime, id);
    let place = main.pane_ref(main.keyboard_pane()).expect("a pane").place();
    let (inside, end) = (format!("pane:{place}/"), format!("/{key}"));
    let elements = runtime.elements();
    let mut paths = elements.iter().map(|one| &*one.path);
    let found = paths.find(|path| path.contains(&inside) && path.ends_with(&end));
    let found = found.map(str::to_owned).unwrap_or_else(|| {
        let others = elements.iter().map(|one| &*one.path);
        let others: Vec<_> = others.filter(|path| path.ends_with(&end)).collect();
        panic!("no {key} of {id} in {inside}: {others:?}")
    });
    runtime.click(&found);
    settle(runtime);
}

#[test]
fn the_question_of_a_page_beside_another_servers_is_its_own() {
    type Says = fn(&Main) -> bool;
    let buttons: [(&str, Says, Says); 3] = [
        (
            "pull-merge",
            |main| main.pull_page().is_some_and(|page| page.armed.is_some()),
            |main| main.pull_page().is_some_and(|page| page.merging),
        ),
        ("pull-update:rebase", Main::pull_rebase_armed, |main| {
            main.pull_branch_running() == Some("update-branch")
        }),
        ("pull-auto", Main::pull_auto_armed, |main| {
            main.pull_branch_running() == Some("enable-auto-merge")
        }),
    ];
    for (key, asks, done) in buttons {
        let mut runtime = timed("pull");
        let mut detail = behind();
        if key == "pull-merge" {
            // Merging is what comes next only where the host cannot wait for the checks.
            detail["autoMergeEnabled"] = Value::Null;
        }
        talia_native::pull_branch_scenes::on_two_servers(&mut runtime.state, &detail);
        settle(&mut runtime);
        // The buttons that bring a branch up stand in the folded row about conflicts.
        if key.starts_with("pull-update:") {
            press_on(&mut runtime, "env-tower", "pull-conflicts");
            press_on(&mut runtime, "env-desk", "pull-conflicts");
        }
        press_on(&mut runtime, "env-desk", key);
        assert!(asks(on(&runtime, "env-desk")), "{key}");
        // A press on the other page is a press elsewhere to the first one.
        pass(&mut runtime, 800);
        press_on(&mut runtime, "env-tower", key);
        assert!(!asks(on(&runtime, "env-desk")), "{key}");
        assert!(asks(on(&runtime, "env-tower")), "{key}");
        pass(&mut runtime, 800);
        press_on(&mut runtime, "env-tower", key);
        assert!(done(on(&runtime, "env-tower")), "{key} is confirmed");
        assert!(!done(on(&runtime, "env-desk")), "{key}");
    }
}

/// With its checks passed merging comes next, and waiting for the host is in the menu.
fn passed() -> Value {
    let mut detail = behind();
    detail["checks"] = json!([{"name": "test", "status": "success"}]);
    detail
}

#[test]
fn a_question_in_the_menu_ends_with_the_menu() {
    type Asks = fn(&Main) -> bool;
    let items: [(&str, Value, Asks); 2] = [
        ("pull-merge", behind(), |main| {
            main.pull_page().is_some_and(|page| page.armed.is_some())
        }),
        ("pull-auto", passed(), Main::pull_auto_armed),
    ];
    for (key, detail, asks) in items {
        let mut runtime = timed("pull");
        runtime.state.main_mut().expect("main").refresh_pull();
        read(&mut runtime, detail);
        assert!(runtime.find(key).is_none(), "{key} is in the menu only");
        reach(&mut runtime, key);
        assert!(asks(main_of(&runtime)), "{key}");
        runtime.key(KeyEvent::from(Key::Escape));
        settle(&mut runtime);
        assert!(runtime.find(key).is_none(), "{key} went with the menu");
        assert!(!asks(main_of(&runtime)), "{key}");
        pass(&mut runtime, 800);
        reach(&mut runtime, key);
        assert!(sent(&runtime).is_empty(), "{key} asks anew");
    }
}

#[test]
fn an_item_of_the_menu_is_for_the_page_it_was_opened_on() {
    type Runs = fn(&Main) -> bool;
    let running: [(&str, Value, Runs); 2] = [
        ("pull-merge", behind(), |main| {
            main.pull_page().is_some_and(|page| page.merging)
        }),
        ("pull-auto", passed(), |main| {
            main.pull_branch_running() == Some("enable-auto-merge")
        }),
    ];
    for (key, detail, running) in running {
        let mut runtime = timed("pull");
        talia_native::pull_branch_scenes::on_two_servers(&mut runtime.state, &detail);
        settle(&mut runtime);
        press_on(&mut runtime, "env-tower", "pull-more-actions");
        press(&mut runtime, key);
        pass(&mut runtime, 800);
        press(&mut runtime, key);
        assert!(running(on(&runtime, "env-tower")), "{key} is confirmed");
        assert!(!running(on(&runtime, "env-desk")), "{key}");
    }
}

#[test]
fn a_header_gets_short_in_its_own_pane() {
    let mut runtime = timed("pull");
    talia_native::pull_branch_scenes::on_two_servers(&mut runtime.state, &behind());
    settle(&mut runtime);
    let place = |runtime: &Runtime<App>, id: &str, key: &str| {
        let main = on(runtime, id);
        let pane = main.pane_ref(main.keyboard_pane()).expect("a pane").place();
        let (inside, end) = (format!("pane:{pane}/"), format!("/{key}"));
        let mut elements = runtime.elements().into_iter();
        let one = elements.find(|one| one.path.contains(&inside) && one.path.ends_with(&end));
        one.map(|one| one.rect)
    };
    let two = ["env-desk", "env-tower"];
    let read = two.map(|id| place(&runtime, id, "pull-description").expect("read")[1]);
    let page = place(&runtime, "env-tower", "pull-page").expect("a page");
    runtime.wheel(page[0] + page[2] / 2.0, page[1] + page[3] / 2.0, -220.0);
    settle(&mut runtime);
    assert!(place(&runtime, "env-tower", "pull-short").is_some());
    assert!(place(&runtime, "env-desk", "pull-short").is_none());
    let now = two.map(|id| place(&runtime, id, "pull-description").expect("read")[1]);
    assert!((read[0] - now[0]).abs() < 1.0, "the other page stays");
    assert!((read[1] - now[1] - 220.0).abs() < 2.0, "{read:?} {now:?}");
}

#[test]
fn the_approval_question_of_a_page_beside_another_servers_is_its_own() {
    const KEY: &str = "pull-head-approve";
    let mut runtime = timed("pull");
    talia_native::pull_head_scenes::on_two_servers(&mut runtime.state);
    settle(&mut runtime);
    press_on(&mut runtime, "env-desk", KEY);
    assert!(on(&runtime, "env-desk").pull_approve_state().0);
    pass(&mut runtime, 800);
    press_on(&mut runtime, "env-tower", KEY);
    assert!(!on(&runtime, "env-desk").pull_approve_state().0);
    assert!(on(&runtime, "env-tower").pull_approve_state().0);
    pass(&mut runtime, 800);
    press_on(&mut runtime, "env-tower", KEY);
    assert!(
        on(&runtime, "env-tower").pull_approve_state().1,
        "confirmed"
    );
    assert!(!on(&runtime, "env-desk").pull_approve_state().1);
}
