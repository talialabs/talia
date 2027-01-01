//! The page of a new thread has the branch and the changed lines of its folder, although the server
//! has no thread there whose folder would be followed.

use std::collections::HashMap;
use std::sync::Arc;

use rune::Runtime;
use serde_json::json;
use talia_native::app::{self, App};
use talia_native_client::Action;
use talia_native_client::vcs::Changes;

use crate::send_flow::{LAUNCH, MADE, Start, answer, asked, list_has_it, time_goes_on};
use crate::window::{actions, main_of};
use crate::{FRAME, enter, scene, settle};

/// The branch of the project's folder, as its refs say it in [`Start`].
const HERE: &str = "feat/fog-signal";
/// How the card reads out what [`says`] told.
const LINES: &str = "Changes Uncommitted: 1,800 additions, 720 deletions";

fn turn(runtime: &mut Runtime<App>) {
    time_goes_on(runtime);
    settle(runtime);
}

fn has(runtime: &Runtime<App>, name: &str) -> bool {
    let mut all = runtime.elements().into_iter();
    all.any(|one| !one.exiting && one.accessible_name.as_deref() == Some(name))
}

/// The folders the server was told to follow, each time.
fn told(runtime: &Runtime<App>) -> Vec<Vec<String>> {
    let all = actions(runtime).iter();
    all.filter_map(|action| match action {
        Action::Folders(folders) => Some(folders.clone()),
        _ => None,
    })
    .collect()
}

/// The folder of the open thread.
fn folder(runtime: &Runtime<App>) -> String {
    let row = main_of(runtime).thread_row().expect("a thread");
    row.cwd.clone()
}

/// The server says what the followed `folder` has.
fn says(runtime: &mut Runtime<App>, folder: &str, branch: &str) {
    let changes = Changes {
        cwd: folder.to_owned(),
        branch: Some(branch.to_owned()),
        dirty: true,
        base: None,
        insertions: 1_800,
        deletions: 720,
        revision: branch.to_owned(),
    };
    runtime.update(|app, tx| {
        let main = app.main_mut().expect("paired");
        let mut view = main.view.clone();
        view.folders = Arc::new(HashMap::from([(folder.to_owned(), changes)]));
        main.show_at_once(view);
        app::poll(app, 0.0, tx);
    });
    runtime.frame(FRAME);
    settle(runtime);
}

fn refs_asked(runtime: &Runtime<App>) -> usize {
    let all = actions(runtime).iter();
    all.filter(
        |action| matches!(action, Action::Call { call, .. } if call.method == "vcs.listRefs"),
    )
    .count()
}

#[test]
fn a_new_threads_folder_is_followed_while_its_page_is_open() {
    let mut runtime = Start::default().written();
    turn(&mut runtime);
    let first = folder(&runtime);
    assert_eq!(told(&runtime), [vec![first.clone()]]);
    assert!(has(&runtime, "Changes"));
    says(&mut runtime, &first, HERE);
    assert!(has(&runtime, LINES));

    // Another branch is checked out there: what the thread starts from is asked anew, once.
    let asked = refs_asked(&runtime);
    says(&mut runtime, &first, "side");
    assert_eq!(refs_asked(&runtime), asked + 1);
    says(&mut runtime, &first, "side");
    assert_eq!(refs_asked(&runtime), asked + 1);

    // Another project: its folder, and nothing of the one before.
    runtime.update(|app, _| app.main_mut().expect("paired").new_thread_in("p2"));
    turn(&mut runtime);
    let other = folder(&runtime);
    assert_ne!(other, first);
    assert_eq!(told(&runtime).last(), Some(&vec![other]));
    assert!(has(&runtime, "Changes"));
    assert!(!has(&runtime, LINES));

    // A thread is opened: the page is closed.
    runtime.update(|app, _| app.main_mut().expect("paired").open_thread("t2"));
    turn(&mut runtime);
    assert_eq!(told(&runtime).last(), Some(&Vec::new()));
}

