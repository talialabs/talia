//! Opening from outside: a folder, a web page and links to threads, on the real server, what a
//! link from the system may do without being asked, and `talia app`. The hand-over of a second start
//! is tried in the client crate (`outside/socket.rs`), the command's socket there too
//! (`outside/control.rs`).

use std::cell::Cell;
use std::io::{Read as _, Write as _};
use std::os::unix::net::UnixStream;
use std::sync::mpsc;

use rune::{Env, Key, Runtime};
use serde_json::{Value, json};
use talia_native::app::right::Surface;
use talia_native::app::settings::Page;
use talia_native::app::{App, Phase, Screen};
use talia_native::{SIZE, host_with};
use talia_native_client::Store;
use talia_native_client::outside::control::{self, Address};
use talia_native_client::preferences;
use talia_native_client::starts::pull;
use talia_native_client::time::Millis;
use talia_native_testing::{Home, PROJECT, Server, call};

use crate::server::{now, until};
use crate::{FRAME, enter, settle};

mod checkout;
mod real;
mod review;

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
        server
            .create_thread(&session, "put-away", "Old wicks")
            .await;
        let archive = json!({
            "type": "thread.archive", "commandId": "archive-one", "threadId": "put-away",
        });
        call(&session, "orchestration.dispatchCommand", &archive).await;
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

    // The link "Copy link" makes, also of an archived thread, which is in no list.
    for thread in ["put-away", "thread-a"] {
        let copied = format!(
            "{}/threads/{}/{thread}",
            session.origin, session.environment_id
        );
        open(&mut runtime, &copied);
        until(&mut runtime, "the linked thread", |runtime| {
            let main = runtime.state.main().expect("a server");
            main.thread_id() == Some(thread) && main.thread().is_some_and(|one| one.loaded)
        });
    }

    for (target, title, words) in [
        ("t3-thread://v1/nothing", "link", "no longer available"),
        ("t3code://app/settings", "link", "not a link the app opens"),
        ("talia:x/../..", "link", "not a link the app opens"),
        ("/nowhere/at-all", "folder", "no such file"),
    ] {
        open(&mut runtime, target);
        let title = format!("Could not open the {title}");
        until(&mut runtime, words, |runtime| {
            let said = alerts(runtime);
            { said.iter() }.any(|one| one.contains(&title) && one.contains(words))
        });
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

/// The person takes a moment to read: a clock that stands goes past the half second in which
/// nothing a link brought takes a press or a key.
fn rest(runtime: &mut Runtime<App>) {
    LATER.set(LATER.get() + 600);
    runtime.update(|_, _| ());
    settle(runtime);
}

/// Reads the question and presses the button of the message that has one.
fn answer(runtime: &mut Runtime<App>) {
    rest(runtime);
    press(runtime);
}

/// Presses it at once.
fn press(runtime: &mut Runtime<App>) {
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

    // A new thread that has words keeps them: the next prompt gets another, as "New thread" does.
    let written = runtime.state.main().and_then(|main| main.thread_id());
    let written = written.map(str::to_owned).expect("the new thread");
    assert!(follow(&mut runtime, "talia://new?prompt=Fill%20the%20lamp"));
    until(&mut runtime, "another new thread", |runtime| {
        let main = runtime.state.main().expect("a server");
        main.thread_id() != Some(written.as_str()) && draft_words(runtime) == "Fill the lamp"
    });
    runtime.update(|app, _| app.main_mut().expect("a server").open_thread(&written));
    settle(&mut runtime);
    assert_eq!(draft_words(&runtime), "Trim the wick");

    // A prompt for a thread fills an empty field, and replaces words only on the person's word.
    let linked = format!("talia://threads/{}/thread-a", a.environment_id);
    assert!(follow(&mut runtime, &format!("{linked}?prompt=one")));
    until(&mut runtime, "the linked thread", |runtime| {
        draft_words(runtime) == "one"
    });
    assert!(follow(&mut runtime, &format!("{linked}?prompt=two")));
    assert!(says(&runtime, "already has a draft."));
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

/// The app paired with a server whose one project is a checkout of `acme/lantern` on GitHub,
/// with a thread that shows its pull request 7 and another thread, which is open.
fn lantern(tokio: &tokio::runtime::Runtime, home: &Home) -> (Server, Runtime<App>) {
    let (server, runtime, _) = lantern_and_a_link(tokio, home);
    (server, runtime)
}

/// [`lantern`], with one more link to pair with the same server.
fn lantern_and_a_link(
    tokio: &tokio::runtime::Runtime,
    home: &Home,
) -> (Server, Runtime<App>, String) {
    let folder = home.path().join("project");
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["remote", "add", "origin", "git@github.com:acme/lantern.git"],
    ] {
        let done = std::process::Command::new("git")
            .args(args)
            .current_dir(&folder)
            .env("HOME", home.path().join("home"))
            .status();
        assert!(done.expect("git").success());
    }
    let (server, link, again) = tokio.block_on(async {
        let server = Server::start(home, 0).await;
        let session = server.pair().await;
        server.create_project(home, &session).await;
        server.create_thread(&session, "thread-a", "The lamp").await;
        server.create_thread(&session, "thread-b", "The wick").await;
        let seven = "https://github.com/acme/lantern/pull/7";
        let mut linked = pull::link("thread-a", seven).expect("a request");
        linked["commandId"] = "command-link".into();
        call(&session, "orchestration.dispatchCommand", &linked).await;
        let link = server.new_pairing_url(&session).await;
        let again = server.new_pairing_url(&session).await;
        (server, link, again)
    });
    let host = host_with(Store::in_home(&home.path().join("home")), standing);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    let pairing = format!("talia://pair?pairingUrl={}", query(&link));
    assert!(follow(&mut runtime, &pairing));
    rest(&mut runtime);
    runtime.click("connect");
    until(&mut runtime, "the project and the link", |runtime| {
        runtime.state.main().is_some_and(|main| {
            let shell = &main.view.shell;
            let known = { shell.projects.iter() }.any(|one| one.repository_identity.is_some());
            known
                && shell
                    .thread("thread-a")
                    .is_some_and(|row| !row.pulls.is_empty())
        })
    });
    runtime.update(|app, _| app.main_mut().expect("a server").open_thread("thread-b"));
    settle(&mut runtime);
    (server, runtime, again)
}

fn open_thread(runtime: &Runtime<App>) -> Option<String> {
    let main = runtime.state.main().expect("a server");
    main.thread_id().map(str::to_owned)
}

#[test]
fn a_pull_requests_web_address_opens_it_here() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, mut runtime) = lantern(&tokio, &home);
    let seven = "https://github.com/acme/lantern/pull/7";

    assert!(follow(&mut runtime, seven));
    let main = runtime.state.main().expect("a server");
    let chosen = main.pulls.chosen().map(|one| one.number);
    assert_eq!(chosen, Some(7));

    // Settings can say that these are pages like any other.
    runtime.update(|app, _| {
        let setting = preferences::setting("pullRequestLinksOpenInApp").expect("a setting");
        app.set_setting(setting, false.into());
        app.main_mut().expect("a server").open_thread("thread-b");
    });
    rest(&mut runtime);
    follow(&mut runtime, seven);
    assert_eq!(open_thread(&runtime).as_deref(), Some("thread-b"));
    if home.browser() {
        assert!(says(&runtime, "Open a page of github.com?"));
    }
    drop(server);
}

