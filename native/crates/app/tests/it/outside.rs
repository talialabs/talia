//! Opening from outside: a folder, a web page and links to threads, on the real server, and what a
//! link from the system may do without being asked. The hand-over of a second start is tried in the
//! client crate (`outside/socket.rs`).

use std::cell::Cell;

use rune::{Env, Runtime};
use talia_native::app::right::Surface;
use talia_native::app::{App, Phase, Screen};
use talia_native::{SIZE, host_with};
use talia_native_client::Store;
use talia_native_client::time::Millis;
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
        ("t3code://app/settings", "link", "not a link the app opens"),
        ("talia:x/../..", "link", "not a link the app opens"),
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
                    && main.browser_title(tab) == "Lamp room"
                    && runtime.find("browser-address").is_some()
            },
        );
    } else {
        eprintln!("no chrome-headless-shell here: the page is not tried");
    }
    drop(server);
}

thread_local! {
    static LATER: Cell<Millis> = const { Cell::new(0) };
}

/// A clock that only the test moves, so that a press straight after a link is one.
fn standing() -> Millis {
    1_800_000_000_000 + LATER.get()
}

fn follow(runtime: &mut Runtime<App>, link: &str) -> bool {
    let link = link.to_owned();
    let mut taken = false;
    runtime.update(|app, tx| taken = app.open_link(link, tx).is_ok());
    until(runtime, "the link taken up", |runtime| {
        runtime.state.outside_waiting() == 0
    });
    settle(runtime);
    taken
}

/// The query value that says `text`.
fn query(text: &str) -> String {
    let bytes = text.bytes().map(|byte| match byte {
        b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' => char::from(byte).to_string(),
        _ => format!("%{byte:02X}"),
    });
    bytes.collect()
}

fn says(runtime: &Runtime<App>, words: &str) -> bool {
    let all = runtime.elements();
    let mut texts = { all.iter() }.filter(|one| !one.exiting);
    texts.any(|one| one.text.as_deref().is_some_and(|text| text.contains(words)))
}

/// Presses the button of the message that has one.
fn answer(runtime: &mut Runtime<App>) {
    let all = runtime.elements();
    let button = { all.iter() }
        .find(|one| !one.exiting && one.path.ends_with("/content/words/actions/action"))
        .map(|one| one.path.clone())
        .unwrap_or_else(|| {
            let notices = { all.iter() }.filter(|one| one.path.contains("notice"));
            let shown: Vec<_> = notices.map(|one| (&one.path, &one.text)).collect();
            panic!("no question: {shown:?}")
        });
    drop(all);
    runtime.click(&button);
    settle(runtime);
}

fn draft_words(runtime: &Runtime<App>) -> String {
    let main = runtime.state.main().expect("a server");
    main.draft_words()
}