#[test]
fn the_lines_of_a_new_thread_stay_through_its_first_message() {
    let start = Start::default();
    let mut runtime = start.written();
    turn(&mut runtime);
    let first = folder(&runtime);
    says(&mut runtime, &first, HERE);
    assert!(has(&runtime, LINES));

    start.send(&mut runtime);
    turn(&mut runtime);
    assert!(has(&runtime, LINES));
    answer(&mut runtime, LAUNCH, json!({"sequence": MADE}));
    turn(&mut runtime);
    // The list does not have the thread yet.
    assert!(has(&runtime, LINES));
    assert_eq!(told(&runtime), [vec![first]]);

    list_has_it(&mut runtime, None);
    turn(&mut runtime);
    assert!(has(&runtime, LINES));
    // Given up only after the server was asked for the thread, which has the folder from then on.
    let all = actions(&runtime);
    let opened = { all.iter() }.rposition(|one| matches!(one, Action::Open(Some(_))));
    let given_up = { all.iter() }
        .rposition(|one| matches!(one, Action::Folders(folders) if folders.is_empty()));
    assert!(
        opened.is_some() && opened < given_up,
        "{opened:?} {given_up:?}"
    );
}

/// A checkout of a pull request moves the followed folder before it answers. Whichever the app
/// hears of first, the new thread ends up the same, and is linked to the request.
#[test]
fn a_checkout_ends_the_same_when_the_folders_status_is_heard_first() {
    const MOVED: &str = "Branch: wick-trim";
    let url = "https://github.com/keeper/lamp/pull/42";
    let found = json!({"number": 42, "title": "Trim the wick", "url": url,
        "baseBranch": "main", "headBranch": "wick-trim", "state": "open"});
    let refs = json!({"isRepo": true, "refs": [{"name": "wick-trim", "current": true}]});
    let sent = [true, false].map(|status_first| {
        let mut runtime = scene("start-modes");
        let main = runtime.state.main_mut().expect("paired");
        main.open_checkout("#42");
        settle(&mut runtime);
        answer(
            &mut runtime,
            "git.resolvePullRequest",
            json!({"pullRequest": found}),
        );
        let folder = folder(&runtime);
        says(&mut runtime, &folder, HERE);
        runtime
            .state
            .main_mut()
            .expect("paired")
            .confirm_checkout(false);
        settle(&mut runtime);
        if status_first {
            let before = refs_asked(&runtime);
            says(&mut runtime, &folder, "wick-trim");
            assert_eq!(refs_asked(&runtime), before + 1);
            answer(&mut runtime, "vcs.listRefs", refs.clone());
            settle(&mut runtime);
            assert!(has(&runtime, MOVED));
            assert!(runtime.find("pull-dialog").is_some());
        }
        let prepared = json!({"pullRequest": found, "branch": "wick-trim",
            "worktreePath": null, "isOnPullRequestHead": true});
        answer(&mut runtime, "git.preparePullRequestThread", prepared);
        settle(&mut runtime);
        assert!(runtime.find("pull-dialog").is_none());
        answer(&mut runtime, "vcs.listRefs", refs.clone());
        settle(&mut runtime);
        if !status_first {
            let before = refs_asked(&runtime);
            says(&mut runtime, &folder, "wick-trim");
            assert_eq!(refs_asked(&runtime), before);
        }
        assert!(has(&runtime, MOVED));
        runtime.click("message");
        enter(&mut runtime, "Is the lamp on?");
        settle(&mut runtime);
        let workspace =
            asked(&runtime, LAUNCH).expect("a launch").1.payload["workspaceStrategy"].clone();
        answer(&mut runtime, LAUNCH, json!({}));
        let link = asked(&runtime, "orchestration.dispatchCommand").expect("the link");
        assert_eq!(link.1.payload["type"], "thread.pull-request.link");
        workspace
    });
    assert_eq!(sent[0], sent[1]);
}
