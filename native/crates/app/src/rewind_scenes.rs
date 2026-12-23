//! Made-up threads for editing an earlier message (`scenes.rs`).

use std::sync::Arc;

use serde_json::json;
use talia_native_client::rewind::{Facts, Mark, Selection, ThreadRecord};
use talia_native_client::shell::ThreadRow;
use talia_native_client::thread::{RunStatus, ThreadView};
use talia_native_client::wire::{ProviderThread, Run};

use crate::app::App;
use crate::scenes::{answer, show, thread_of, user};

/// What the server knows of a thread of two finished turns, in a worktree of its own.
fn facts() -> Facts {
    let mark = |turn: u32| Mark {
        id: format!("checkpoint-{turn}"),
        scope: "scope".into(),
        run: (turn > 0).then(|| format!("r{turn}")),
        turn: (turn > 0).then_some(turn),
        ordinal_in_scope: turn,
        status: "ready".into(),
        conversation_only: false,
    };
    let run = |ordinal: u32| Run {
        id: format!("r{ordinal}"),
        status: "completed".into(),
        ordinal: i64::from(ordinal),
        ..Run::default()
    };
    Facts {
        thread: ThreadRecord {
            id: "t1".into(),
            active_provider_thread_id: Some("agent".into()),
            model_selection: Selection {
                instance_id: "claudeAgent".into(),
            },
            ..ThreadRecord::default()
        },
        marks: (0..=2).map(mark).collect(),
        agents: vec![ProviderThread {
            id: "agent".into(),
            provider_session_id: Some("session".into()),
            provider_instance_id: Some("claudeAgent".into()),
            app_thread_id: Some("t1".into()),
            first_run_ordinal: Some(1),
            last_run_ordinal: Some(2),
            ..ProviderThread::default()
        }],
        runs: vec![run(1), run(2)],
        targets: [("ask".to_owned(), 0), ("again".to_owned(), 1)].into(),
        ..Facts::default()
    }
}

/// The thread of [`facts`].
pub fn thread() -> ThreadView {
    let items = vec![
        user("ask", "r1", "Why does the fog signal start a minute late?"),
        answer("first", "r1", "It waits for two readings below the limit."),
        user("again", "r2", "Start it with the first reading."),
        answer("second", "r2", "Done: it starts with the first reading."),
    ];
    let mut thread = thread_of(
        items,
        &[("r1", RunStatus::Completed), ("r2", RunStatus::Completed)],
    );
    thread.rewind = Arc::new(facts());
    thread
}

/// The thread of [`facts`], in a worktree unless `worktree` is false, with a provider that can
/// rewind.
pub fn shown(app: &mut App, dark: bool, worktree: bool) {
    show(app, dark, thread());
    let Some(main) = app.main_mut() else { return };
    main.set_config(&json!({"providers": [{"instanceId": "claudeAgent"}]}));
    if let Some(row) = main.view.shell.threads.first() {
        let mut row: ThreadRow = (**row).clone();
        row.worktree = worktree;
        let shell = Arc::make_mut(&mut main.view.shell);
        shell.threads[0] = Arc::new(row);
    }
    let view = main.view.clone();
    main.show_at_once(view);
}

/// The confirmation.
pub(crate) fn confirm(app: &mut App, dark: bool) {
    shown(app, dark, true);
    if let Some(main) = app.main_mut() {
        main.ask_rewind("again");
    }
}
