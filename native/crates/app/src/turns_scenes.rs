//! Made-up threads for what is done with a turn (`scenes.rs`).

use rune::TextEdit;
use std::sync::Arc;

use serde_json::json;
use talia_native_client::rewind::{Facts, ThreadRecord};
use talia_native_client::shell::ThreadRow;
use talia_native_client::thread::{
    Continuation, Kind, Queued, RunStatus, RunTimes, Status, ThreadFold,
};
use talia_native_client::turns::banners::{Goal, Limited, RunStop};

use crate::app::feedback::Status as Feedback;
use crate::app::{App, Main};
use crate::scenes::{NOW, answer, item, show, thread_of, user};

const PLAN: &str = "# Start the fog signal at once

## Summary

The signal waits for two readings below the limit. It should start with the first one.

1. Read the limit from the station's settings instead of the constant.
2. Start with the first reading below it.
3. Stop only after two clear readings, so that a gap does not silence it.

## Steps

- `signal.rs`: a new state for one clear reading.
- `tests/signal.rs`: fog that flickers, and a clear night.
- The manual's limit of 30 seconds goes into a test.

```rust
enum Signal {
    Silent,
    Sounding { clear: u8 },
}
```

Nothing else reads the state, so no other module changes.";

/// A proposed plan that is too long to be shown whole.
pub(crate) fn plan(app: &mut App, dark: bool) {
    let kind = Kind::Plan {
        text: PLAN.into(),
        streaming: false,
    };
    let items = vec![
        user(
            "ask",
            "r1",
            "Plan how to make the fog signal start at once.",
        ),
        answer("first-words", "r1", "Here is what I would do."),
        item("proposed", "r1", Status::Done, kind),
    ];
    show(app, dark, thread_of(items, &[("r1", RunStatus::Completed)]));
}

/// With the list of its actions open.
pub(crate) fn plan_menu(app: &mut App) {
    plan(app, false);
    app.downloads = Some("/home/keeper/Downloads".into());
    if let Some(main) = app.main_mut() {
        main.open_plan_menu("proposed");
    }
}

/// Asked where to save it, after a save that failed.
pub(crate) fn plan_save(app: &mut App) {
    plan_menu(app);
    if let Some(main) = app.main_mut() {
        main.ask_where_to_save_plan();
        if let Some(save) = main.plan_save_mut() {
            save.error = Some("Could not save plan. The folder cannot be written.".into());
        }
    }
}

/// A context compacted, one that could not be, and one under way.
pub(crate) fn compact(app: &mut App, dark: bool) {
    let line = |id: &str, run: &str, words: &str, failure: Option<&str>, running| {
        let kind = Kind::Compaction {
            words: words.into(),
            failure: failure.map(Into::into),
            running,
            ahead: false,
        };
        item(id, run, Status::Done, kind)
    };
    let done = "Context compacted 37.3K \u{2192} 4.84K tokens";
    let items = vec![
        user("ask", "r1", "When did the fog come in?"),
        answer("said", "r1", "A little after four, from the east."),
        user("first", "r2", "/compact"),
        line("done", "r2", done, None, false),
        user("second", "r3", "/compact"),
        line(
            "failed",
            "r3",
            "Context compaction failed",
            Some("Too few messages to summarize."),
            false,
        ),
        user("third", "r4", "/compact"),
        line("going", "r4", "Compacting context", None, true),
    ];
    let runs = [
        ("r1", RunStatus::Completed),
        ("r2", RunStatus::Completed),
        ("r3", RunStatus::Completed),
        ("r4", RunStatus::Running),
    ];
    show(app, dark, thread_of(items, &runs));
}

fn waiting(app: &mut App, dark: bool, texts: &[&str]) {
    let items = vec![
        user("ask", "r1", "Make the fog signal start at once."),
        answer("first-words", "r1", "Reading how it decides when to start."),
    ];
    let mut thread = thread_of(items, &[("r1", RunStatus::Running)]);
    let queued = texts.iter().enumerate().map(|(at, text)| Queued {
        run: format!("r{}", at + 2),
        message: format!("m{}", at + 2),
        text: (*text).into(),
        attachments: Vec::new(),
        editable: true,
    });
    thread.queued = queued.collect::<Vec<_>>().into();
    show(app, dark, thread);
}

const NEXT: [&str; 4] = [
    "Then update the notes for the keeper.",
    "Run the tests for a clear night too.",
    "Say what changed in the manual.",
    "Open a pull request.",
];