/// Presses the second button of the message that has two.
fn press_other(runtime: &mut Runtime<App>) {
    rest(runtime);
    let all = runtime.elements();
    let button = { all.iter() }
        .find(|one| !one.exiting && one.path.ends_with("/content/words/actions/other"))
        .map(|one| one.path.clone())
        .expect("a second button");
    drop(all);
    runtime.click(&button);
    settle(runtime);
}

#[test]
fn a_link_to_a_pull_request_shows_the_thread_or_asks() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, mut runtime) = lantern(&tokio, &home);

    // A thread that shows the request is opened, with the prompt.
    assert!(follow(
        &mut runtime,
        "talia://new?pr=acme%2Flantern%237&prompt=Look"
    ));
    assert_eq!(open_thread(&runtime).as_deref(), Some("thread-a"));
    assert_eq!(draft_words(&runtime), "Look");

    // None shows this one: the checkout is asked, and nothing is made before the press.
    assert!(follow(&mut runtime, "talia://new?pr=acme%2Flantern%238"));
    until(&mut runtime, "the question", |runtime| {
        says(runtime, "Check out acme/lantern#8?")
    });
    assert_eq!(open_thread(&runtime).as_deref(), Some("thread-a"));
    let drafting = |runtime: &Runtime<App>| {
        let main = runtime.state.main().expect("a server");
        main.new_draft().is_some()
    };
    assert!(!drafting(&runtime));
    answer(&mut runtime);
    // The server under test has no `gh`.
    until(&mut runtime, "the refused checkout", |runtime| {
        says(runtime, "Could not prepare the pull request checkout")
    });
    assert!(drafting(&runtime));

    // A repository that no project has: cloned or done without, on a press.
    assert!(follow(
        &mut runtime,
        "talia://new?repo=acme%2Ftower&prompt=Oil"
    ));
    assert!(says(&runtime, "You don't have acme/tower"));
    assert!(says(&runtime, "Clone acme/tower"));
    // The question names what would be cloned and where to.
    assert!(says(&runtime, "From https://github.com/acme/tower"));
    assert!(says(&runtime, "Into "));
    let projects = |runtime: &Runtime<App>| {
        let main = runtime.state.main().expect("a server");
        main.view.shell.projects.len()
    };
    assert_eq!(projects(&runtime), 1);
    press_other(&mut runtime);
    until(&mut runtime, "a thread without a project", |runtime| {
        draft_words(runtime) == "Oil"
    });
    assert!(follow(&mut runtime, "talia://new?pr=acme%2Ftower%233"));
    until(&mut runtime, "the offer", |runtime| {
        says(runtime, "You don't have acme/tower")
    });
    press_other(&mut runtime);
    until(&mut runtime, "the address in the field", |runtime| {
        draft_words(runtime) == "https://github.com/acme/tower/pull/3"
    });

    // A project that was put away is not brought back by a link: the repository is not here.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("a server");
        main.organize_project(PROJECT, "archived", true);
    });
    until(&mut runtime, "the project put away", |runtime| {
        put_away(runtime, PROJECT)
    });
    assert!(follow(
        &mut runtime,
        "talia://new?repo=acme%2Flantern&prompt=Trim"
    ));
    assert!(says(&runtime, "You don't have acme/lantern"));
    drop(server);
}

