//! The checkout that a link's question starts, on a scripted server: one for each new thread, the
//! last one asked for; a send waits for it; nothing lands on a thread that went elsewhere.

use std::sync::Arc;

use rune::{Key, KeyEvent};
use serde_json::{Value, json};
use talia_native_client::Event;

use super::*;
use crate::scene_timed;
use crate::threads::asked;

const PREPARE: &str = "git.preparePullRequestThread";
const LAUNCH: &str = "orchestration.launchThread";
const BUTTON: &str = "/content/words/actions/action";

/// Two projects; the first is a checkout of `keeper/lamp`. The server has said how it is set,
/// without which no link is taken up.
fn lamp() -> Runtime<App> {
    let mut runtime = scene_timed("tools", standing);
    let identity = json!({
        "canonicalKey": "github.com/keeper/lamp",
        "locator": {"source": "git-remote", "remoteName": "origin",
            "remoteUrl": "git@github.com:keeper/lamp.git"},
    });
    change(&mut runtime, |main| {
        let shell = Arc::make_mut(&mut main.view.shell);
        let first = Arc::make_mut(&mut shell.projects[0]);
        first.repository_identity = serde_json::from_value(identity).ok();
        assert!(first.repository_identity.is_some());
        // Without its settings nothing new is sent.
        main.set_config(&json!({"settings": {},
            "scratchWorkspaceRoot": "/home/keeper/scratch",
            "newProjectsRoot": "/home/keeper/projects"}));
    });
    rest(&mut runtime);
    runtime
}

fn change(runtime: &mut Runtime<App>, what: impl FnOnce(&mut talia_native::app::Main)) {
    what(runtime.state.main_mut().expect("the main screen"));
    runtime.update(|_, _| ());
    settle(runtime);
}

fn reply(runtime: &mut Runtime<App>, number: u64, answer: Value) {
    change(runtime, |main| {
        let answer = Ok(answer);
        main.heard(Event::Answered { number, answer });
    });
}

fn prepared(runtime: &mut Runtime<App>, number: u64, branch: &str) {
    let answer = json!({"branch": branch, "worktreePath": format!("/w/{branch}"),
        "isOnPullRequestHead": true,
        "pullRequest": {"url": "https://github.com/keeper/lamp/pull/7"}});
    reply(runtime, number, answer);
}

/// Follows a link to a request no thread shows and presses "Check out". The number of the call
/// that was made then.
fn check_out(runtime: &mut Runtime<App>, request: u32, prompt: &str) -> u64 {
    let link = format!("talia://new?pr=keeper%2Flamp%23{request}{prompt}");
    runtime.update(|app, tx| assert!(app.open_link(link, tx).is_ok()));
    settle(runtime);
    let (number, _) = asked(runtime, "pullRequests.linkedThreads").expect("looked for");
    reply(runtime, number, json!({"threads": []}));
    assert!(says(runtime, &format!("Check out keeper/lamp#{request}?")));
    // It names the project that gets the worktree.
    assert!(says(runtime, "new worktree of Lighthouse"));
    rest(runtime);
    press(runtime);
    asked(runtime, PREPARE).expect("a checkout").0
}

/// The branch and the folder that the open new thread has.
fn on(runtime: &Runtime<App>) -> (Option<String>, Option<String>) {
    let draft = runtime.state.main().and_then(|main| main.new_draft());
    let draft = draft.expect("a new thread");
    let base = draft.base().map(|one| one.name.clone());
    (base, draft.held().map(str::to_owned))
}

fn send(runtime: &mut Runtime<App>, words: &str) {
    runtime.click("message");
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    runtime.key(KeyEvent::from(Key::Enter));
    settle(runtime);
}

fn launched(runtime: &Runtime<App>) -> bool {
    asked(runtime, LAUNCH).is_some()
}

#[test]
fn only_the_last_checkout_of_a_new_thread_lands_on_it() {
    for old_first in [true, false] {
        let mut runtime = lamp();
        let seven = check_out(&mut runtime, 7, "&prompt=Alpha");
        let eight = check_out(&mut runtime, 8, "&prompt=Beta");
        let answers = [(seven, "seven"), (eight, "eight")];
        for at in if old_first { [0, 1] } else { [1, 0] } {
            let (number, branch) = answers[at];
            prepared(&mut runtime, number, branch);
        }
        let (base, folder) = on(&runtime);
        assert_eq!(base.as_deref(), Some("eight"), "{old_first}");
        assert_eq!(folder.as_deref(), Some("/w/eight"), "{old_first}");
        assert_eq!(draft_words(&runtime), "Beta", "{old_first}");
    }
}

#[test]
fn a_send_waits_for_the_checkout() {
    let mut runtime = lamp();
    let number = check_out(&mut runtime, 7, "");
    send(&mut runtime, "Trim");
    assert!(!launched(&runtime), "in the project's own folder");
    assert!(says(&runtime, "Sending message"));
    assert_eq!(draft_words(&runtime), "Trim");

    prepared(&mut runtime, number, "seven");
    let (_, launch) = asked(&runtime, LAUNCH).expect("sent now");
    let launch = format!("{:?}", launch.payload);
    assert!(launch.contains("/w/seven"), "{launch}");
}

#[test]
fn the_links_task_comes_after_what_was_written_meanwhile_and_is_not_sent() {
    let mut runtime = lamp();
    let number = check_out(&mut runtime, 7, "&prompt=Alpha");
    // A press of Send waits, and the task that lands is something the person has not read.
    send(&mut runtime, "Trim");
    prepared(&mut runtime, number, "seven");
    assert_eq!(draft_words(&runtime), "Trim\n\nAlpha");
    assert!(!says(&runtime, "Replace it with the linked prompt?"));
    assert!(!says(&runtime, "Sending message"));
    assert!(!launched(&runtime));
}

#[test]
fn a_new_thread_that_went_to_another_project_gets_no_checkout() {
    let mut runtime = lamp();
    let number = check_out(&mut runtime, 7, "&prompt=Alpha");
    send(&mut runtime, "Trim");
    change(&mut runtime, |main| main.choose_project("p2"));
    assert!(says(
        &runtime,
        "Draft changed while preparing this message."
    ));
    assert!(!says(&runtime, "Preparing the pull request checkout"));
    prepared(&mut runtime, number, "seven");
    let (base, folder) = on(&runtime);
    assert_ne!(base.as_deref(), Some("seven"));
    assert_eq!(folder, None);
    assert_eq!(draft_words(&runtime), "Trim");
    assert!(!launched(&runtime));
}

/// The clone question of a repository with a very long name keeps its buttons in the window.
#[test]
fn a_long_name_leaves_the_buttons_in_the_window() {
    let mut runtime = lamp();
    let group = "a".repeat(2000);
    let link = format!("talia://new?repo=https%3A%2F%2Fgitlab.com%2F{group}%2Ftower&prompt=Oil");
    runtime.update(|app, tx| assert!(app.open_link(link, tx).is_ok()));
    settle(&mut runtime);
    assert!(says(&runtime, "From https://gitlab.com/aaaa"));
    let all = runtime.elements();
    let buttons = { all.iter() }.filter(|one| one.path.contains("/content/words/actions/"));
    let mut many = 0;
    for button in buttons {
        let [left, top, width, height] = button.rect;
        assert!(left >= 0.0 && left + width <= SIZE.0, "{:?}", button.rect);
        assert!(top >= 0.0 && top + height <= SIZE.1, "{:?}", button.rect);
        many += 1;
    }
    assert!(many >= 1, "no {BUTTON}");
    // The end of the folder it goes into is said.
    assert!(says(&runtime, "tower"));
}