#[test]
fn a_link_from_the_system_shows_and_asks() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (home, other) = (Home::new(), Home::new());
    let browser = home.browser();
    let serve = |home: &Home, thread: &'static str| {
        tokio.block_on(async {
            let server = Server::start(home, 0).await;
            let session = server.pair().await;
            server.create_project(home, &session).await;
            server.create_thread(&session, thread, "The lamp").await;
            let link = server.new_pairing_url(&session).await;
            (server, session, link)
        })
    };
    let (first, a, link_a) = serve(&home, "thread-a");
    let (second, _, link_b) = serve(&other, "thread-b");
    let host = host_with(Store::in_home(&home.path().join("home")), standing);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);

    // A pairing link fills the screen and nothing else.
    let pairing = format!("talia://pair?pairingUrl={}", query(&link_a));
    assert!(follow(&mut runtime, &pairing));
    let form = |runtime: &Runtime<App>| match &runtime.state.screen {
        Screen::Pairing(form) => (form.link.text.to_string(), form.phase == Phase::Editing),
        Screen::Main(_) => panic!("paired unasked"),
    };
    assert_eq!(form(&runtime), (link_a.clone(), true));
    assert!(says(&runtime, "A link filled this in"));
    // A press that was under way is not one on what the link wrote.
    runtime.click("connect");
    settle(&mut runtime);
    assert_eq!(form(&runtime), (link_a.clone(), true));
    // Another link does not take its place.
    let elsewhere = format!("talia://pair?pairingUrl={}", query(&link_b));
    assert!(!follow(&mut runtime, &elsewhere));
    assert_eq!(form(&runtime), (link_a.clone(), true));
    LATER.set(600);
    runtime.click("connect");
    until(&mut runtime, "the first server", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.view.shell.loaded && main.thread_id() == Some("thread-a"))
    });

    // No link opens a file or a folder.
    let projects = |runtime: &Runtime<App>| {
        let main = runtime.state.main().expect("a server");
        main.view.shell.projects.len()
    };
    let before = projects(&runtime);
    let folder = home.path().join("tower");
    std::fs::create_dir_all(&folder).expect("a folder");
    for link in [
        folder.display().to_string(),
        format!("file://{}", folder.display()),
    ] {
        follow(&mut runtime, &link);
        assert!(says(&runtime, "Could not open the link"), "{link}");
    }
    assert_eq!(projects(&runtime), before);

    // A prompt without a repository: a folder for it is asked about, and nothing is sent.
    assert!(follow(&mut runtime, "talia://new?prompt=Trim%20the%20wick"));
    assert!(says(&runtime, "Start a thread for a linked prompt?"));
    assert_eq!(projects(&runtime), before);
    // A second question does not take the first one's place.
    follow(&mut runtime, "talia://new?prompt=Another");
    assert!(says(&runtime, "Another link arrived"));
    answer(&mut runtime);
    until(&mut runtime, "the new thread with the prompt", |runtime| {
        let main = runtime.state.main().expect("a server");
        main.new_draft().is_some() && draft_words(runtime) == "Trim the wick"
    });
    assert!(says(&runtime, "Read it before you send."));

    // Over the words of a new thread too, and the answer leads back to it.
    let written = runtime.state.main().and_then(|main| main.thread_id());
    let written = written.map(str::to_owned).expect("the new thread");
    assert!(follow(&mut runtime, "talia://new?prompt=Fill%20the%20lamp"));
    assert!(says(&runtime, "This thread already has a draft."));
    assert_eq!(draft_words(&runtime), "Trim the wick");
    let plain = format!("talia://threads/{}/thread-a", a.environment_id);
    assert!(follow(&mut runtime, &plain));
    until(&mut runtime, "the other thread", |runtime| {
        let main = runtime.state.main().expect("a server");
        main.thread_id() == Some("thread-a")
    });
    answer(&mut runtime);
    let main = runtime.state.main().expect("a server");
    assert_eq!(main.thread_id(), Some(written.as_str()));
    assert_eq!(draft_words(&runtime), "Fill the lamp");

    // A prompt for a thread fills an empty field, and replaces words only on the person's word.
    let linked = format!("talia://threads/{}/thread-a", a.environment_id);
    assert!(follow(&mut runtime, &format!("{linked}?prompt=one")));
    until(&mut runtime, "the linked thread", |runtime| {
        draft_words(runtime) == "one"
    });
    assert!(follow(&mut runtime, &format!("{linked}?prompt=two")));
    assert!(says(&runtime, "This thread already has a draft."));
    assert_eq!(draft_words(&runtime), "one");
    answer(&mut runtime);
    assert_eq!(draft_words(&runtime), "two");
    let main = runtime.state.main().expect("a server");
    assert_eq!(main.thread_id(), Some("thread-a"));
    let thread = main.thread().expect("the thread");
    assert!(thread.items.is_empty(), "nothing was sent");

    // A web address is loaded only on the person's word.
    follow(&mut runtime, "http://127.0.0.1:9/lamp");
    let main = runtime.state.main().expect("a server");
    assert!(!matches!(main.surface(), Some(Surface::Browser(_))));
    if browser {
        assert!(says(&runtime, "Open a page of 127.0.0.1?"));
        answer(&mut runtime);
        until(&mut runtime, "the page", |runtime| {
            let main = runtime.state.main().expect("a server");
            matches!(main.surface(), Some(Surface::Browser(_)))
        });
    }

    // Another server is shown only on the person's word.
    runtime.click("environments");
    runtime.click("add-environment");
    runtime.click("link");
    enter(&mut runtime, &link_b);
    until(&mut runtime, "the second server", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread_id() == Some("thread-b"))
    });
    assert!(follow(&mut runtime, &linked));
    until(&mut runtime, "the question", |runtime| {
        says(runtime, "Switch servers?")
    });
    let main = runtime.state.main().expect("a server");
    assert_eq!(main.thread_id(), Some("thread-b"));
    answer(&mut runtime);
    until(&mut runtime, "the first server's thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread_id() == Some("thread-a"))
    });
    assert_eq!(runtime.state.outside_waiting(), 0);
    drop((first, second));
}