fn put_away(runtime: &Runtime<App>, project: &str) -> bool {
    let main = runtime.state.main().expect("a server");
    let mut projects = main.view.shell.projects.iter();
    projects.any(|one| one.id == project && one.archived)
}

/// A question that is carried to the screen that takes its place has no button left: what they
/// would act on is not there.
#[test]
fn a_question_that_outlives_its_screen_has_no_button_left() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, mut runtime, link) = lantern_and_a_link(&tokio, &home);
    assert!(follow(
        &mut runtime,
        "talia://new?repo=acme%2Ftower&prompt=Oil"
    ));
    assert!(says(&runtime, "You don't have acme/tower"));
    rest(&mut runtime);
    runtime.click("environments");
    runtime.click("add-environment");
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the server again", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.view.shell.loaded) && runtime.find("add-environment").is_none()
    });
    rest(&mut runtime);
    assert!(says(&runtime, "You don't have acme/tower"));
    let all = runtime.elements();
    let left: Vec<_> = { all.iter() }
        .filter(|one| !one.exiting && one.path.contains("/content/words/actions/"))
        .map(|one| one.path.clone())
        .collect();
    assert!(left.is_empty(), "{left:?}");
    drop(server);
}

/// What the command sends for a folder.
fn command(root: &str, platform: &str, id: &str) -> String {
    let request = serde_json::json!({
        "version": 1,
        "requestId": id,
        "type": "open-workspace",
        "workspaceRoot": root,
        "platform": platform,
    });
    format!("{request}\n")
}

