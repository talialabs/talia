//! The client against the real server with a scripted `claude`.

mod glance;
mod tls;

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, LazyLock};

use talia_native_client::Script;
use talia_native_client::connection::State;
use talia_native_client::send::Outgoing;
use talia_native_client::shell::ProjectAction;
use talia_native_client::thread::{Item, Kind, Older, RunStatus, ThreadView};
use talia_native_client::{Action, Call, Client, Event, Follow, NOT_REACHED, News, Store, View};
use talia_native_testing::{Home, PATIENCE, Server};

const THREAD: &str = "thread-first";

/// Each of these starts a server, and the machine is shared.
static ONE_AT_A_TIME: LazyLock<tokio::sync::Mutex<()>> = LazyLock::new(tokio::sync::Mutex::default);

async fn until(client: &mut Client, what: &str, done: impl Fn(&View) -> bool) -> View {
    let mut last = None;
    let waited = tokio::time::timeout(
        PATIENCE,
        client.until(|view| {
            last = Some(view.clone());
            done(view)
        }),
    );
    match waited.await {
        Ok(Some(view)) => view,
        _ => panic!("{what}: {last:#?}"),
    }
}

fn thread(view: &View) -> Option<&ThreadView> {
    view.thread.as_deref().filter(|thread| thread.loaded)
}

fn said(item: &Item) -> Option<&str> {
    match &item.kind {
        Kind::Assistant { text, .. } => Some(text),
        _ => None,
    }
}

/// The last run is over and this was its answer.
fn answered(view: &View, answer: &str) -> bool {
    thread(view).is_some_and(|thread| {
        let over = { thread.runs.last() }.is_some_and(|run| run.status == RunStatus::Completed);
        over && thread.items.iter().rev().find_map(|item| said(item)) == Some(answer)
    })
}

fn send(client: &Client, text: &str) {
    client.act(Action::Send {
        thread: THREAD.to_owned(),
        message: Outgoing {
            text: text.to_owned(),
            ..Outgoing::default()
        },
    });
}

#[tokio::test]
async fn a_message_is_answered_and_a_turn_stopped() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let home = Home::new();
    let server = Server::start(&home, 0).await;
    let session = server.pair().await;
    server.create_project(&home, &session).await;
    server.create_thread(&session, THREAD, "First thread").await;

    // The session outlives the app.
    let store = Store::in_home(&home.path().join("home"));
    store.save(&session).expect("it is kept");
    let session = store.load().expect("it is there");

    let woken = Arc::new(AtomicU32::new(0));
    let count = Arc::clone(&woken);
    let mut client = Client::start(session, move || {
        count.fetch_add(1, Ordering::Relaxed);
    })
    .expect("a thread");
    let view = until(&mut client, "the list", |view| {
        view.shell.thread(THREAD).is_some()
    })
    .await;
    assert!(matches!(view.connection, State::Connected { .. }));
    let row = view.shell.thread(THREAD).expect("just seen");
    assert_eq!((&*row.title, &*row.project), ("First thread", "Lighthouse"));
    assert_eq!(row.model, "Opus 5.5");

    client.act(Action::Open(Some(THREAD.to_owned())));
    until(&mut client, "an empty thread", |view| {
        thread(view).is_some_and(|thread| thread.items.is_empty())
    })
    .await;

    send(&client, "use a tool please");
    let view = until(&mut client, "an answer after a tool", |view| {
        thread(view).is_some_and(|thread| {
            let over = { thread.runs.last() }.is_some_and(|run| run.status == RunStatus::Completed);
            over && thread.items.last().is_some_and(|item| said(item).is_some())
        })
    })
    .await;
    let items = &thread(&view).expect("just seen").items;
    assert!(matches!(&items[0].kind, Kind::User { text, .. } if text == "use a tool please"));
    let tool = items.iter().find_map(|item| match &item.kind {
        Kind::Tool(tool) => Some(tool),
        _ => None,
    });
    assert!(
        tool.is_some_and(|tool| !tool.subject.is_empty()),
        "{items:#?}"
    );

    send(&client, "wait for me");
    until(&mut client, "a running turn", |view| {
        let runs = view
            .shell
            .thread(THREAD)
            .is_some_and(|row| row.state.is_running());
        let works = thread(view).is_some_and(|thread| {
            thread
                .items
                .last()
                .is_some_and(|item| matches!(item.kind, Kind::Tool(_)))
        });
        runs && works
    })
    .await;
    client.act(Action::Stop {
        thread: THREAD.to_owned(),
    });
    until(&mut client, "a stopped turn", |view| {
        thread(view)
            .and_then(|thread| thread.runs.last())
            .is_some_and(|run| run.status == RunStatus::Interrupted)
            && !view
                .shell
                .thread(THREAD)
                .is_some_and(|row| row.state.is_running())
    })
    .await;
    // Nothing but that the server took the two messages.
    while let Some(event) = client.event() {
        assert!(matches!(event, Event::Sent { .. }), "{event:?}");
    }
    assert!(woken.load(Ordering::Relaxed) > 4);
}

