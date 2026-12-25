//! A made-up thread (`scenes.rs`) with everything that can happen in one besides the agent's
//! work: what woke it, a thread it made, notices, a usage limit, and messages of others.

use std::sync::Arc;

use serde_json::{Value, json};
use talia_native_client::attached;
use talia_native_client::background::Wake;
use talia_native_client::events::{Author, Failure, Sender};
use talia_native_client::thread::{Item, Kind, RunStatus, Status, Steer, ThreadFold, ToolKind};
use talia_native_client::{Action, Event};

use crate::app::{App, Server};
use crate::scenes::{NOW, answer, answer_call, item, show, thread_of, tool};

fn sent(id: &str, run: &str, words: &str, author: Author, context: Value) -> Arc<Item> {
    let kind = Kind::User {
        steer: None,
        text: words.into(),
        attachments: Vec::new(),
        context,
        retried: false,
        author,
        fresh: false,
        script: None,
        switch: None,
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
        asks: None,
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

/// Messages that were sent with Markdown of their own, read as the web app reads a user's words.
pub(crate) fn markdown(app: &mut App, dark: bool) {
    let context = json!({"records": [
        {"kind": "mention", "contextId": "a", "path": "src/signal/horn_bell.rs"},
    ]});
    let first = "Look **at** this:\n\n- one [the site](https://example.com/a)\n- two `horn`\n\n\
                 ```rust\nfn horn() -> u8 {\n    2\n}\n```\nsay: Seen.";
    let second = "Use $tide-tables, not $nope, on [signal.rs](src/signal.rs).\n\n\
                  Read [horn_bell.rs](t3-context://v1/mention/a) in ~/tide/log, then (~/b.md).\n\
                  A new line stays <b>as typed</b>, and $x$ too.\n  \
                  two spaces before\n\n3. three\n5. five";
    let items = vec![
        sent("first", "r1", first, Author::You, Value::Null),
        answer("answer", "r1", "Seen."),
        sent("second", "r2", second, Author::You, context),
        answer("again", "r2", "Seen."),
    ];
    let runs = [("r1", RunStatus::Completed), ("r2", RunStatus::Completed)];
    show(app, dark, thread_of(items, &runs));
}

/// An answer that names a skill, quotes an answer and links a workflow run.
pub(crate) fn answered(app: &mut App, dark: bool) {
    let said = "Run $tide-tables first, not $nope.\n\n\
                [Assistant quote](t3-citation://v1/environment/t1/message-source?text=low%20water\
                &start=0&end=9&prefix=&suffix=)\n\n\
                See [the tide run](/workflows?env=environment&run=run-7).";
    let items = vec![
        sent("first", "r1", "Which tables?", Author::You, Value::Null),
        answer("answer", "r1", said),
    ];
    show(app, dark, thread_of(items, &[("r1", RunStatus::Completed)]));
    if let Some(main) = app.main_mut() {
        main.quotes.environment = "environment".to_owned();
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

/// Messages that did not come to their end, as the server's turn items say it, after a stop and
/// after a failure. Read by the client, not built by hand: the words come from their statuses.
pub(crate) fn endings(app: &mut App, dark: bool) {
    let one = |id: &str, ordinal: i64, run: &str, kind: &str, status: &str, words: &str| {
        let steer = ["read", "lost", "late", "replaced"].contains(&id);
        json!({"id": id, "type": kind, "runId": run, "nodeId": "node", "ordinal": ordinal,
            "status": status, "text": words, "inputIntent": steer.then_some("steer")})
    };
    let turns = [
        one(
            "ask",
            1,
            "r1",
            "user_message",
            "completed",
            "Draw the buoys.",
        ),
        one(
            "half",
            2,
            "r1",
            "assistant_message",
            "interrupted",
            "The north bank",
        ),
        one(
            "read",
            3,
            "r1",
            "user_message",
            "completed",
            "Keep them off the land.",
        ),
        one(
            "lost",
            4,
            "r1",
            "user_message",
            "cancelled",
            "And mark the wreck.",
        ),
        one(
            "late",
            5,
            "r1",
            "user_message",
            "cancelled",
            "Number them too.",
        ),
        one(
            "replaced",
            6,
            "r1",
            "user_message",
            "superseded",
            "Count them twice.",
        ),
        one(
            "cut",
            7,
            "r1",
            "assistant_message",
            "interrupted",
            "The south bank",
        ),
        one("again", 8, "r2", "user_message", "failed", "Go on."),
        one("broke", 9, "r2", "assistant_message", "failed", "The east"),
    ];
    let rows: Vec<_> = (turns.iter())
        .map(|item| json!({"position": 0, "visibility": "local", "item": item}))
        .collect();
    let snapshot = json!({"kind": "snapshot", "snapshotSequence": 1, "projection": {
        "runs": [{"id": "r1", "ordinal": 1, "status": "interrupted", "rootNodeId": "node"},
            {"id": "r2", "ordinal": 2, "status": "failed", "rootNodeId": "node"}],
        "turnItems": turns, "visibleTurnItems": rows}});
    let mut fold = ThreadFold::new("t1");
    let read = serde_json::from_value(snapshot).ok();
    let read = read.is_some_and(|snapshot| fold.apply(snapshot).is_ok());
    debug_assert!(read, "the made-up turns are ones the client reads");
    let items = fold.view().items.to_vec();
    let runs = [("r1", RunStatus::Interrupted), ("r2", RunStatus::Failed)];
    show(app, dark, thread_of(items, &runs));
    // The reply that was broken off is under the line of its turn.
    if let Some(main) = app.main_mut() {
        main.toggle("turn-fold:r1");
    }
}

/// A turn at work that messages were sent into: two read, one the agent has not come to.
pub(crate) fn steer(app: &mut App, dark: bool) {
    let steered = |id: &str, words: &str, author, how, status| {
        let mut item = sent(id, "r1", words, author, Value::Null);
        let held = Arc::make_mut(&mut item);
        held.status = status;
        if let Kind::User { steer, .. } = &mut held.kind {
            *steer = Some(how);
        }
        item
    };
    let drawing = tool(ToolKind::Command, "Ran command", "scripts/draw-buoys north");
    let items = vec![
        sent("ask", "r1", "Draw the buoys.", Author::You, Value::Null),
        answer("first", "r1", "The north bank first."),
        steered(
            "land",
            "Keep them off the land.",
            Author::You,
            Steer::Sent,
            Status::Done,
        ),
        steered(
            "wreck",
            "And mark the wreck.",
            Author::You,
            Steer::Promoted,
            Status::Done,
        ),
        answer("second", "r1", "Both noted."),
        steered(
            "guest",
            "Can the horn start a minute earlier?",
            Author::Guest("Ada".into()),
            Steer::Sent,
            Status::Done,
        ),
        item("drawing", "r1", Status::Running, Kind::Tool(drawing)),
        steered(
            "numbers",
            "Number them too.",
            Author::You,
            Steer::Sent,
            Status::Running,
        ),
    ];
    let thread = thread_of(items, &[("r1", RunStatus::Running)]);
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

/// Two messages by which the fold goes by height and not by typed lines: twelve headings, which are
/// tall, and one line of 1100 letters, which is not.
pub(crate) fn tall(app: &mut App, dark: bool) {
    let headings = (1..=12)
        .map(|buoy| format!("# Buoy {buoy}"))
        .collect::<Vec<_>>()
        .join("\n");
    let line = "Check the lamp against the chart. ".repeat(32);
    let items = vec![
        sent("headings", "r1", &headings, Author::You, Value::Null),
        sent("one-line", "r1", line.trim(), Author::You, Value::Null),
    ];
    let runs = [("r1", RunStatus::Completed)];
    show(app, dark, thread_of(items, &runs));
}

/// A message with more files than are shown at once, and one that only names one in its words.
pub(crate) fn files(app: &mut App, dark: bool) {
    let file = |id: &str, name: &str, size: u64| json!({"type": "file", "id": id, "name": name, "sizeBytes": size});
    let mut pasted = file("f2", "pasted-text.txt", 6_100);
    pasted["source"] = json!({"_tag": "pasted-text"});
    let many = vec![
        file("f1", "tide-notes.md", 2_400),
        pasted,
        file("f3", "soundings.csv", 48_000),
        file("f4", "chart.pdf", 910_000),
        file("f5", "log", 120),
    ];
    let context = json!({"records": [
        {"kind": "file", "contextId": "a", "attachmentId": "f1", "name": "tide-notes.md"},
        {"kind": "file", "contextId": "b", "attachmentId": "gone", "name": "old-chart.pdf"},
    ]});
    let ask = "Check [tide-notes.md](t3-context://v1/file/a) against \
               [old-chart.pdf](t3-context://v1/file/b).";
    let mut items = vec![
        sent("files", "r1", ask, Author::You, context),
        answer("answer", "r1", "The notes and the soundings agree."),
    ];
    if let Kind::User { attachments, .. } = &mut Arc::make_mut(&mut items[0]).kind {
        *attachments = many;
    }
    show(app, dark, thread_of(items, &[("r1", RunStatus::Completed)]));
}

/// One of those files in the panel.
pub(crate) fn file_open(app: &mut App, dark: bool) {
    files(app, dark);
    let Some(main) = app.main_mut() else {
        return;
    };
    main.open_attachment("f1", "tide-notes.md");
    answer_call(
        main,
        "assets.createUrl",
        json!({"relativeUrl": "/api/assets/notes/notes.md"}),
    );
    let number = match &main.server {
        Server::Scripted(actions) => actions.iter().rev().find_map(|action| match action {
            Action::Fetch { number, .. } => Some(*number),
            _ => None,
        }),
        Server::Live(_) => None,
    };
    if let Some(number) = number {
        let notes = b"# Tides\n\n- High water **04:12**\n- Low water 10:31\n";
        let file = Ok(attached::File {
            bytes: Arc::from(&notes[..]),
            decoded: None,
        });
        main.heard(Event::Fetched { number, file });
    }
}