#[test]
fn the_command_opens_a_folder_and_is_told_the_ids() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let folder = home.path().join("tower");
    std::fs::create_dir_all(&folder).expect("a folder");
    let host = host_with(Store::in_home(&home.path().join("home")), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the server", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.view.shell.loaded)
    });

    let temp = tempfile::tempdir_in("/tmp").expect("a folder");
    let directory = temp.path().join("d");
    let address = Address {
        socket: directory.join("a.sock"),
        directory,
    };
    let control = control::listen(address.clone()).expect("a socket");
    let (passed, asked) = mpsc::channel();
    std::thread::spawn(move || {
        control.serve(move |request, answer| drop(passed.send((request, answer))));
    });
    let send = |line: String| {
        let mut stream = UnixStream::connect(&address.socket).expect("a socket");
        stream.write_all(line.as_bytes()).expect("sent");
        stream
    };
    let system = if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    };
    // One command: what the app is told, and what the command reads.
    let run = |runtime: &mut Runtime<App>, line: String| -> Value {
        let mut stream = send(line);
        let (request, answer) = asked.recv().expect("taken");
        runtime.update(|app, tx| app.open_workspace(request, answer, tx));
        let reply = std::thread::spawn(move || {
            let mut reply = String::new();
            stream.read_to_string(&mut reply).expect("a reply");
            serde_json::from_str(&reply).expect("JSON")
        });
        until(runtime, "the command's answer", |_| reply.is_finished());
        reply.join().expect("read")
    };
    let projects = |runtime: &Runtime<App>| {
        let main = runtime.state.main().expect("a server");
        main.view.shell.projects.len()
    };
    let shown = |runtime: &Runtime<App>| {
        let draft = runtime.state.main().and_then(|main| main.new_draft());
        let draft = draft.expect("a new thread");
        (draft.row.project_id.clone(), draft.row.id.clone())
    };
    let ids = |reply: &Value| {
        assert_eq!(reply["ok"], true, "{reply}");
        let text = |key: &str| reply[key].as_str().expect("an id").to_owned();
        (text("projectId"), text("threadId"))
    };

    let path = folder.display().to_string();
    let added = run(&mut runtime, command(&path, system, "one"));
    assert_eq!(added["requestId"], "one");
    assert_eq!(ids(&added), shown(&runtime));
    assert_eq!(projects(&runtime), 2);

    // The folder of a project there is: its new thread, and no second project.
    let known = home.path().join("project").display().to_string();
    let known = run(&mut runtime, command(&known, system, "two"));
    assert_eq!(ids(&known).0, PROJECT);
    assert_eq!(ids(&known), shown(&runtime));
    assert_eq!(projects(&runtime), 2);
    let again = run(&mut runtime, command(&path, system, "three"));
    assert_eq!(ids(&again), ids(&added), "the thread not sent yet");

    // The folder of a project that was put away brings it back.
    let tower = ids(&added).0;
    runtime.update(|app, _| {
        let main = app.main_mut().expect("a server");
        main.organize_project(&tower, "archived", true);
    });
    until(&mut runtime, "the project put away", |runtime| {
        put_away(runtime, &tower)
    });
    let back = run(&mut runtime, command(&path, system, "back"));
    assert_eq!(ids(&back).0, tower);
    until(&mut runtime, "the project back", |runtime| {
        !put_away(runtime, &tower)
    });
    assert_eq!(projects(&runtime), 2);

    let refused = |reply: &Value, code: &str| {
        assert_eq!(reply["ok"], false, "{reply}");
        assert_eq!(reply["code"], code, "{reply}");
    };
    let nowhere = home.path().join("nowhere").display().to_string();
    let gone = run(&mut runtime, command(&nowhere, system, "four"));
    refused(&gone, "project-create-failed");
    assert!(!home.path().join("nowhere").exists());
    let relative = run(&mut runtime, command("tower", system, "five"));
    refused(&relative, "project-create-failed");
    // What the command prints is this app's own sentence, under its own name.
    assert_eq!(relative["message"], "talia could not add the project.");
    let other = if system == "linux" { "darwin" } else { "linux" };
    let foreign = run(&mut runtime, command(&path, other, "six"));
    refused(&foreign, "platform-mismatch");
    assert_eq!(projects(&runtime), 2);
    assert_eq!(shown(&runtime), ids(&added));

    // A command that went away is given nothing, also when the window only then comes to it.
    let late = home.path().join("late");
    std::fs::create_dir_all(&late).expect("a folder");
    let stream = send(command(&late.display().to_string(), system, "seven"));
    let (request, answer) = asked.recv().expect("taken");
    drop(stream);
    while !answer.gone() {
        std::thread::yield_now();
    }
    runtime.update(|app, tx| app.open_workspace(request, answer, tx));
    settle(&mut runtime);
    assert_eq!(runtime.state.outside_waiting(), 0);
    // What is asked next is done, so what went before it is not on the way.
    let last = run(&mut runtime, command(&path, system, "eight"));
    ids(&last);
    assert_eq!(projects(&runtime), 2);

    // Something half written in Settings: the command is told so at once, and the window asks.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("a server");
        main.open_settings(Page::Scheduled);
        main.new_task();
    });
    settle(&mut runtime);
    let asked_first = run(&mut runtime, command(&path, system, "nine"));
    refused(&asked_first, "thread-open-failed");
    let main = runtime.state.main().expect("a server");
    assert!(main.task_editor().is_some(), "the form stands");
    assert!(
        says(&runtime, "Leave Settings to open a folder?"),
        "{:?}",
        alerts(&runtime)
    );
    drop(server);
}

