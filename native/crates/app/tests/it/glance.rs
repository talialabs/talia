//! What a row of the thread list says at a glance: state, pull request, terminal, worktree, drafts.

use serde_json::Value;
use talia_native::app::right::Surface;
use talia_native::app::{App, Server};
use talia_native_client::Action;

use crate::{scene, settle};

fn asked(runtime: &rune::Runtime<App>, method: &str) -> Vec<Value> {
    let main = runtime.state.main().expect("the main screen");
    let Server::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    { actions.iter() }
        .filter_map(|action| match action {
            Action::Call { call, .. } if call.method == method => Some(call.payload.clone()),
            _ => None,
        })
        .collect()
}

fn surface(runtime: &rune::Runtime<App>) -> Option<Surface> {
    runtime
        .state
        .main()
        .expect("the main screen")
        .surface()
        .cloned()
}

#[test]
fn the_marks_of_a_row_open_what_they_stand_for() {
    let mut runtime = scene("marks");
    runtime.click("m1/card/row-terminal");
    settle(&mut runtime);
    let main = runtime.state.main().expect("the main screen");
    assert_eq!(main.held_terminal(), Some("t-1"));
    runtime.click("m0/card/row-pull");
    settle(&mut runtime);
    assert!(matches!(
        surface(&runtime),
        Some(Surface::PullRequest { number: 12, .. })
    ));
    runtime.click("m3/card/row-issue");
    settle(&mut runtime);
    assert!(matches!(surface(&runtime), Some(Surface::Issue { key, .. }) if key == "#8"));
}

#[test]
fn issues_of_the_drawn_rows_are_asked_for_once() {
    let mut runtime = scene("marks");
    let now = talia_native::scenes::NOW;
    let main = runtime.state.main_mut().expect("the main screen");
    main.glance_tick(now);
    main.glance_tick(now + 120_000);
    // Three issues in two rows.
    assert_eq!(asked(&runtime, "issues.detail").len(), 3);
    assert!(
        asked(&runtime, "pullRequests.summary").is_empty(),
        "it was given"
    );
}
