//! The whole path: pair, open a thread, send, see the answer, stop.

use std::time::{Duration, Instant};

use rune::{Env, Key, KeyEvent, Mods, Runtime};
use talia_native::app::conversation::{Loaded, Opened};
use talia_native::app::{App, Main, Screen};
use talia_native::{SIZE, host_with};
use talia_native_client::Store;
use talia_native_client::send::Picture;
use talia_native_client::shell::Access;
use talia_native_client::thread::{Kind, RunStatus, ToolKind};
use talia_native_client::time::Millis;
use talia_native_testing::{Home, PATIENCE, Server, call};

use crate::{FRAME, enter};

/// One white point.
pub(crate) const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\xc4\x89\0\0\0\rIDATx\x9cc\xf8\xff\xff\xff\x7f\0\t\xfb\x03\xfd*\x86\xe3\x8a\0\0\0\0IEND\xaeB`\x82";

pub(crate) fn now() -> Millis {
    talia_native::clock()
}

/// Draws as a screen would until `done`. The server needs real time for its part.
pub(crate) fn until(runtime: &mut Runtime<App>, what: &str, done: impl Fn(&Runtime<App>) -> bool) {
    until_within(runtime, PATIENCE, what, done);
}

pub(crate) fn until_within(
    runtime: &mut Runtime<App>,
    patience: Duration,
    what: &str,
    done: impl Fn(&Runtime<App>) -> bool,
) {
    let start = Instant::now();
    while !done(runtime) {
        assert!(
            start.elapsed() < patience,
            "{what} did not happen. {}",
            state_of(runtime)
        );
        runtime.frame(FRAME);
        crate::still::watch(runtime);
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// What a wait that failed is read from.
fn state_of(runtime: &Runtime<App>) -> String {
    let Some(main) = runtime.state.main() else {
        return "The app is not connected.".into();
    };
    let thread = main.thread().map(|thread| {
        let items: Vec<_> = { thread.items.iter() }.map(|item| &item.kind).collect();
        format!("{items:?}, queued {:?}", thread.queued)
    });
    let shown = { runtime.elements().into_iter() }
        .filter_map(|element| element.accessible_name)
        .collect::<Vec<_>>();
    format!(
        "Notice {:?}, {:?}, running {}, open {:?}: {thread:?}. On the screen: {shown:?}",
        main.notice,
        main.view.connection,
        main.is_running(),
        main.thread_id(),
    )
}

pub(crate) fn has_answer(runtime: &Runtime<App>, wanted: &str) -> bool {
    let thread = runtime.state.main().and_then(|main| main.thread());
    thread.is_some_and(|thread| {
        let mut texts = { thread.items.iter() }.filter_map(|item| match &item.kind {
            Kind::Assistant { text, .. } => Some(text.as_str()),
            _ => None,
        });
        texts.any(|text| text == wanted)
    })
}

#[test]
fn pair_send_read_and_stop() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store.clone(), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);

    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "pairing", |runtime| {
        if let Screen::Pairing(pairing) = &runtime.state.screen {
            let refused = matches!(pairing.phase, talia_native::app::Phase::Refused(_));
            assert!(!refused, "{:?}", pairing.phase);
        }
        runtime.state.main().is_some()
    });
    until(&mut runtime, "it is saved", |_| store.load().is_some());

    // The only thread opens by itself.
    until(&mut runtime, "opening the thread", |runtime| {
        runtime
            .state
            .main()
            .is_some_and(|main| main.thread().is_some())
    });
    runtime.click("message");
    enter(&mut runtime, "Is the lamp on?");
    until(&mut runtime, "an answer", |runtime| {
        has_answer(runtime, "You said: Is the lamp on?")
    });
    until(&mut runtime, "the end of the turn", |runtime| {
        !runtime.state.main().is_some_and(|main| main.is_running())
    });

    enter(&mut runtime, "wait for me");
    until(&mut runtime, "a running turn", |runtime| {
        let main = runtime.state.main();
        let runs = main.is_some_and(|main| main.is_running() && main.works_since().is_some());
        runs && runtime.find("stop").is_some()
    });
    runtime.click("stop");
    until(&mut runtime, "a stopped turn", |runtime| {
        let main = runtime.state.main();
        let last = main.and_then(|main| main.thread()?.runs.last().map(|run| run.status));
        last == Some(RunStatus::Interrupted)
    });
    drop(runtime);
    tokio.block_on(server.kill());
}

/// The thread's row for the only command, once it is there.
pub(crate) fn command_of(runtime: &Runtime<App>) -> Option<String> {
    let thread = runtime.state.main()?.thread()?;
    let mut items = thread.items.iter();
    let command = items
        .find(|item| matches!(&item.kind, Kind::Tool(tool) if tool.kind == ToolKind::Command))?;
    Some(command.id.clone())
}

fn pending(runtime: &Runtime<App>) -> Option<String> {
    let main = runtime.state.main()?;
    Some(main.approvals().next()?.request.clone())
}

fn answered(runtime: &Runtime<App>, wanted: &str, times: usize) -> bool {
    let thread = runtime.state.main().and_then(|main| main.thread());
    thread.is_some_and(|thread| {
        let said = thread
            .items
            .iter()
            .filter(|item| matches!(&item.kind, Kind::Assistant { text, .. } if text == wanted));
        said.count() == times
    })
}

#[test]
fn output_approvals_and_questions() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, session, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server
            .create_thread_in(&session, "one", "First thread", "approval-required")
            .await;
        let link = server.new_pairing_url(&session).await;
        (server, session, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "opening the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some())
    });

    // The command's output is not in the thread until its row is opened.
    runtime.click("message");
    enter(&mut runtime, "use a tool");
    until(&mut runtime, "the answer", |runtime| {
        answered(runtime, "It said hi.", 1)
    });
    until(&mut runtime, "the end of the turn", |runtime| {
        !runtime.state.main().is_some_and(|main| main.is_running())
    });
    // The work of a turn that is over is folded.
    until(&mut runtime, "the fold", |runtime| {
        runtime.find("fold").is_some()
    });
    runtime.click("fold");
    until(&mut runtime, "the command", |runtime| {
        command_of(runtime).is_some_and(|id| runtime.find(&format!("{id}/work")).is_some())
    });
    let command = command_of(&runtime).expect("a command");
    runtime.click(&format!("{command}/work"));
    until(&mut runtime, "its output", |runtime| {
        let main = runtime.state.main();
        let detail = main.and_then(|main| main.view.details.get(&command));
        detail.is_some_and(|detail| detail.output.text == "hi")
    });
    runtime.click(&format!("{command}/work"));

    // An approval pauses the turn; allowing it lets the agent go on.
    runtime.click("message");
    enter(&mut runtime, "need a permission");
    until(&mut runtime, "the card", |runtime| {
        pending(runtime).is_some() && runtime.find("approve").is_some()
    });
    until(&mut runtime, "the pause", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.is_running() && main.works_since().is_none())
    });
    crate::stands(&mut runtime);
    runtime.click("approve");
    until(&mut runtime, "the allowed turn", |runtime| {
        answered(runtime, "I was allowed to.", 1) && pending(runtime).is_none()
    });

    // A message while it waits declines it.
    runtime.click("message");
    enter(&mut runtime, "need a permission");
    until(&mut runtime, "the second card", |runtime| {
        pending(runtime).is_some()
    });
    runtime.click("message");
    enter(&mut runtime, "Better not");
    until(&mut runtime, "the refusal", |runtime| {
        answered(runtime, "I was not allowed to.", 1) && pending(runtime).is_none()
    });
    until(&mut runtime, "the end of that", |runtime| {
        !runtime.state.main().is_some_and(|main| main.is_running())
    });

    // Another device answers: the card goes.
    runtime.click("message");
    enter(&mut runtime, "need a permission");
    until(&mut runtime, "the third card", |runtime| {
        pending(runtime).is_some()
    });
    let request = pending(&runtime).expect("a request");
    let answer = serde_json::json!({
        "type": "runtime-request.respond", "commandId": "command-elsewhere",
        "threadId": "one", "requestId": request, "decision": "decline",
    });
    tokio.block_on(call(&session, "orchestration.dispatchCommand", &answer));
    until(&mut runtime, "the card to go", |runtime| {
        pending(runtime).is_none() && runtime.find("approve").is_none()
    });
    until(&mut runtime, "the end of that too", |runtime| {
        !runtime.state.main().is_some_and(|main| main.is_running())
    });

    // A question, answered by clicking.
    runtime.click("message");
    enter(&mut runtime, "wonder Which colour?");
    until(&mut runtime, "the question", |runtime| {
        runtime.find("choice:1").is_some()
    });
    crate::stands(&mut runtime);
    runtime.click("choice:1");
    until(&mut runtime, "the answer of the agent", |runtime| {
        answered(runtime, r#"They said: {"Which colour?":"Blue"}"#, 1)
    });
    assert!(runtime.find("question").is_none());
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn pictures_access_the_queue_and_branches() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let folder = home.path().join("project");
    std::fs::create_dir_all(&folder).expect("the project's folder");
    let git = |args: &[&str]| {
        let identity = ["-c", "user.name=A", "-c", "user.email=a@b.invalid"];
        let status = std::process::Command::new("git")
            .args(identity)
            .args(args)
            .current_dir(&folder)
            .env("HOME", home.path().join("home"))
            .status();
        assert!(status.is_ok_and(|status| status.success()), "git {args:?}");
    };
    git(&["init", "--quiet", "--initial-branch=main"]);
    git(&["commit", "--quiet", "--allow-empty", "--message=start"]);
    git(&["branch", "other"]);
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the models", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some() && !main.catalog().providers.is_empty())
    });

    // A picture is stored on the server and goes with the message, under the chosen access.
    let picture = Picture::new("lamp.png", PNG.to_vec()).expect("a picture");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.attach(picture);
        main.choose_access("approval-required");
    });
    runtime.click("message");
    enter(&mut runtime, "Look");
    until(&mut runtime, "the message with its picture", |runtime| {
        let main = runtime.state.main().expect("the main screen");
        assert_eq!(main.notice, None);
        let sent = main.thread().is_some_and(|thread| {
            thread
                .items
                .iter()
                .any(|item| matches!(&item.kind, Kind::User { attachments, .. } if attachments.len() == 1))
        });
        sent && main
            .thread_row()
            .is_some_and(|row| row.access == Access::Supervised)
    });
    until(&mut runtime, "the end of the turn", |runtime| {
        !runtime.state.main().is_some_and(|main| main.is_running())
    });
    // And comes back from the server to be shown with its message.
    until(&mut runtime, "the sent picture", |runtime| {
        let main = runtime.state.main().expect("the main screen");
        { main.sent_pictures().values() }.any(|one| matches!(one, Loaded::Ready(_)))
    });
    // A link to a file of the project reads it.
    std::fs::write(home.path().join("project/notes.txt"), "one\ntwo\n").expect("a file");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        assert!(main.open_link("notes.txt:2"));
    });
    until(&mut runtime, "the file", |runtime| {
        let main = runtime.state.main().expect("the main screen");
        let opened = main.opened_file("notes.txt");
        matches!(opened, Some(Opened::Ready { lines, .. }) if lines.len() == 2)
    });
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.close_surface("file:notes.txt");
    });

    // While a turn runs, Ctrl with Return queues; what waits is listed and can be removed.
    enter(&mut runtime, "wait for me");
    until(&mut runtime, "a running turn", |runtime| {
        runtime.state.main().is_some_and(Main::is_running)
    });
    for letter in "after that".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    let mut queue = KeyEvent::from(Key::Enter);
    queue.mods = Mods {
        cmd: true,
        ..Mods::NONE
    };
    runtime.key(queue);
    // The message before it is listed so too, until its own turn starts.
    let waiting = |runtime: &Runtime<App>| -> Vec<String> {
        let thread = runtime.state.main().and_then(|main| main.thread());
        let queued = thread.map(|thread| thread.queued.iter().map(|one| one.text.clone()));
        queued.map(Iterator::collect).unwrap_or_default()
    };
    until(&mut runtime, "the queued message", |runtime| {
        waiting(runtime) == ["after that"] && runtime.find("remove-queued").is_some()
    });
    runtime.click("remove-queued");
    until(&mut runtime, "its removal", |runtime| {
        waiting(runtime).is_empty()
    });
    runtime.click("stop");
    until(&mut runtime, "a stopped turn", |runtime| {
        !runtime.state.main().is_some_and(Main::is_running)
    });

    // Another branch is checked out in the thread's folder.
    until(&mut runtime, "the folder's branch", |runtime| {
        runtime.find("branch").is_some()
    });
    runtime.click("branch");
    until(&mut runtime, "the branches", |runtime| {
        let mut all = runtime.elements().into_iter();
        all.any(|one| one.key.as_deref() == Some("branch:other") && !one.disabled)
    });
    runtime.click("branch:other");
    until(&mut runtime, "the switch", |runtime| {
        let row = runtime.state.main().and_then(Main::thread_row);
        row.is_some_and(|row| row.branch.as_deref() == Some("other"))
    });
    let head = std::fs::read_to_string(folder.join(".git/HEAD")).expect("the repository");
    assert_eq!(head.trim(), "ref: refs/heads/other");
    drop(runtime);
    tokio.block_on(server.kill());
}

/// Stop pressed as soon as it is there, before the agent has begun.
#[test]
fn an_early_stop_is_not_lost() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the thread", |runtime| {
        runtime
            .state
            .main()
            .is_some_and(|main| main.thread().is_some())
    });
    for round in 0..8 {
        runtime.click("message");
        enter(&mut runtime, &format!("wait for me {round}"));
        until(&mut runtime, "the button", |runtime| {
            runtime.find("stop").is_some()
        });
        for _ in 0..round * 3 {
            runtime.frame(FRAME);
            std::thread::sleep(Duration::from_millis(5));
        }
        runtime.click("stop");
        until(
            &mut runtime,
            &format!("the end of turn {round}"),
            |runtime| !runtime.state.main().is_some_and(Main::is_running),
        );
    }
    drop(runtime);
    tokio.block_on(server.kill());
}