/// The link to pair that the system passes.
fn pairing_link(url: &str) -> String {
    let encoded = url.bytes().map(|byte| match byte {
        b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'.' | b'-' => char::from(byte).to_string(),
        other => format!("%{other:02X}"),
    });
    format!("talia://pair?pairingUrl={}", encoded.collect::<String>())
}

/// Nothing that comes from outside takes what is being written in Settings with it without asking.
#[test]
fn every_way_in_asks_before_it_takes_what_is_written_in_settings() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, link, pairing) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "thread-a", "The lamp").await;
        let link = server.new_pairing_url(&session).await;
        let pairing = server.new_pairing_url(&session).await;
        (server, link, pairing)
    });
    let folder = home.path().join("tower");
    std::fs::create_dir_all(&folder).expect("a folder");
    let host = host_with(Store::in_home(&home.path().join("home")), standing);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the server", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.view.shell.loaded && !main.server_config().value().is_null())
    });
    let writing = |runtime: &Runtime<App>| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.task_editor().is_some())
    };
    let write = |runtime: &mut Runtime<App>| {
        runtime.update(|app, _| {
            let main = app.main_mut().expect("a server");
            main.open_settings(Page::Scheduled);
            main.new_task();
        });
        settle(runtime);
    };
    // The form stands, and the question says what would be left for what.
    let asked = |runtime: &mut Runtime<App>, to: &str| {
        until(runtime, "it taken up", |runtime| {
            runtime.state.outside_waiting() == 0
        });
        assert!(writing(runtime), "the form stands: {to}");
        let title = format!("Leave Settings {to}?");
        assert!(says(runtime, &title), "{title}: {:?}", alerts(runtime));
    };

    // A folder on the command line.
    write(&mut runtime);
    assert!(writing(&runtime), "the form of a new task");
    open(&mut runtime, &folder.display().to_string());
    asked(&mut runtime, "to open a folder");
    answer(&mut runtime);
    new_thread_of(&mut runtime, "tower");
    assert!(!writing(&runtime));

    // A press on a notification.
    write(&mut runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("a server");
        main.open_told("thread-a");
    });
    settle(&mut runtime);
    asked(&mut runtime, "to open a thread");
    answer(&mut runtime);
    until(&mut runtime, "the thread", |runtime| {
        let main = runtime.state.main().expect("a server");
        main.thread_id() == Some("thread-a") && main.settings_page().is_none()
    });

    // The dialog of a project's action, which another thread would take down.
    runtime.update(|app, _| app.main_mut().expect("a server").toggle_new_action());
    settle(&mut runtime);
    let acting = |runtime: &Runtime<App>| {
        let main = runtime.state.main().expect("a server");
        main.action_form.is_some()
    };
    assert!(acting(&runtime));
    open(&mut runtime, &folder.display().to_string());
    until(&mut runtime, "the folder taken up", |runtime| {
        runtime.state.outside_waiting() == 0
    });
    assert!(acting(&runtime), "the dialog stands");
    assert!(
        says(&runtime, "Leave the project action to open a folder?"),
        "{:?}",
        alerts(&runtime)
    );
    answer(&mut runtime);
    new_thread_of(&mut runtime, "tower");

    // A pairing link, whose screen puts the server aside. It is asked once, also over the dialog.
    runtime.update(|app, _| app.main_mut().expect("a server").toggle_new_action());
    settle(&mut runtime);
    assert!(acting(&runtime));
    assert!(follow(&mut runtime, &pairing_link(&pairing)));
    settle(&mut runtime);
    assert!(acting(&runtime), "the dialog stands");
    assert!(
        says(&runtime, "Leave the project action to pair a server?"),
        "{:?}",
        alerts(&runtime)
    );
    answer(&mut runtime);
    until(
        &mut runtime,
        "the screen of the start",
        |runtime| matches!(&runtime.state.screen, Screen::Pairing(form) if form.link.text == pairing),
    );
    runtime.update(|app, tx| app.leave_pairing(tx));
    until(&mut runtime, "the server again", |runtime| {
        runtime.state.main().is_some()
    });
    write(&mut runtime);
    assert!(follow(&mut runtime, &pairing_link(&pairing)));
    asked(&mut runtime, "to pair a server");
    answer(&mut runtime);
    until(
        &mut runtime,
        "the screen of the start",
        |runtime| matches!(&runtime.state.screen, Screen::Pairing(form) if form.link.text == pairing),
    );
    drop(server);
}

