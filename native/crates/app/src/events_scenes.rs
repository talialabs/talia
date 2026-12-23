//! A made-up thread (`scenes.rs`) with everything that can happen in one besides the agent's
//! work: what woke it, a thread it made, notices, a usage limit, and messages of others.

use std::sync::Arc;

use serde_json::{Value, json};
use talia_native_client::background::Wake;
use talia_native_client::events::{Author, Failure, Sender};
use talia_native_client::thread::{Item, Kind, RunStatus, Status};

use crate::app::App;
use crate::scenes::{NOW, answer, item, show, thread_of};

fn sent(id: &str, run: &str, words: &str, author: Author, context: Value) -> Arc<Item> {
    let kind = Kind::User {
        text: words.into(),
        attachments: Vec::new(),
        context,
        retried: false,
        author,
        fresh: false,
        script: None,
    };
    item(id, run, Status::Done, kind)
}

fn woke(id: &str, run: &str, source: &str, outcome: &str, summary: &str) -> Arc<Item> {
    let mut wake = Wake::of(source, outcome, summary, None);
    if source == "subagent" {
        wake.child = Some("t4".into());
    }
    for pull in &mut wake.pulls {
        if pull.number == 12 {
            pull.detail = Some("- unit tests: failed\n  - the horn starts late".into());
        }
    }
    item(id, run, Status::Done, Kind::Wake(wake))
}

fn notice(id: &str, run: &str, words: &str, info: bool, count: u32) -> Arc<Item> {
    let kind = Kind::Notice {
        words: words.into(),
        info,
        count,
        title: None,
        sign_in: false,
    };
    item(id, run, Status::Done, kind)
}

fn made(id: &str, run: &str) -> Arc<Item> {
    let kind = Kind::Created {
        thread: "t2".into(),
        title: Some("Draw the buoys from the new chart".into()),
    };
    item(id, run, Status::Done, kind)
}

/// What a turn tells: notices, a thread it made, what woke the agent and a usage limit.
pub(crate) fn happened(app: &mut App, dark: bool) {
    let context = json!({"records": [
        {"kind": "mention", "contextId": "a", "path": "src/signal/horn.rs"},
        {"kind": "terminal", "contextId": "b", "terminalLabel": "Terminal 1",
         "lineStart": 4, "lineEnd": 5, "text": "test horn_starts ... FAILED\nleft: 2, right: 1"},
    ]});
    let ask = "Look at [horn.rs](t3-context://v1/mention/a) and \
               [Terminal 1 lines 4-5](t3-context://v1/terminal/b), then give the chart its own \
               thread.";
    let limit = Failure {
        label: "Usage limit reached".into(),
        detail: "You've hit your limit.".into(),
        failed: true,
        limit: true,
        reset_at: Some(NOW + 3 * 3_600_000),
        verify: None,
    };
    let items = vec![
        sent("ask", "r1", ask, Author::You, context),
        notice(
            "warn",
            "r1",
            "Failed to connect to linear-mcp right now.",
            false,
            3,
        ),
        made("made", "r1"),
        notice("info", "r1", "Skills were loaded again.", true, 1),
        answer(
            "answer",
            "r1",
            "The horn waits for two readings. The chart has its own thread now.",
        ),
        woke(
            "pulls",
            "r2",
            "monitor",
            "updated",
            "#12: checks failed; #13: merged",
        ),
        answer(
            "seen",
            "r2",
            "One check failed on #12; #13 is in the main branch.",
        ),
        woke(
            "child",
            "r3",
            "subagent",
            "completed",
            "Subagent \"Read the tide log\" finished",
        ),
        item("limit", "r3", Status::Failed, Kind::Error(limit)),
    ];
    let runs = [
        ("r1", RunStatus::Completed),
        ("r2", RunStatus::Completed),
        ("r3", RunStatus::Failed),
    ];
    show(app, dark, thread_of(items, &runs));
    if let Some(main) = app.main_mut() {
        main.toggle("pulls");
    }
}

/// A run whose workspace could not be made, and after it a turn that runs with two warnings.
pub(crate) fn running(app: &mut App, dark: bool) {
    let unprepared = Failure {
        label: "Workspace preparation failed".into(),
        detail: "The branch `buoys` is checked out in another worktree.".into(),
        failed: true,
        limit: false,
        reset_at: None,
        verify: None,
    };
    let warned = |id: &str, title: Option<&str>, words: &str| {
        let mut item = notice(id, "r2", words, false, 1);
        if let Kind::Notice { title: held, .. } = &mut Arc::make_mut(&mut item).kind {
            *held = title.map(str::to_owned);
        }
        item
    };
    let items = vec![
        sent("first", "r1", "Draw the buoys.", Author::You, Value::Null),
        item("unprepared", "r1", Status::Failed, Kind::Error(unprepared)),
        sent(
            "again",
            "r2",
            "Read the tide log.",
            Author::You,
            Value::Null,
        ),
        warned(
            "warn",
            Some("MCP server"),
            "Failed to connect to linear-mcp right now.",
        ),
        warned("slow", None, "The model answers slowly."),
    ];
    let runs = [("r1", RunStatus::Failed), ("r2", RunStatus::Running)];
    let mut thread = thread_of(items, &runs);
    let mut times = thread.runs.to_vec();
    times[0].retry_preparation = true;
    thread.runs = times.into();
    show(app, dark, thread);
}

/// Messages of others than the user here.
pub(crate) fn senders(app: &mut App, dark: bool) {
    let agent = Author::Agent(Sender {
        thread: Some("t2".into()),
        title: None,
        environment: None,
    });
    let long = (1..=24)
        .map(|line| format!("{line}. Check the lamp of buoy {line} against the chart."))
        .collect::<Vec<_>>()
        .join("\n");
    let mut fresh = sent(
        "fresh",
        "r3",
        "Start over: what is the fog limit?",
        Author::You,
        Value::Null,
    );
    if let Kind::User { fresh, .. } = &mut Arc::make_mut(&mut fresh).kind {
        *fresh = true;
    }
    let items = vec![
        sent(
            "move",
            "r0",
            "Go on.",
            Author::Moved(Some("elsewhere".into())),
            Value::Null,
        ),
        sent(
            "agent",
            "r1",
            "The buoys are drawn.\n\nTwo of them stand on land, please look at the chart.",
            agent,
            Value::Null,
        ),
        sent(
            "auto",
            "r2",
            "Nightly: tidy the tide tables\nDrop the rows older than a year.",
            Author::Automation(Some("nightly".into())),
            Value::Null,
        ),
        sent(
            "server",
            "r2",
            "Your pull request was merged.",
            Author::T3Code,
            Value::Null,
        ),
        sent(
            "guest",
            "r2",
            "Can the horn start a minute earlier?",
            Author::Guest("Ada".into()),
            Value::Null,
        ),
        fresh,
        sent("long", "r4", &long, Author::You, Value::Null),
    ];
    let runs = [("r4", RunStatus::Completed)];
    show(app, dark, thread_of(items, &runs));
    if let Some(main) = app.main_mut() {
        main.toggle("agent");
    }
}