#[tokio::test]
async fn a_restart_of_the_server_is_survived() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let home = Home::new();
    let server = Server::start(&home, 0).await;
    let session = server.pair().await;
    server.create_project(&home, &session).await;
    server.create_thread(&session, THREAD, "First thread").await;
    let mut client = Client::start(session, || {}).expect("a thread");
    client.act(Action::Open(Some(THREAD.to_owned())));
    until(&mut client, "the thread", |view| thread(view).is_some()).await;
    send(&client, "before");
    until(&mut client, "an answer", |view| {
        answered(view, "You said: before")
    })
    .await;

    let port = server.port();
    server.kill().await;
    until(&mut client, "a lost connection", |view| {
        matches!(view.connection, State::Waiting { .. })
    })
    .await;
    send(&client, "too early");
    // Its text comes back, because nobody took it.
    // Before it may stand that the server took the message of before the restart.
    let back = event(&mut client);
    let back = back.await;
    assert!(
        matches!(&back, Event::NotSent { message, .. } if message.text == "too early"),
        "{back:?}"
    );

    let _server = Server::start(&home, port).await;
    client.act(Action::RetryNow);
    until(&mut client, "a new connection", |view| {
        matches!(view.connection, State::Connected { .. })
    })
    .await;
    send(&client, "after");
    let view = until(&mut client, "an answer", |view| {
        answered(view, "You said: after")
    })
    .await;
    let texts: Vec<&str> = { thread(&view).expect("just seen").items.iter() }
        .filter_map(|item| said(item))
        .collect();
    assert_eq!(texts, ["You said: before", "You said: after"]);
}

#[tokio::test]
async fn older_turns_come_page_by_page() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let home = Home::new();
    let server = Server::start(&home, 0).await;
    let session = server.pair().await;
    server.create_project(&home, &session).await;
    server.create_thread(&session, THREAD, "First thread").await;
    let mut client = Client::start(session.clone(), || {}).expect("a thread");
    client.act(Action::Open(Some(THREAD.to_owned())));
    until(&mut client, "the thread", |view| thread(view).is_some()).await;
    for turn in 0..13 {
        send(&client, &format!("turn {turn}"));
        let answer = format!("You said: turn {turn}");
        until(&mut client, &answer, |view| answered(view, &answer)).await;
    }
    drop(client);

    // A client that comes later gets the end of the thread first.
    let mut client = Client::start(session, || {}).expect("a thread");
    client.act(Action::Open(Some(THREAD.to_owned())));
    let view = until(&mut client, "the end of it", |view| thread(view).is_some()).await;
    let first = thread(&view).expect("just seen");
    assert_eq!(first.older, Older::More);
    assert!(first.items.len() < 26, "{}", first.items.len());
    client.act(Action::LoadOlder);
    let view = until(&mut client, "all of it", |view| {
        thread(view).is_some_and(|thread| thread.older == Older::None)
    })
    .await;
    let texts: Vec<&str> = { thread(&view).expect("just seen").items.iter() }
        .filter_map(|item| said(item))
        .collect();
    let all: Vec<String> = (0..13)
        .map(|turn| format!("You said: turn {turn}"))
        .collect();
    assert_eq!(texts, all);
}