/// Types into the field with this key, or into the one that has the keyboard.
fn type_in(runtime: &mut Runtime<App>, field: Option<&str>) {
    if let Some(field) = field {
        let all = runtime.elements();
        let path = { all.iter() }
            .map(|one| one.path.clone())
            .find(|path| path.contains(field))
            .unwrap_or_else(|| panic!("no field {field}"));
        drop(all);
        runtime.click(&path);
    }
    runtime.key(Key::Text("Horn".to_owned()).into());
    settle(runtime);
}

/// The thread of the pane with the keyboard.
fn thread_shown(runtime: &Runtime<App>) -> String {
    let main = runtime.state.main().expect("the main screen");
    main.thread_id().expect("a thread").to_owned()
}

/// A press on the notification of another thread, which it returns.
fn press_notification(runtime: &mut Runtime<App>) -> String {
    let main = runtime.state.main().expect("the main screen");
    let current = main.thread_id();
    let mut threads = main.view.shell.threads.iter();
    let other = threads.find(|row| Some(row.id.as_str()) != current);
    let other = other.expect("another thread").id.clone();
    runtime.update(|app, _| app.main_mut().expect("the main screen").open_told(&other));
    settle(runtime);
    other
}

/// What is typed beside Settings is asked about too: another thread takes down the commit dialog,
/// a card and the secret's dialog with the words in them.
#[test]
fn what_is_typed_in_a_thread_is_asked_about_before_another_is_shown() {
    let asked_then_left = |runtime: &mut Runtime<App>, place: &str| {
        let before = thread_shown(runtime);
        let other = press_notification(runtime);
        let title = format!("Leave {place} to open a thread?");
        assert!(says(runtime, &title), "{title}: {:?}", alerts(runtime));
        assert_eq!(thread_shown(runtime), before, "nothing moved: {place}");
        answer(runtime);
        assert_eq!(thread_shown(runtime), other, "{place}");
    };

    // The message of a commit.
    let mut runtime = crate::scene_timed("commit", standing);
    type_in(&mut runtime, Some("commit-message"));
    let message = |runtime: &Runtime<App>| {
        let main = runtime.state.main().expect("the main screen");
        let dialog = main.commits.dialog.as_ref();
        dialog.map(|dialog| dialog.message.text.clone())
    };
    let before = thread_shown(&runtime);
    press_notification(&mut runtime);
    assert!(
        says(&runtime, "Leave the commit dialog to open a thread?"),
        "{:?}",
        alerts(&runtime)
    );
    assert_eq!(thread_shown(&runtime), before);
    assert_eq!(
        message(&runtime).as_deref(),
        Some("Horn"),
        "the words stand"
    );
    answer(&mut runtime);
    assert_ne!(thread_shown(&runtime), before);
    assert_eq!(message(&runtime), None, "the dialog went with the yes");

    // With nothing typed there is nothing to ask.
    let mut runtime = crate::scene_timed("commit", standing);
    let other = press_notification(&mut runtime);
    assert_eq!(thread_shown(&runtime), other);

    // A card that asks for a secret.
    let mut runtime = crate::scene_timed("secret", standing);
    type_in(&mut runtime, Some("/secret/fields/field-0/"));
    asked_then_left(&mut runtime, "the secret request");

    // "Add environment" of a card, with its code.
    let mut runtime = crate::scene_timed("link-dialog", standing);
    type_in(&mut runtime, Some("/code"));
    asked_then_left(&mut runtime, "the environment dialog");

    // "Add a secret", with a value in it.
    let mut runtime = crate::scene_timed("add-secret", standing);
    asked_then_left(&mut runtime, "the new secret");

    // The name a page's sign-in asks for.
    let mut runtime = crate::scene_timed("browser-sign-in", standing);
    type_in(&mut runtime, Some("browser-username:who"));
    asked_then_left(&mut runtime, "the page's sign-in");

    // The answer to a page's prompt, said over the socket that is watched: its number depends
    // on how many sockets the tests before this one opened.
    let mut runtime = crate::scene_timed("browser-sign-in", standing);
    let prompt = serde_json::json!({
        "type": "control", "controller": "you", "canOperate": true,
        "dialog": {"type": "prompt", "message": "Name the lamp", "defaultValue": ""},
    });
    crate::browser_pick::say(&mut runtime, prompt);
    type_in(&mut runtime, Some("browser-dialog-answer"));
    asked_then_left(&mut runtime, "the page's question");

    // The id of a model that is being added in Settings.
    let mut runtime = crate::scene_timed("providers-models", standing);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.start_adding_model();
    });
    settle(&mut runtime);
    let adding = |runtime: &Runtime<App>| {
        let main = runtime.state.main().expect("the main screen");
        main.provider_editor()
            .is_some_and(|one| one.models.adding.is_some())
    };
    assert!(adding(&runtime));
    press_notification(&mut runtime);
    assert!(
        says(&runtime, "Leave Settings to open a thread?"),
        "{:?}",
        alerts(&runtime)
    );
    assert!(adding(&runtime), "the field stands");
    answer(&mut runtime);
    assert!(!adding(&runtime));
}

