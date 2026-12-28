//! "Current checkout" or "New worktree" for a started thread without a message.

use std::sync::Arc;

use rune::Runtime;
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native_client::store::Store;
use talia_native_client::{Action, NOT_REACHED, Refusal};

use crate::ways;
use crate::window::{actions, main_of};
use crate::{scene, settle};

/// The number and payload of the latest call of `method`.
fn asked(runtime: &Runtime<App>, method: &str) -> Option<(u64, Value)> {
    let mut all = actions(runtime).iter().rev();
    all.find_map(|action| match action {
        Action::Call { number, call } if call.method == method => {
            Some((*number, call.payload.clone()))
        }
        _ => None,
    })
}

fn choose_and_send(runtime: &mut Runtime<App>, line: &str, words: &str) {
    runtime.click("card-started-workspace");
    settle(runtime);
    runtime.click(line);
    settle(runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.draft.replace_text(words);
    });
    runtime.update(|app, tx| app.main_mut().expect("the main screen").send(tx));
    settle(runtime);
    // The project has no commands of its own to ask about.
    if let Some((number, _)) = asked(runtime, "workspace.layoutCommands") {
        ways::reply(runtime, number, Ok(json!({})));
        settle(runtime);
    }
}

#[test]
fn a_new_worktree_is_made_by_the_first_message() {
    let mut runtime = scene("unstarted");
    choose_and_send(&mut runtime, "workspace:worktree", "Light the lamp");
    assert!(ways::sent(&runtime).is_empty());
    let (number, payload) = asked(&runtime, "orchestration.launchThread").expect("launched");
    assert_eq!(payload["reuseExistingThread"], true);
    assert_eq!(payload["threadId"], "t1");
    assert_eq!(payload["workspaceStrategy"]["type"], "worktree");
    assert_eq!(payload["workspaceStrategy"]["baseRef"], "feat/fog-signal");
    assert_eq!(payload["initialMessage"]["text"], "Light the lamp");
    assert_eq!(main_of(&runtime).draft_words(), "");

    let why = Refusal {
        tag: String::new(),
        text: "The branch is gone.".to_owned(),
    };
    ways::reply(&mut runtime, number, Err(why));
    assert_eq!(main_of(&runtime).draft_words(), "Light the lamp");
    assert!(main_of(&runtime).chooses_new_worktree());
}

#[test]
fn the_current_checkout_sends_as_always() {
    let mut runtime = scene("unstarted");
    choose_and_send(&mut runtime, "workspace:checkout", "Light the lamp");
    assert!(asked(&runtime, "orchestration.launchThread").is_none());
    assert_eq!(ways::sent(&runtime).len(), 1);
}

#[test]
fn the_line_under_the_field_has_the_choice_too() {
    let mut runtime = scene("unstarted-strip");
    runtime.click("context-workspace");
    settle(&mut runtime);
    assert!(runtime.find("workspace:worktree").is_some());
}

#[test]
fn a_thread_with_a_message_has_no_choice() {
    let runtime = scene("git");
    assert!(runtime.find("card-started-workspace").is_none());
}

#[test]
fn a_new_access_mode_is_set_before_the_worktree_is_made() {
    let mut runtime = scene("unstarted");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.choose_access("approval-required");
    });
    settle(&mut runtime);
    choose_and_send(&mut runtime, "workspace:worktree", "Light the lamp");
    let (number, payload) = asked(&runtime, "orchestration.dispatchCommand").expect("the mode");
    assert_eq!(payload["type"], "thread.runtime-mode.set");
    assert_eq!(payload["runtimeMode"], "approval-required");
    assert!(asked(&runtime, "orchestration.launchThread").is_none());

    ways::reply(&mut runtime, number, Ok(json!({"sequence": 1})));
    let (_, payload) = asked(&runtime, "orchestration.launchThread").expect("launched");
    assert_eq!(payload["runtimeMode"], "approval-required");
}

#[test]
fn a_launch_without_an_answer_says_that_it_may_have_arrived() {
    let mut runtime = scene("unstarted");
    choose_and_send(&mut runtime, "workspace:worktree", "Light the lamp");
    let (number, _) = asked(&runtime, "orchestration.launchThread").expect("launched");
    // A second press while it is on its way sends nothing.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.draft.replace_text("And the horn");
    });
    runtime.update(|app, tx| app.main_mut().expect("the main screen").send(tx));
    settle(&mut runtime);
    assert!(ways::sent(&runtime).is_empty());
    assert_eq!(
        asked(&runtime, "orchestration.launchThread").map(|it| it.0),
        Some(number)
    );

    let lost = Refusal {
        tag: NOT_REACHED.to_owned(),
        text: "The connection closed.".to_owned(),
    };
    ways::reply(&mut runtime, number, Err(lost));
    assert_eq!(
        main_of(&runtime).draft_words(),
        "Light the lamp\n\nAnd the horn"
    );
    let said = runtime.elements().into_iter().filter_map(|one| one.text);
    let said = said.collect::<Vec<_>>().join("\n");
    assert!(said.contains("before you send it again"), "{said}");
}

#[test]
fn a_launch_pending_at_a_quit_is_back_with_the_doubt_and_not_sent_again() {
    let home = tempfile::tempdir().expect("a folder");
    let store = Store::new(home.path().join("app"));
    let mut runtime = scene("unstarted");
    let main = runtime.state.main_mut().expect("the main screen");
    main.keep_unsent_of(&store, "server", false);
    choose_and_send(&mut runtime, "workspace:worktree", "Light the lamp");
    assert!(asked(&runtime, "orchestration.launchThread").is_some());
    let main = runtime.state.main_mut().expect("the main screen");
    main.flush_unsent();
    drop(runtime);

    let mut runtime = scene("unstarted");
    let main = runtime.state.main_mut().expect("the main screen");
    main.keep_unsent_of(&store, "server", true);
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).draft_words(), "Light the lamp");
    let said = runtime.elements().into_iter().filter_map(|one| one.text);
    let said = said.collect::<Vec<_>>().join("\n");
    assert!(said.contains("before you send it again"), "{said}");
    assert!(asked(&runtime, "orchestration.launchThread").is_none());
    assert!(ways::sent(&runtime).is_empty());
}

#[test]
fn a_message_waits_while_its_threads_row_is_not_there() {
    let mut runtime = scene("unstarted");
    runtime.click("card-started-workspace");
    settle(&mut runtime);
    runtime.click("workspace:worktree");
    settle(&mut runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        // The list has not come yet, as on a new connection. (A thread that leaves a list that
        // is there is left by the app.)
        view.shell = Arc::default();
        main.show_at_once(view);
        main.draft.replace_text("Light the lamp");
    });
    runtime.update(|app, tx| app.main_mut().expect("the main screen").send(tx));
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).thread_id(), Some("t1"));
    assert!(main_of(&runtime).thread_row().is_none());
    assert!(ways::sent(&runtime).is_empty());
    assert!(asked(&runtime, "orchestration.launchThread").is_none());
    assert_eq!(main_of(&runtime).draft_words(), "Light the lamp");
    let said = main_of(&runtime).notice.as_deref();
    assert_eq!(said, Some("Not sent. The thread is still loading."));
}
