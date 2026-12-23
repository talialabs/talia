//! The servers this app knows: adding one, switching, removing one, and one that cannot be reached.

use std::cell::Cell;

use rune::{Env, Key, KeyEvent, Runtime};
use talia_native::app::threads::Stage;
use talia_native::app::{App, Screen};
use talia_native::{SIZE, host_with};
use talia_native_client::Store;
use talia_native_client::connection::State as Connection;
use talia_native_client::time::Millis;
use talia_native_testing::{Home, Server};

use crate::server::{now, until};
use crate::{FRAME, enter, scene};

/// The open thread of the shown server.
fn open(runtime: &Runtime<App>) -> Option<&str> {
    let main = runtime.state.main()?;
    main.thread().map(|thread| thread.id.as_str())
}

fn write(runtime: &mut Runtime<App>, text: &str) {
    runtime.click("message");
    for letter in text.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
}

fn draft(runtime: &Runtime<App>) -> String {
    let main = runtime.state.main().expect("a server is shown");
    main.draft.text.to_string()
}

#[test]
fn two_servers_are_switched_between_and_removed() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second, own) = (Home::new(), Home::new(), Home::new());
    let serve = |home: &Home, thread: &'static str, title: &'static str| {
        tokio.block_on(async {
            let server = Server::start(home, 0).await;
            let session = server.pair().await;
            server.create_project(home, &session).await;
            server.create_thread(&session, thread, title).await;
            let link = server.new_pairing_url(&session).await;
            (server, link)
        })
    };
    let (a, link_a) = serve(&first, "one", "First thread");
    let (b, link_b) = serve(&second, "two", "Second thread");

    let store = Store::in_home(&own.path().join("home"));
    let host = host_with(store.clone(), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    assert!(runtime.find("cancel-pairing").is_none());
    runtime.click("link");
    enter(&mut runtime, &link_a);
    until(&mut runtime, "the first server", |runtime| {
        open(runtime) == Some("one")
    });
    let id_a = store.load().expect("a session").environment_id;
    write(&mut runtime, "half written");

    // Another one, from the list at the foot of the sidebar.
    runtime.click("environments");
    runtime.click("add-environment");
    assert!(matches!(runtime.state.screen, Screen::Pairing(_)));
    runtime.click("cancel-pairing");
    assert_eq!(open(&runtime), Some("one"));
    assert_eq!(draft(&runtime), "half written");
    runtime.click("environments");
    runtime.click("add-environment");
    runtime.click("link");
    enter(&mut runtime, &link_b);
    until(&mut runtime, "the second server", |runtime| {
        open(runtime) == Some("two")
    });
    let id_b = store.load().expect("a session").environment_id;
    assert_ne!(id_a, id_b);
    assert_eq!(store.machines().len(), 2);
    assert_eq!(draft(&runtime), "");

    // Back, to what was left there.
    runtime.click("environments");
    runtime.click(&format!("environment:{id_a}"));
    assert_eq!(open(&runtime), Some("one"));
    assert_eq!(draft(&runtime), "half written");
    assert!(runtime.state.machines.parked(&id_b).is_some());
    assert_eq!(store.load().expect("a session").environment_id, id_a);

    // The one that is not shown goes away, and the list says so.
    tokio.block_on(b.kill());
    until(&mut runtime, "the second server being gone", |runtime| {
        let kept = runtime.state.machines.parked(&id_b);
        kept.is_some_and(|main| matches!(main.view.connection, Connection::Waiting { .. }))
    });
    runtime.click("environments");
    runtime.click(&format!("environment:{id_b}"));
    // Shown again, it tries at once; then it says again that it cannot.
    until(&mut runtime, "what to do about it", |runtime| {
        runtime.find("retry").is_some() && runtime.find("pair-again").is_some()
    });
    runtime.click("environments");
    runtime.click(&format!("environment:{id_a}"));
    assert_eq!(open(&runtime), Some("one"));

    // It is forgotten only after the question.
    runtime.click("environments");
    runtime.click(&format!("remove-environment:{id_b}"));
    runtime.click("remove-cancel");
    assert_eq!(store.machines().len(), 2);
    runtime.click(&format!("remove-environment:{id_b}"));
    runtime.click("remove-confirm");
    assert_eq!(store.machines().len(), 1);
    assert!(runtime.state.machines.parked(&id_b).is_none());
    assert_eq!(open(&runtime), Some("one"));

    // The last one too: the first screen again, with nowhere to go back to.
    runtime.click(&format!("remove-environment:{id_a}"));
    runtime.click("remove-confirm");
    assert!(matches!(runtime.state.screen, Screen::Pairing(_)));
    assert!(runtime.find("cancel-pairing").is_none());
    assert_eq!(store.load(), None);
    drop(runtime);
    tokio.block_on(a.kill());
}