/// "Add environment" leaves for the pairing screen, which wipes what is typed into a card.
#[test]
fn what_is_typed_in_a_card_is_asked_about_before_an_environment_is_added() {
    let mut runtime = crate::scene_timed("secret", standing);
    type_in(&mut runtime, Some("/secret/fields/field-0/"));
    runtime.update(|app, _| app.add_environment(None));
    settle(&mut runtime);
    let title = "Leave the secret request to add an environment?";
    assert!(says(&runtime, title), "{:?}", alerts(&runtime));
    assert!(matches!(runtime.state.screen, Screen::Main(_)));
    answer(&mut runtime);
    assert!(matches!(runtime.state.screen, Screen::Pairing(_)));
}

/// Removing the server takes a half-typed secret with it.
#[test]
fn the_question_about_removal_names_what_is_typed_into_a_card() {
    let mut runtime = crate::scene_timed("secret", standing);
    type_in(&mut runtime, Some("/secret/fields/field-0/"));
    let shown = runtime.state.machines.current.clone().unwrap_or_default();
    runtime.update(|app, _| app.ask_to_remove(Some(&shown)));
    let loses = runtime.state.machines.removing_loses.clone();
    let loses = loses.unwrap_or_default();
    assert!(loses.contains("typed into the secret request"), "{loses}");
}

/// From a terminal's pane a thread is opened in that of its conversation, above, whose card may
/// hold typed words.
#[test]
fn what_is_typed_above_a_terminal_is_asked_about_before_another_thread_is_shown() {
    let below_a_terminal = |typed: bool| {
        let mut runtime = crate::scene_timed("secret", standing);
        if typed {
            type_in(&mut runtime, Some("/secret/fields/field-0/"));
        }
        runtime.update(|app, _| app.main_mut().expect("the main screen").new_terminal());
        settle(&mut runtime);
        let main = runtime.state.main().expect("the main screen");
        assert!(
            main.held_terminal().is_some(),
            "the terminal has the keyboard"
        );
        assert_eq!(main.panes().len(), 2);
        runtime
    };

    let mut runtime = below_a_terminal(true);
    let before = thread_shown(&runtime);
    let other = press_notification(&mut runtime);
    assert!(
        says(&runtime, "Leave the secret request to open a thread?"),
        "{:?}",
        alerts(&runtime)
    );
    assert_eq!(thread_shown(&runtime), before, "nothing moved");
    answer(&mut runtime);
    assert_eq!(thread_shown(&runtime), other);

    // With nothing typed there is nothing to ask.
    let mut runtime = below_a_terminal(false);
    let other = press_notification(&mut runtime);
    assert_eq!(thread_shown(&runtime), other);
}
