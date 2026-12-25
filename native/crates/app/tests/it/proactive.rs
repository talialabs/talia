//! "Open subagents, pull requests, and changes panels proactively", on Settings › Diffs.

use std::path::Path;
use std::sync::Arc;

use rune::Runtime;
use talia_native::app::App;
use talia_native::app::right::Surface;
use talia_native::app::settings::Page;
use talia_native_client::Store;
use talia_native_client::changes::{Totals, Turn};
use talia_native_client::thread::agent::Record;
use talia_native_client::thread::{RunStatus, RunTimes, ThreadView};
use talia_native_client::thread_pulls::Link;
use talia_native_testing::Home;

use crate::window::main_of;
use crate::{scene, settle};

/// A scene that keeps the choices of this device in `folder`: opened twice, it is a restart.
fn kept(folder: &Path) -> Runtime<App> {
    let mut runtime = scene("tools");
    let store = Store::in_home(folder);
    runtime.update(|app, _| app.main_mut().expect("main").load_preferences(store));
    settle(&mut runtime);
    runtime
}

/// Presses the switch on its page.
fn flip(runtime: &mut Runtime<App>) {
    runtime.update(|app, _| app.main_mut().expect("main").open_settings(Page::Diffs));
    settle(runtime);
    runtime.click("set-proactive-panels");
    settle(runtime);
    runtime.update(|app, _| app.main_mut().expect("main").close_settings());
    settle(runtime);
}

/// The server says something new of the open thread.
fn told(runtime: &mut Runtime<App>, change: impl FnOnce(&mut ThreadView)) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        let mut view = main.view.clone();
        change(Arc::make_mut(view.thread.as_mut().expect("a thread")));
        main.show_at_once(view);
    });
    settle(runtime);
}

fn run(thread: &mut ThreadView, id: &str, status: RunStatus) {
    let mut runs = thread.runs.to_vec();
    runs.retain(|run| run.id != id);
    runs.push(RunTimes {
        id: id.into(),
        status,
        started: None,
        completed: None,
        stop_asked: false,
        limited: false,
        retry_preparation: false,
        ended: false,
    });
    thread.runs = runs.into();
}

/// A second turn runs and ends, having changed `count` files.
fn turn_of(runtime: &mut Runtime<App>, count: u64) {
    told(runtime, |thread| run(thread, "r2", RunStatus::Running));
    told(runtime, |thread| {
        run(thread, "r2", RunStatus::Completed);
        thread.turns = vec![Turn {
            run: "r2".into(),
            ordinal: 2,
            ready: true,
            totals: Totals {
                count,
                additions: count,
                deletions: 0,
            },
            completed: None,
            files: Vec::new(),
            cut: false,
        }]
        .into();
    });
}

fn link(runtime: &mut Runtime<App>, numbers: &[u64]) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        let mut view = main.view.clone();
        let shell = Arc::make_mut(&mut view.shell);
        let row = shell.threads.iter_mut().find(|row| row.id == "t1");
        Arc::make_mut(row.expect("the thread's row")).pulls = Arc::new(
            numbers
                .iter()
                .map(|&number| Link {
                    host: "github.com".into(),
                    repository: "harbour/lighthouse".into(),
                    number,
                    url: format!("https://github.com/harbour/lighthouse/pull/{number}"),
                    source: "agent".into(),
                    linked_at: String::new(),
                    snapshot: None,
                    stack: None,
                    watch: false,
                })
                .collect(),
        );
        main.show_at_once(view);
    });
    settle(runtime);
}

/// What stands beside the conversation.
fn beside(runtime: &Runtime<App>) -> Vec<Surface> {
    let main = main_of(runtime);
    let panes = main.panes().into_iter();
    panes
        .filter_map(|pane| {
            main.with_pane(pane, |main| main.held().map(|held| held.surface.clone()))
        })
        .flatten()
        .collect()
}

#[test]
fn the_changes_of_a_large_turn_open_once_the_switch_is_on_also_after_a_restart() {
    let home = Home::new();
    let folder = home.path();
    let mut runtime = kept(folder);
    turn_of(&mut runtime, 3);
    assert_eq!(beside(&runtime), []);

    flip(&mut runtime);
    drop(runtime);
    let mut runtime = kept(folder);
    turn_of(&mut runtime, 2);
    assert_eq!(beside(&runtime), [], "two files are not worth it");

    let mut runtime = kept(folder);
    turn_of(&mut runtime, 3);
    assert_eq!(beside(&runtime), [Surface::Diff]);
    // The keyboard stays with the conversation.
    assert!(main_of(&runtime).surface().is_none());

    // Closed, it stays closed.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.close_surface("diff");
    });
    settle(&mut runtime);
    told(&mut runtime, |thread| thread.problem = None);
    assert_eq!(beside(&runtime), []);
}

#[test]
fn a_linked_pull_request_and_a_subagent_open_their_panels() {
    let home = Home::new();
    let mut runtime = kept(home.path());
    flip(&mut runtime);
    link(&mut runtime, &[41]);
    let one = Surface::PullRequest {
        project: None,
        host: Some("github.com".into()),
        repository: "harbour/lighthouse".into(),
        number: 41,
    };
    assert_eq!(beside(&runtime), [one]);
    link(&mut runtime, &[41, 42]);
    assert_eq!(beside(&runtime), [Surface::PullRequests]);
    told(&mut runtime, |thread| {
        thread.subagents = vec![Arc::new(Record {
            id: "agent-1".into(),
            status: "running".into(),
            ..Record::default()
        })]
        .into();
    });
    assert_eq!(beside(&runtime), [Surface::Subagents]);
}

/// What a thread on the other side has to show waits there: the panel and the keyboard stay with
/// the one that is worked in.
#[test]
fn what_opens_unasked_beside_another_thread_leaves_the_panel_and_the_keyboard() {
    let home = Home::new();
    let mut runtime = kept(home.path());
    flip(&mut runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.open_to_side("t2");
        main.open_surface(Surface::Files);
    });
    settle(&mut runtime);
    assert_eq!(beside(&runtime), [Surface::Files]);
    link(&mut runtime, &[41]);
    assert_eq!(beside(&runtime), [Surface::Files]);
    let front = main_of(&runtime).layout().and_then(|all| all.pane());
    let front = front.and_then(|pane| pane.thread()).expect("a thread");
    assert_eq!(front.thread, "t2");
    // There it is in front.
    runtime.update(|app, _| app.main_mut().expect("main").open_thread("t1"));
    settle(&mut runtime);
    assert!(
        matches!(
            beside(&runtime)[..],
            [Surface::PullRequest { number: 41, .. }]
        ),
        "{:?}",
        beside(&runtime)
    );
}