#[test]
fn the_list_offers_every_server_and_asks_before_it_forgets_one() {
    let mut runtime = scene("environments");
    for key in [
        "environments",
        "environment:workshop",
        "environment:laptop",
        "remove-environment:laptop",
        "add-environment",
    ] {
        assert!(runtime.find(key).is_some(), "{key}");
    }
    assert!(runtime.find("remove-confirm").is_none());
    runtime.click("remove-environment:laptop");
    assert!(runtime.find("remove-confirm").is_some());
}

thread_local! {
    static LATER: Cell<Millis> = const { Cell::new(0) };
}

/// A clock that stands until [`read`], so that how long a question stood is not up to the machine.
fn standing() -> Millis {
    1_800_000_000_000 + LATER.get()
}

/// Long enough to have read a question.
fn read() {
    LATER.set(LATER.get() + 600);
}

/// A real server with two threads, and what pairs with it.
fn serve_two(tokio: &tokio::runtime::Runtime, home: &Home) -> (Server, Vec<String>) {
    tokio.block_on(async {
        let server = Server::start(home, 0).await;
        let session = server.pair().await;
        server.create_project(home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        server.create_thread(&session, "two", "Second thread").await;
        let mut links = Vec::new();
        for _ in 0..4 {
            links.push(server.new_pairing_url(&session).await);
        }
        (server, links)
    })
}

/// Opens a thread of the shown server and waits for it.
fn show(runtime: &mut Runtime<App>, thread: &str) {
    runtime.update(|app, _| {
        if let Some(main) = app.main_mut() {
            main.open_thread(thread);
        }
    });
    until(runtime, "the thread", |runtime| {
        open(runtime) == Some(thread)
    });
}

fn attached(runtime: &Runtime<App>) -> (usize, usize) {
    let main = runtime.state.main().expect("a server is shown");
    (main.pictures().len(), main.files().len())
}

#[test]
fn pairing_again_loses_nothing_and_another_address_is_asked_about() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (home, own) = (Home::new(), Home::new());
    let (server, links) = serve_two(&tokio, &home);
    let chosen = own.path().join("notes.txt");
    std::fs::write(&chosen, "the lamp").expect("a file");

    let store = Store::in_home(&own.path().join("home"));
    let host = host_with(store.clone(), standing);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &links[0]);
    until(&mut runtime, "the server", |runtime| {
        open(runtime).is_some()
    });
    show(&mut runtime, "one");

    // Files chosen for a thread that is not open any more go nowhere.
    runtime.click("attach");
    show(&mut runtime, "two");
    runtime
        .resolve_file_dialog_files(Some(vec![chosen.clone()]))
        .expect("the chooser is open");
    runtime.frame(FRAME);
    assert_eq!(attached(&runtime), (0, 0));
    show(&mut runtime, "one");
    assert_eq!(attached(&runtime), (0, 0));
    runtime.click("attach");
    runtime
        .resolve_file_dialog_files(Some(vec![chosen]))
        .expect("the chooser is open");
    until(&mut runtime, "the file being sent", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.files().len() == 1 && main.files_ready())
    });
    write(&mut runtime, "half written");

    // The same server again: what was written for it is still there.
    runtime.click("environments");
    runtime.click("add-environment");
    runtime.click("link");
    enter(&mut runtime, &links[1]);
    until(&mut runtime, "the server again", |runtime| {
        open(runtime).is_some()
    });
    show(&mut runtime, "one");
    assert_eq!(draft(&runtime), "half written");
    assert_eq!(attached(&runtime), (0, 1));

    // Under another address it is given its place only after the question.
    let was = store.load().expect("a session").origin;
    runtime.click("environments");
    runtime.click("add-environment");
    for (link, answer) in [
        (&links[2], "replace-cancel"),
        (&links[3], "replace-confirm"),
    ] {
        let elsewhere = link.replace("127.0.0.1", "localhost");
        assert_ne!(&elsewhere, link);
        runtime.click("link");
        enter(&mut runtime, &elsewhere);
        until(&mut runtime, "the question", |runtime| {
            runtime.find("replace-confirm").is_some()
        });
        assert!(runtime.find("connect").is_none());
        assert!(runtime.find("cancel-pairing").is_none());
        // Neither the second press of a double click nor Enter answers it or throws it away.
        runtime.click("replace-confirm");
        runtime.click("replace-cancel");
        runtime.click("link");
        runtime.key(KeyEvent::from(Key::Enter));
        runtime.frame(FRAME);
        assert!(runtime.find("replace-confirm").is_some());
        assert_eq!(store.load().expect("a session").origin, was);
        read();
        runtime.click(answer);
    }
    let now = store.load().expect("a session").origin;
    assert!(now.starts_with("http://localhost:"), "{now}");
    assert_eq!(store.machines().len(), 1);
    until(&mut runtime, "the server at its new address", |runtime| {
        open(runtime).is_some()
    });
    show(&mut runtime, "one");
    assert_eq!(draft(&runtime), "half written");
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn a_new_thread_that_was_not_answered_is_not_sent_to_a_new_address() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (home, own) = (Home::new(), Home::new());
    let (server, links) = serve_two(&tokio, &home);

    let store = Store::in_home(&own.path().join("home"));
    let host = host_with(store.clone(), standing);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &links[0]);
    until(&mut runtime, "the server", |runtime| {
        open(runtime).is_some()
    });
    runtime.click("new-thread");
    until(&mut runtime, "the new thread's page", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| {
            let branches = main.new_draft().is_some_and(|draft| draft.refs.is_some());
            branches && main.selection().is_some_and(|one| !one.model.is_empty())
        })
    });
    // The field has the keyboard already.
    for letter in "start this".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    runtime.frame(FRAME);
    let thread = {
        let main = runtime.state.main().expect("a server is shown");
        main.new_draft().expect("a new thread").row.id.clone()
    };

    // Sent to a server that hangs and then goes: no answer comes, and it waits for a connection.
    let was = server.origin.clone();
    server.freeze();
    assert_eq!(draft(&runtime), "start this");
    assert_eq!(stage(&runtime), Some(Stage::Writing));
    runtime.update(|app, tx| {
        if let Some(main) = app.main_mut() {
            main.send(tx);
        }
    });
    let said = runtime.state.main().and_then(|main| main.notice.clone());
    assert_eq!(
        stage(&runtime),
        Some(Stage::Sending("start this".into())),
        "{said:?}"
    );
    tokio.block_on(server.kill());
    until(&mut runtime, "the server being gone", |runtime| {
        let main = runtime.state.main();
        let waits =
            main.is_some_and(|main| matches!(main.view.connection, Connection::Waiting { .. }));
        // The banner that offers it comes once the connection has been away for a moment.
        if waits && runtime.find("pair-again").is_none() {
            read();
        }
        waits && runtime.find("pair-again").is_some()
    });

    // It comes back at another address and is given its place.
    let server = tokio.block_on(Server::start(&home, 0));
    assert_ne!(server.origin, was);
    runtime.click("pair-again");
    runtime.click("link");
    enter(&mut runtime, &server.pairing_url);
    until(&mut runtime, "the question", |runtime| {
        runtime.find("replace-confirm").is_some()
    });
    read();
    runtime.click("replace-confirm");
    until(&mut runtime, "the server at its new address", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| {
            matches!(main.view.connection, Connection::Connected { .. }) && main.view.shell.loaded
        })
    });
    // The new thread is still the one that is open; the server has not got it.
    runtime.update(|app, _| {
        if let Some(main) = app.main_mut() {
            main.open_thread(&thread);
        }
    });
    runtime.frame(FRAME);
    assert_eq!(stage(&runtime), Some(Stage::Writing));
    assert_eq!(draft(&runtime), "start this");
    let main = runtime.state.main().expect("a server is shown");
    assert_eq!(main.view.shell.threads.len(), 2);
    drop(runtime);
    tokio.block_on(server.kill());
}

/// How far the new thread that is open is.
fn stage(runtime: &Runtime<App>) -> Option<Stage> {
    let main = runtime.state.main().expect("a server is shown");
    main.new_draft().map(|draft| draft.stage.clone())
}