#[tokio::test]
async fn a_session_the_server_does_not_know_asks_to_pair_again() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let home = Home::new();
    let server = Server::start(&home, 0).await;
    let mut session = server.pair().await;
    session.token = "not one of this server".to_owned();
    let mut client = Client::start(session, || {}).expect("a thread");
    until(&mut client, "a refusal", |view| {
        matches!(
            view.connection,
            State::Blocked {
                pair_again: true,
                ..
            }
        )
    })
    .await;
}

fn git(folder: &std::path::Path, args: &[&str]) {
    let done = std::process::Command::new("git")
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
        ])
        .args(args)
        .current_dir(folder)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("git");
    assert!(done.status.success(), "{args:?}: {done:?}");
}

#[tokio::test]
async fn the_card_counts_against_the_base_and_runs_an_action() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let home = Home::new();
    let project = home.path().join("project");
    git(&project, &["init", "-q", "-b", "main"]);
    std::fs::write(project.join("a"), "one\n").expect("a file");
    git(&project, &["add", "a"]);
    git(&project, &["commit", "-qm", "first"]);
    git(&project, &["switch", "-qc", "feature"]);
    std::fs::write(project.join("a"), "two\nthree\n").expect("a file");
    git(&project, &["commit", "-qam", "second"]);

    let server = Server::start(&home, 0).await;
    let session = server.pair().await;
    server.create_project(&home, &session).await;
    server.create_thread(&session, THREAD, "First thread").await;
    let mut client = Client::start(session, || {}).expect("a thread");
    client.act(Action::Open(Some(THREAD.to_owned())));

    let view = until(&mut client, "the lines against main", |view| {
        { view.changes.as_ref() }.is_some_and(|changes| changes.insertions > 0)
    })
    .await;
    let changes = view.changes.expect("changes");
    assert_eq!(changes.base.as_deref(), Some("main"));
    assert_eq!((changes.insertions, changes.deletions), (2, 1));

    // An action is saved with the project, then run in the thread's folder.
    let row = view.shell.thread(THREAD).expect("the thread");
    let action = ProjectAction::new("Say", "echo from-the-action-$((40+2))", &row.actions);
    client.act(Action::SaveScripts {
        project: row.project_id.clone(),
        scripts: vec![action.raw.clone()],
    });
    let view = until(&mut client, "the action is listed", |view| {
        let row = view.shell.thread(THREAD);
        row.is_some_and(|row| row.actions.len() == 1)
    })
    .await;
    let row = view.shell.thread(THREAD).expect("the thread");
    client.act(Action::Run(Script {
        thread: THREAD.to_owned(),
        name: row.actions[0].name.clone(),
        command: row.actions[0].command.clone(),
        cwd: row.cwd.clone(),
        root: row.root.clone(),
        worktree: row.worktree,
    }));
    until(&mut client, "what the action printed", |view| {
        let run = view.run.as_ref();
        run.is_some_and(|run| run.detail.output.text.contains("from-the-action-42"))
    })
    .await;
    client.act(Action::CloseRun);
    until(&mut client, "it is put away", |view| view.run.is_none()).await;
}

/// The next event that is not about something else.
async fn event(client: &mut Client) -> Event {
    let waited = tokio::time::timeout(PATIENCE, async {
        loop {
            match client.event() {
                Some(Event::Sent { .. }) => {}
                Some(event) => return event,
                None => tokio::task::yield_now().await,
            }
        }
    });
    waited.await.expect("an event")
}