/// More messages wait than are shown at once.
pub(crate) fn queue(app: &mut App, dark: bool) {
    waiting(app, dark, &NEXT);
}

/// One of them is being written anew in the message field.
pub(crate) fn queue_edit(app: &mut App) {
    waiting(app, false, &NEXT[..3]);
    if let Some(main) = app.main_mut() {
        main.edit_queued("r3");
    }
}

/// The same with two files, of which one is taken off.
pub(crate) fn queue_edit_files(app: &mut App) {
    waiting(app, false, &NEXT[..3]);
    let file = |id: &str| {
        json!({"type": "file", "id": id, "name": format!("{id}.txt"),
            "mimeType": "text/plain", "sizeBytes": 2048})
    };
    let Some(main) = app.main_mut() else {
        return;
    };
    if let Some(thread) = &mut main.view.thread {
        let thread = Arc::make_mut(thread);
        let mut queued = thread.queued.to_vec();
        for one in queued.iter_mut().filter(|one| one.run == "r3") {
            one.attachments = vec![file("tides"), file("lamps")];
        }
        thread.queued = queued.into();
    }
    main.edit_queued("r3");
    main.toggle_edited_attachment("lamps");
}

/// A turn that was stopped, with nothing written: the button beside the field resumes. With
/// `held` the messages of its queue wait for that too.
pub(crate) fn resumable(app: &mut App, dark: bool, held: bool) {
    let mut items = vec![
        user("ask", "r1", "Make the fog signal start at once."),
        answer("first-words", "r1", "Reading how it decides when to start."),
    ];
    let kind = Kind::Stopped("Stopped by user".into());
    items.push(item("stopped", "r1", Status::Done, kind));
    let mut thread = thread_of(items, &[("r1", RunStatus::Interrupted)]);
    if held {
        let queued = NEXT[..2].iter().enumerate().map(|(at, text)| Queued {
            run: format!("r{}", at + 2),
            message: String::new(),
            text: (*text).into(),
            attachments: Vec::new(),
            editable: true,
        });
        thread.queued = queued.collect::<Vec<_>>().into();
    }
    thread.continuation = Some(Continuation {
        run: Some("r1".into()),
        held,
    });
    show(app, dark, thread);
}

/// Changes the list's row of the thread that is shown.
fn row(main: &mut Main, change: impl FnOnce(&mut ThreadRow)) {
    let shell = Arc::make_mut(&mut main.view.shell);
    if let Some(row) = shell.threads.iter_mut().find(|row| row.id == "t1") {
        change(Arc::make_mut(row));
    }
}

/// A thread that Codex has worked in, for `/feedback`.
pub(crate) fn codex(app: &mut App, dark: bool) {
    codex_says(app, dark, "It now starts with the first reading.");
}

/// The same where the agent's answer is `words`.
pub(crate) fn codex_says(app: &mut App, dark: bool, words: &str) {
    let items = vec![
        user("ask", "r1", "Make the fog signal start at once."),
        answer("first-words", "r1", words),
    ];
    let mut thread = thread_of(items, &[("r1", RunStatus::Completed)]);
    thread.rewind = Arc::new(Facts {
        thread: ThreadRecord {
            active_provider_thread_id: Some("agent-1".into()),
            ..ThreadRecord::default()
        },
        ..Facts::default()
    });
    show(app, dark, thread);
    let Some(main) = app.main_mut() else { return };
    let Some((account, _)) = main.usage_account() else {
        return;
    };
    let mut config = main.server_config().value().clone();
    let codex = json!({"instanceId": account, "driver": "codex"});
    match config["providers"].as_array_mut() {
        Some(providers) => {
            match providers
                .iter_mut()
                .find(|one| one["instanceId"] == codex["instanceId"])
            {
                Some(one) => one["driver"] = "codex".into(),
                None => providers.push(codex),
            }
        }
        None => config["providers"] = json!([codex]),
    }
    main.set_config(&config);
}

/// The "/" menu of a Codex thread, with the command's line as the server words it.
pub(crate) fn feedback_menu(app: &mut App, dark: bool) {
    codex(app, dark);
    let Some(main) = app.main_mut() else {
        return;
    };
    let mut config = main.server_config().value().clone();
    if let Some(providers) = config["providers"].as_array_mut() {
        for one in providers.iter_mut().filter(|one| one["driver"] == "codex") {
            one["slashCommands"] = serde_json::json!([{
                "name": "feedback",
                "description": "Send this thread and Codex logs to OpenAI",
                "input": {"hint": "Describe the issue (optional)"},
            }]);
        }
    }
    main.set_config(&config);
    main.draft = TextEdit::new("/");
    main.draft.focused = true;
    main.typed(NOW);
}

