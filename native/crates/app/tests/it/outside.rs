//! Opening from outside: a folder, a web page and links to threads, on the real server. The
//! hand-over of a second start is tried in the client crate (`outside/socket.rs`).

use rune::{Env, Runtime};
use talia_native::app::App;
use talia_native::app::right::Surface;
use talia_native::{SIZE, host_with};
use talia_native_client::Store;
use talia_native_testing::{Home, PROJECT, Server};

use crate::server::{now, until};
use crate::{FRAME, enter, settle};

fn open(runtime: &mut Runtime<App>, target: &str) {
    let target = target.to_owned();
    runtime.update(|app, tx| {
        app.open_from_outside(target, tx).expect("taken");
    });
    settle(runtime);
}

/// Each message over the window with all its words.
fn alerts(runtime: &Runtime<App>) -> Vec<String> {
    let all = runtime.elements();
    let cards = { all.iter() }.filter(|one| one.role == "alert" && !one.exiting);
    cards
        .map(|card| {
            let under = format!("{}/", card.path);
            let words = { all.iter() }
                .filter(|one| one.path == card.path || one.path.starts_with(&under))
                .filter_map(|one| one.text.as_deref());
            words.collect::<Vec<_>>().join(" ")
        })
        .collect()
}

/// Waits for the new thread of the project with this title.
fn new_thread_of(runtime: &mut Runtime<App>, title: &str) {
    until(runtime, title, |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| {
            main.new_draft().is_some_and(|draft| {
                let mut projects = main.view.shell.projects.iter();
                projects.any(|one| one.id == draft.row.project_id && one.title == title)
            })
        })
    });
}

#[test]
fn a_folder_a_link_and_a_page_from_outside_on_the_real_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let browser = home.browser();
    let (server, session, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "thread-a", "The lamp").await;
        let link = server.new_pairing_url(&session).await;
        (server, session, link)
    });
    let folder = home.path().join("tower");
    std::fs::create_dir_all(&folder).expect("a folder");
    let host = host_with(Store::in_home(&home.path().join("home")), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);

    // A first start: asked before there is a server, done once its list is there. What was asked
    // for later comes after it, and no more than eight wait.
    open(&mut runtime, &folder.display().to_string());
    for _ in 0..7 {
        open(&mut runtime, &folder.display().to_string());
    }
    runtime.update(|app, tx| {
        let refused = app.open_from_outside("/".to_owned(), tx);
        assert!(refused.is_err(), "{refused:?}");
    });
    runtime.click("link");
    enter(&mut runtime, &link);
    new_thread_of(&mut runtime, "tower");
    until(&mut runtime, "all of them opened", |runtime| {
        runtime.state.outside_waiting() == 0
    });
    assert_eq!(alerts(&runtime), Vec::<String>::new());

    // A folder that is a project already is not added again.
    let project = home.path().join("project");
    open(&mut runtime, &format!("{}/", project.display()));
    until(&mut runtime, "the project's new thread", |runtime| {
        let draft = runtime.state.main().and_then(|main| main.new_draft());
        draft.is_some_and(|draft| draft.row.project_id == PROJECT)
    });
    let projects = runtime
        .state
        .main()
        .expect("a server")
        .view
        .shell
        .projects
        .len();
    assert_eq!(projects, 2);

    // The link "Copy link" makes.
    let copied = format!(
        "{}/threads/{}/thread-a",
        session.origin, session.environment_id
    );
    open(&mut runtime, &copied);
    until(&mut runtime, "the linked thread", |runtime| {
        let main = runtime.state.main().expect("a server");
        main.thread_id() == Some("thread-a")
    });

    for (target, title, words) in [
        ("t3-thread://v1/nothing", "link", "not in the list"),
        ("t3code://app/settings", "link", "not a link to a thread"),
        ("talia:x/../..", "link", "not a link to a thread"),
        ("/nowhere/at-all", "folder", "no such file"),
    ] {
        open(&mut runtime, target);
        let said = alerts(&runtime);
        let title = format!("Could not open the {title}");
        assert!(
            said.iter()
                .any(|one| one.contains(&title) && one.contains(words)),
            "{target}: {said:?}"
        );
        let main = runtime.state.main().expect("a server");
        assert_eq!(main.thread_id(), Some("thread-a"), "{target}");
    }

    if browser {
        let page = home.path().join("page.html");
        std::fs::write(&page, "<title>Lamp room</title><p>oil").expect("a page");
        open(&mut runtime, &page.display().to_string());
        until(
            &mut runtime,
            "the page in a new thread's browser",
            |runtime| {
                let main = runtime.state.main().expect("a server");
                let Some(Surface::Browser(tab)) = main.surface() else {
                    return false;
                };
                main.new_draft().is_some()
                    && main.browser_title(main.thread_id().unwrap_or_default(), tab) == "Lamp room"
                    && runtime.find("browser-address").is_some()
            },
        );
    } else {
        eprintln!("no chrome-headless-shell here: the page is not tried");
    }
    drop(server);
}