#[tokio::test]
async fn any_request_is_answered_and_a_stream_starts_again_after_a_restart() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let home = Home::new();
    let server = Server::start(&home, 0).await;
    let port = server.port();
    let session = server.pair().await;
    server.create_project(&home, &session).await;
    server.create_thread(&session, THREAD, "First thread").await;
    let mut client = Client::start(session, || {}).expect("a thread");

    // Before there is a connection nothing is done.
    let connected = |view: &View| matches!(view.connection, State::Connected { .. });
    until(&mut client, "the connection", connected).await;

    let rename = serde_json::json!({
        "type": "thread.metadata.update", "threadId": THREAD, "title": "Another name",
    });
    client.act(Action::Call {
        number: 1,
        call: Call::command(rename),
    });
    let Event::Answered {
        number: 1,
        answer: Ok(_),
    } = event(&mut client).await
    else {
        panic!("the command was refused");
    };
    until(&mut client, "the new name", |view| {
        { view.shell.thread(THREAD) }.is_some_and(|row| &*row.title == "Another name")
    })
    .await;

    client.act(Action::Call {
        number: 2,
        call: Call::read("no.suchMethod", serde_json::json!({})),
    });
    let refused = event(&mut client).await;
    let Event::Answered {
        number: 2,
        answer: Err(refusal),
    } = refused
    else {
        panic!("{refused:?}");
    };
    assert_ne!(refusal.tag, NOT_REACHED);

    client.act(Action::Follow {
        number: 3,
        follow: Follow::always("subscribeServerLifecycle", serde_json::json!({})),
    });
    let first = event(&mut client).await;
    assert!(
        matches!(&first, Event::Streamed { number: 3, news: News::Values(values) } if !values.is_empty()),
        "{first:?}"
    );

    server.kill().await;
    let _server = Server::start(&home, port).await;
    client.act(Action::RetryNow);
    // What the server said while it stopped may come before.
    let mut heard = Vec::new();
    while !heard.contains(&Event::Streamed {
        number: 3,
        news: News::Again,
    }) {
        heard.push(event(&mut client).await);
    }
    let after = event(&mut client).await;
    assert!(
        matches!(
            after,
            Event::Streamed {
                number: 3,
                news: News::Values(_)
            }
        ),
        "{after:?}"
    );
}

/// The agent shows a page with the server's own tool: it is a row of the thread, and its picture
/// comes from the route the app asks, with the session's token.
#[tokio::test]
async fn a_shown_page_is_a_row_whose_picture_comes_from_the_server() {
    use talia_native_client::attached::{Decoded, Source};

    let _turn = ONE_AT_A_TIME.lock().await;
    let home = Home::new();
    if !home.browser() {
        return;
    }
    let server = Server::start(&home, 0).await;
    let session = server.pair().await;
    server.create_project(&home, &session).await;
    server.create_thread(&session, THREAD, "First thread").await;
    let mut client = Client::start(session, || {}).expect("a thread");
    until(&mut client, "the list", |view| {
        view.shell.thread(THREAD).is_some()
    })
    .await;
    client.act(Action::Open(Some(THREAD.to_owned())));
    until(&mut client, "an empty thread", |view| {
        thread(view).is_some_and(|thread| thread.items.is_empty())
    })
    .await;
    send(
        &client,
        r#"call html_render {"html":"<p>Lamp hours</p>","title":"Lamp hours","height":200}"#,
    );
    let shown = |view: &View| {
        thread(view).and_then(|thread| {
            thread.items.iter().find_map(|item| match &item.kind {
                Kind::Page(page) => Some((**page).clone()),
                _ => None,
            })
        })
    };
    let view = until(&mut client, "the page", |view| shown(view).is_some()).await;
    let page = shown(&view).expect("just seen");
    assert_eq!((&*page.title, &*page.thread), ("Lamp hours", THREAD));

    fn size(png: &[u8]) -> Option<Decoded> {
        let number = |at: usize| Some(u32::from_be_bytes(png.get(at..at + 4)?.try_into().ok()?));
        let size = (number(16)?, number(20)?);
        Some(Decoded {
            natural: size,
            size,
            rgba: Vec::new(),
        })
    }
    client.act(Action::Fetch {
        number: 7,
        source: Source::Own(talia_native_client::html::picture_path(
            &page, 500, 2, true, 0x15_1515,
        )),
        decode: size,
    });
    let fetched = tokio::time::timeout(PATIENCE, async {
        loop {
            if let Some(Event::Fetched { number: 7, file }) = client.event() {
                return file;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("in time")
    .expect("a picture");
    assert_eq!(fetched.decoded.expect("a PNG").size.0, 1000);
}