/// The notice of feedback that OpenAI has.
pub(crate) fn feedback_sent(app: &mut App, dark: bool) {
    codex(app, dark);
    if let Some(main) = app.main_mut() {
        main.show_feedback(Feedback::Sent(
            "0199f2c4-7b1e-7d2a-9c11-3a5e6f7b8c9d".to_owned(),
        ));
    }
}

/// The lines that offer something to do: a goal, a changed branch and a Stop left unanswered.
pub(crate) fn banners(app: &mut App, dark: bool) {
    let items = vec![
        user("ask", "r1", "Make the fog signal start at once."),
        answer("first-words", "r1", "Reading how it decides when to start."),
    ];
    let mut thread = thread_of(items, &[("r1", RunStatus::Running)]);
    thread.stop = Some(RunStop {
        run: "r1".into(),
        unresponsive: true,
        requested: Some(NOW - 42_000),
        background: false,
    });
    show(app, dark, thread);
    let Some(main) = app.main_mut() else { return };
    main.set_config(&json!({"environment": {"capabilities": {"threadForceStop": true}}}));
    row(main, |row| {
        row.branch = Some("fix/fog-horn".into());
        row.worktree = false;
        row.goal = Some(Arc::new(Goal {
            objective: "The signal starts within a second of the first reading".into(),
            status: "active".into(),
            tokens_used: Some(48_000),
            time_used_seconds: Some(312),
            ..Goal::default()
        }));
    });
    main.draft
        .replace_text("Run the tests for a clear night too.");
}

/// A usage limit ended the last turn, with everything a server says of it: the pause, the
/// refusal and the run's error beside the limit itself. The turn goes through the client, which
/// leaves out what only says the limit again.
pub(crate) fn limited(app: &mut App, dark: bool) {
    let said = "Claude API rate limit reached. Try again later.";
    let one = |id: &str, ordinal: i64, kind: &str, more: serde_json::Value| {
        let mut one = json!({"id": id, "type": kind, "runId": "r1", "nodeId": "node",
            "providerTurnId": "turn", "ordinal": ordinal, "status": "completed"});
        if let (Some(one), serde_json::Value::Object(more)) = (one.as_object_mut(), more) {
            one.extend(more);
        }
        one
    };
    let turn = [
        one(
            "ask",
            1,
            "user_message",
            json!({"text": "Make the fog signal start at once."}),
        ),
        one(
            "first-words",
            2,
            "assistant_message",
            json!({"text":
            "Reading how it decides when to start."}),
        ),
        one(
            "paused",
            3,
            "system_notice",
            json!({"level": "warning", "message":
            "Claude usage limit reached. This turn is paused.",
            "nativeItemRef": {"driver": "claudeAgent", "nativeId": "usage-limit:turn:5h"}}),
        ),
        one(
            "refused",
            4,
            "error",
            json!({"status": "failed",
            "failure": {"class": "usage_limit", "message": said}}),
        ),
    ];
    let rows: Vec<_> = (turn.iter())
        .map(|item| json!({"position": 0, "visibility": "local", "item": item}))
        .collect();
    let snapshot = json!({"kind": "snapshot", "snapshotSequence": 1, "projection": {
        "runs": [{"id": "r1", "ordinal": 1, "status": "failed", "rootNodeId": "node"}],
        "turnItems": turn, "visibleTurnItems": rows}});
    let mut fold = ThreadFold::new("t1");
    let read = serde_json::from_value(snapshot).ok();
    let read = read.is_some_and(|snapshot| fold.apply(snapshot).is_ok());
    debug_assert!(read, "the made-up turn is one the client reads");
    let items = fold.view().items.to_vec();
    let mut thread = thread_of(items, &[("r1", RunStatus::Failed)]);
    // As the client marks the run the thread stands at the limit with.
    let runs = thread.runs.iter().map(|run| RunTimes {
        limited: true,
        ..run.clone()
    });
    thread.runs = runs.collect();
    show(app, dark, thread);
    let Some(main) = app.main_mut() else { return };
    row(main, |row| {
        row.error = Some(said.into());
        row.limited = Some(Arc::new(Limited {
            run: "r1".into(),
            reset_at: Some("2026-12-21T14:05:00.000Z".into()),
            stopped: NOW - 2_000,
            ..Limited::default()
        }));
    });
}
