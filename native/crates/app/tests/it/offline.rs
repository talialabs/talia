//! The copy of the list and the last threads, and why there is no connection, with a real server
//! that is stopped and started again.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rune::{Env, Key, KeyEvent, NetworkKind, NetworkStatus, Runtime, clipboard};
use talia_native::app::offline::Banner;
use talia_native::app::{App, Main, Server as Screen};
use talia_native::{SIZE, host_with};
use talia_native_client::connection::{State as Connection, WayOut};
use talia_native_client::routes::Kind as RouteKind;
use talia_native_client::thread::Kind;
use talia_native_client::unsent::file_name;
use talia_native_client::{Action, Store, Wake};
use talia_native_testing::{Home, Server, call};

use crate::server::{now, until};
use crate::turns::reached;
use crate::window::actions;
use crate::{FRAME, LATER, enter, goes_on, later, scene, scene_timed, settle};

fn start(store: &Store) -> Runtime<App> {
    let host = host_with(store.clone(), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime
}

fn titles(runtime: &Runtime<App>) -> Vec<String> {
    let main = runtime.state.main();
    let mut titles: Vec<String> = main.map_or_else(Vec::new, |main| {
        let threads = main.view.shell.threads.iter();
        threads.map(|row| row.title.clone()).collect()
    });
    titles.sort();
    titles
}

/// The messages of the thread on screen, when it is this one.
fn said(runtime: &Runtime<App>, id: &str) -> Vec<String> {
    let thread = runtime.state.main().and_then(|main| main.thread());
    let thread = thread.filter(|thread| thread.id == id);
    let items = thread.iter().flat_map(|thread| thread.items.iter());
    items
        .filter_map(|item| match &item.kind {
            Kind::User { text, .. } | Kind::Assistant { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn open(runtime: &mut Runtime<App>, id: &str) {
    runtime.state.main_mut().expect("a server").open_thread(id);
    runtime.frame(FRAME);
}

fn say(runtime: &mut Runtime<App>, id: &str, words: &str) {
    open(runtime, id);
    until(runtime, "the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some_and(|thread| thread.id == id))
    });
    runtime.click("message");
    enter(runtime, words);
    let answer = format!("You said: {words}");
    until(runtime, "the answer", |runtime| {
        let done = !runtime.state.main().is_some_and(|main| main.is_running());
        done && said(runtime, id).contains(&answer)
    });
}

/// Every file of a copy under the app's folder.
fn copies(folder: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut folders = vec![folder.join("servers")];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                folders.push(path);
            } else {
                found.push(path);
            }
        }
    }
    found
}

fn has_word(files: &[PathBuf], word: &str) -> bool {
    files
        .iter()
        .any(|file| std::fs::read_to_string(file).is_ok_and(|text| text.contains(word)))
}

#[test]
fn an_app_started_while_its_server_is_away_shows_what_it_kept_and_is_right_when_it_is_back() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (home, own) = (Home::new(), Home::new());
    let (server, session) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        for (id, title) in [("one", "Lamp"), ("two", "Stairs"), ("three", "Door")] {
            server.create_thread(&session, id, title).await;
        }
        (server, session)
    });
    let folder = own.path().join("app");
    let store = Store::new(&folder);
    store.save(&session).expect("a session file");

    let mut runtime = start(&store);
    until(&mut runtime, "the list", |runtime| {
        titles(runtime).len() == 3
    });
    say(&mut runtime, "one", "Is the lamp on?");
    say(&mut runtime, "two", "How many stairs?");
    // The app is closed as the last answer ends: what waits is written before it goes.
    runtime.request_quit(rune::QuitReason::User);
    let files = copies(&folder);
    assert!(has_word(&files, "You said: Is the lamp on?"), "{files:?}");
    assert!(has_word(&files, "You said: How many stairs?"), "{files:?}");
    assert!(has_word(&files, "Door"), "{files:?}");
    drop(runtime);

    // While the app is closed, a thread is renamed and one goes.
    tokio.block_on(async {
        let rename = serde_json::json!({"type": "thread.metadata.update",
            "commandId": "rename", "threadId": "two", "title": "Steps"});
        call(&session, "orchestration.dispatchCommand", &rename).await;
        let delete =
            serde_json::json!({"type": "thread.delete", "commandId": "delete", "threadId": "three"});
        call(&session, "orchestration.dispatchCommand", &delete).await;
    });
    let port = server.port();
    tokio.block_on(server.kill());

    let mut runtime = start(&store);
    // Nothing is said of a connection that has only begun to come.
    // From the first frame that has the server on, it takes the grace of two seconds; a little less
    // here, as the app may have looked at its clock before this did.
    let came = Cell::new(None);
    let quiet = |runtime: &Runtime<App>| {
        let Some(main) = runtime.state.main() else {
            return;
        };
        let came = came.get().unwrap_or_else(|| {
            came.set(Some(Instant::now()));
            Instant::now()
        });
        if main.connection_banner().is_some() || runtime.find("connection").is_some() {
            let after = came.elapsed();
            assert!(after > Duration::from_millis(1_800), "said after {after:?}");
        }
    };
    until(&mut runtime, "the kept list", |runtime| {
        quiet(runtime);
        titles(runtime) == ["Door", "Lamp", "Stairs"]
    });
    open(&mut runtime, "one");
    until(&mut runtime, "a kept thread", |runtime| {
        quiet(runtime);
        said(runtime, "one") == ["Is the lamp on?", "You said: Is the lamp on?"]
    });
    until(&mut runtime, "why there is no connection", |runtime| {
        quiet(runtime);
        let waits = runtime
            .state
            .main()
            .is_some_and(|main| matches!(main.view.connection, Connection::Waiting { .. }));
        waits && runtime.find("connection").is_some() && runtime.find("retry").is_some()
    });
    let banner = runtime
        .state
        .main()
        .and_then(|main| main.connection_banner());
    let banner = banner.expect("a banner");
    assert!(
        banner.title.ends_with("is reconnecting"),
        "{}",
        banner.title
    );
    assert!(
        banner
            .countdown
            .is_some_and(|it| it.starts_with("Trying again"))
    );
    assert!(
        banner
            .headline
            .is_some_and(|it| it.ends_with("did not answer"))
    );
    // Nothing can be sent.
    runtime.click("message");
    enter(&mut runtime, "anyone there?");
    runtime.frame(FRAME);
    assert_eq!(said(&runtime, "one").len(), 2);

    let server = tokio.block_on(Server::start(&home, port));
    until(&mut runtime, "the server's list", |runtime| {
        titles(runtime) == ["Lamp", "Steps"] && runtime.find("connection").is_none()
    });
    open(&mut runtime, "two");
    until(&mut runtime, "the server's thread", |runtime| {
        said(runtime, "two") == ["How many stairs?", "You said: How many stairs?"]
    });
    // What could not be sent is still in the field.
    open(&mut runtime, "one");
    until(&mut runtime, "the thread", |runtime| {
        said(runtime, "one").len() == 2
    });
    runtime.click("message");
    runtime.key(KeyEvent::from(Key::Enter));
    until(&mut runtime, "the answer", |runtime| {
        said(runtime, "one").contains(&"You said: anyone there?".to_owned())
    });

    // Removing the server removes what was kept of it.
    let id = session.environment_id.clone();
    crate::machines::forget(&mut runtime, &id);
    until(&mut runtime, "the copy gone", |_| {
        copies(&folder).is_empty()
    });
    drop(runtime);
    tokio.block_on(server.kill());
}

/// The list that was kept is drawn with the icons that were kept, and not first with letters.
#[test]
fn the_kept_list_comes_with_its_icons() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (home, own) = (Home::new(), Home::new());
    let icon = r##"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8">
<rect width="8" height="8" fill="#c02"/></svg>"##;
    let project = home.path().join("project");
    std::fs::create_dir_all(&project).expect("the project's folder");
    std::fs::write(project.join("favicon.svg"), icon).expect("an icon");
    let (server, session) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "Lamp").await;
        (server, session)
    });
    let store = Store::new(own.path().join("app"));
    store.save(&session).expect("a session file");
    let pictured = |runtime: &Runtime<App>| {
        let main = runtime.state.main()?;
        let mut projects = main.view.shell.projects.iter();
        let project = projects.find(|one| one.title == "Lighthouse")?;
        Some(main.project_picture(project).is_some())
    };

    let mut runtime = start(&store);
    until(&mut runtime, "the icon", |runtime| {
        pictured(runtime) == Some(true)
    });
    runtime.request_quit(rune::QuitReason::User);
    drop(runtime);
    tokio.block_on(server.kill());

    let mut runtime = start(&store);
    until(&mut runtime, "the kept list", |runtime| {
        pictured(runtime).is_some()
    });
    assert_eq!(pictured(&runtime), Some(true));
}

#[test]
fn waiting_changes_that_cannot_be_read_are_set_aside_and_said() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (home, own) = (Home::new(), Home::new());
    let (server, session) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        (server, session)
    });
    let folder = own.path().join("app");
    let store = Store::new(&folder);
    store.save(&session).expect("a session file");
    let kept = folder.join("servers").join(&session.environment_id);
    std::fs::create_dir_all(&kept).expect("a folder");
    let half = r#"[{"thread":"one","command":"settle-1","chan"#;
    std::fs::write(kept.join("queued.json"), half).expect("a file");

    let mut runtime = start(&store);
    until(&mut runtime, "the words", |runtime| {
        runtime.elements().iter().any(|one| {
            let said = [&one.label, &one.text];
            said.into_iter()
                .flatten()
                .any(|said| said.contains("that waited to be sent could not be read"))
        })
    });
    let bad = std::fs::read_to_string(kept.join("queued.json.bad"));
    assert_eq!(bad.expect("what stood there"), half);
    assert!(!kept.join("queued.json").exists());
    tokio.block_on(server.kill());
}

#[test]
fn a_draft_that_cannot_be_read_is_said_over_its_field_when_the_tabs_come_back() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (home, own) = (Home::new(), Home::new());
    let (server, session) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "Lamp").await;
        server.create_thread(&session, "two", "Stairs").await;
        (server, session)
    });
    let folder = own.path().join("app");
    let store = Store::new(&folder);
    store.save(&session).expect("a session file");

    let mut runtime = start(&store);
    until(&mut runtime, "the list", |runtime| {
        titles(runtime).len() == 2
    });
    open(&mut runtime, "one");
    runtime.request_quit(rune::QuitReason::User);
    drop(runtime);
    let drafts = folder
        .join("servers")
        .join(&session.environment_id)
        .join("drafts");
    std::fs::create_dir_all(&drafts).expect("a folder");
    std::fs::write(drafts.join(file_name("one")), "{\"version\":1,\"thr").expect("a file");

    let mut runtime = start(&store);
    let said = |runtime: &Runtime<App>| {
        let main = runtime.state.main();
        main.and_then(|main| main.notice.clone())
    };
    let shown = |runtime: &Runtime<App>| {
        let main = runtime.state.main();
        main.and_then(|main| main.thread().map(|thread| thread.id.clone()))
    };
    until(&mut runtime, "the thread of the tab", |runtime| {
        titles(runtime).len() == 2 && shown(runtime).as_deref() == Some("one")
    });
    let words = said(&runtime).expect("a sentence over the field");
    assert!(
        words.starts_with("A saved draft could not be read"),
        "{words}"
    );
    open(&mut runtime, "two");
    assert_eq!(said(&runtime), None);
    open(&mut runtime, "one");
    assert!(said(&runtime).is_some());
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn a_thread_chosen_from_the_kept_list_gives_way_to_the_servers() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (home, own) = (Home::new(), Home::new());
    let (server, session) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "Lamp").await;
        server.create_thread(&session, "two", "Stairs").await;
        (server, session)
    });
    let folder = own.path().join("app");
    let store = Store::new(&folder);
    store.save(&session).expect("a session file");

    let chosen = |runtime: &Runtime<App>| {
        let main = runtime.state.main();
        main.and_then(|main| main.thread_id().map(str::to_owned))
    };
    let mut runtime = start(&store);
    until(&mut runtime, "the list", |runtime| {
        titles(runtime).len() == 2 && chosen(runtime).is_some()
    });
    let first = chosen(&runtime).expect("a thread");
    runtime.request_quit(rune::QuitReason::User);
    drop(runtime);

    // The one that was first is deleted while the app is closed.
    tokio.block_on(async {
        let delete = serde_json::json!({"type": "thread.delete", "commandId": "delete",
            "threadId": first});
        call(&session, "orchestration.dispatchCommand", &delete).await;
    });
    let port = server.port();
    tokio.block_on(server.kill());

    let mut runtime = start(&store);
    until(&mut runtime, "the kept list", |runtime| {
        titles(runtime).len() == 2 && chosen(runtime).as_ref() == Some(&first)
    });
    let server = tokio.block_on(Server::start(&home, port));
    until(&mut runtime, "the server's choice", |runtime| {
        titles(runtime).len() == 1 && chosen(runtime).is_some_and(|it| it != first)
    });
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn the_banner_says_why_and_when() {
    let mut runtime = scene("offline-banner");
    let banner = runtime
        .state
        .main()
        .and_then(|main| main.connection_banner());
    let banner = banner.expect("a banner");
    assert_eq!(banner.title, "Workshop is reconnecting");
    assert_eq!(banner.countdown.as_deref(), Some("Trying again in 4s"));
    assert_eq!(
        banner.headline.as_deref(),
        Some("talia on Workshop did not answer")
    );
    assert!(runtime.find("retry").is_some());
    assert!(runtime.find("pair-again").is_some());
    // A turn that ran when the connection was lost: no clock, and it cannot be stopped.
    let main = runtime.state.main().expect("a server");
    assert!(main.is_running() && main.works_since().is_none());
    let words = "Reconnecting to the environment. Try again once it is connected.";
    let all = runtime.elements();
    let stop = { all.iter() }.find(|one| one.key.as_deref() == Some("stop") && !one.exiting);
    assert!(stop.expect("Stop keeps its place").disabled);
    let (x, y) = runtime.find("stop").expect("Stop keeps its place");
    runtime.pointer_move(x, y);
    runtime.frame(FRAME);
    runtime.frame(FRAME);
    runtime.frame(2.0);
    let said = runtime.help_tooltip().map(|(text, _)| text.to_owned());
    assert_eq!(said.as_deref(), Some(words));
    let asked = actions(&runtime).len();
    runtime.click("stop");
    settle(&mut runtime);
    assert_eq!(actions(&runtime).len(), asked);

    let runtime = scene("offline-refused");
    let banner = runtime
        .state
        .main()
        .and_then(|main| main.connection_banner());
    let banner = banner.expect("a banner");
    assert_eq!(banner.title, "Workshop is offline");
    assert_eq!(banner.countdown, None);
    assert_eq!(
        banner.headline.as_deref(),
        Some("talia on Workshop did not accept this device")
    );
    // The closed notice has room for a few words: the reason is the first of them.
    let refused = banner.reason.as_deref();
    assert_eq!(refused, Some("Sign-in refused. Pair again."));
}

fn becomes(runtime: &mut Runtime<App>, connection: Connection) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("a server");
        let mut view = main.view.clone();
        view.connection = connection;
        main.show_at_once(view);
    });
    settle(runtime);
}

/// The few words of the closed notice.
fn reason(runtime: &Runtime<App>) -> Option<String> {
    banner(runtime).reason
}

/// It stays while the next attempt is under way, and after a press.
#[test]
fn the_closed_notice_says_why_while_it_is_tried_again() {
    let mut runtime = scene("offline-banner");
    let words = Some("It does not answer.".to_owned());
    assert_eq!(reason(&runtime), words);
    assert!(is_drawn(&runtime, "It does not answer."));
    for failures in [2, 0] {
        becomes(&mut runtime, Connection::Connecting { failures });
        assert_eq!(reason(&runtime), words);
    }
    let service = reason(&scene("offline-service"));
    assert_eq!(service.as_deref(), Some("Talia Connect does not answer."));
    let tunnel = reason(&scene("offline-tunnel"));
    assert_eq!(tunnel.as_deref(), Some("Its tunnel is offline."));
    // Nothing is known of what follows a press after it was given up.
    let mut runtime = scene("offline-refused");
    becomes(&mut runtime, Connection::Connecting { failures: 0 });
    let main = runtime.state.main().expect("a server");
    assert!(
        main.connection_banner()
            .is_none_or(|it| it.reason.is_none())
    );
}

const NO_NETWORK: &str = "This device has no network.";
const NO_INTERNET: &str = "No internet here, it seems.";

#[test]
fn without_a_network_the_machine_is_not_blamed_and_it_goes_when_the_network_is_back() {
    let mut runtime = scene("offline-no-network");
    let said = banner(&runtime);
    assert_eq!(said.reason.as_deref(), Some(NO_NETWORK));
    assert_eq!(said.headline.as_deref(), Some("This device has no network"));
    let before = wakes(&runtime).len();
    let wifi = NetworkStatus::new(true, false, false, NetworkKind::Wifi);
    runtime.state.network_changed(wifi);
    assert_ne!(reason(&runtime).as_deref(), Some(NO_NETWORK));
    assert_eq!(wakes(&runtime)[before..], [Wake::Network]);
    // The system goes by the way to the internet: this computer still has a number in a network.
    runtime.state.internet.in_a_network = || true;
    runtime.state.network_changed(NetworkStatus::OFFLINE);
    assert_ne!(reason(&runtime).as_deref(), Some(NO_NETWORK));
}

/// Something on the internet answers.
fn answers(runtime: &mut Runtime<App>) {
    let place = url::Url::parse("https://service.example.com").expect("an address");
    runtime.state.internet.heard.answered(&place);
    settle(runtime);
}

/// It is gone, also right after an answer.
fn goes_again(runtime: &mut Runtime<App>) {
    let heard = runtime.state.internet.heard.clone();
    heard.new_network();
    heard.lose();
    settle(runtime);
}

#[test]
fn without_internet_it_says_so_and_the_first_answer_ends_it_and_has_it_tried() {
    LATER.set(0.0);
    let mut runtime = scene_timed("offline-no-internet", goes_on);
    assert_eq!(reason(&runtime).as_deref(), Some(NO_INTERNET));
    let before = wakes(&runtime).len();
    answers(&mut runtime);
    assert_ne!(reason(&runtime).as_deref(), Some(NO_INTERNET));
    assert_eq!(wakes(&runtime)[before..], [Wake::Network]);
    // One that comes and goes does not have it tried each time: that would end its waits.
    for _ in 0..3 {
        goes_again(&mut runtime);
        assert_eq!(reason(&runtime).as_deref(), Some(NO_INTERNET));
        answers(&mut runtime);
    }
    assert_eq!(wakes(&runtime).len(), before + 1);
    // It has its own reason again, and not none.
    let service = Some("Talia Connect does not answer.");
    assert_eq!(reason(&runtime).as_deref(), service);
    later(61.0);
    goes_again(&mut runtime);
    answers(&mut runtime);
    assert_eq!(wakes(&runtime).len(), before + 2);
}

/// Its words are its own again by then, and it may be in the middle of a long wait.
#[test]
fn an_answer_long_after_the_words_ran_out_has_it_tried_too() {
    let mut runtime = scene("offline-no-internet");
    let before = wakes(&runtime).len();
    runtime.state.internet.heard.runs_out();
    settle(&mut runtime);
    let service = Some("Talia Connect does not answer.");
    assert_eq!(reason(&runtime).as_deref(), service);
    assert_eq!(wakes(&runtime).len(), before);
    answers(&mut runtime);
    assert_eq!(wakes(&runtime)[before..], [Wake::Network]);
}

/// Nobody blamed the internet for it, and another attempt would only be refused again.
#[test]
fn an_internet_that_is_back_revives_nothing_that_was_given_up() {
    let mut runtime = scene("offline-refused");
    let before = wakes(&runtime).len();
    goes_again(&mut runtime);
    let refused = Some("Sign-in refused. Pair again.");
    assert_eq!(reason(&runtime).as_deref(), refused);
    answers(&mut runtime);
    assert_eq!(wakes(&runtime).len(), before);
    assert_eq!(reason(&runtime).as_deref(), refused);
}

/// Its host may be in the same room.
#[test]
fn a_machine_over_ssh_alone_is_not_told_that_the_internet_is_why() {
    let mut runtime = scene("offline-no-internet-list");
    let saved = "http://0123456789abcdef.ssh.invalid";
    assert_eq!(RouteKind::of(saved), RouteKind::Ssh);
    runtime.state.machines.known[1].origin = saved.to_owned();
    settle(&mut runtime);
    assert!(runtime.find("network-trouble").is_none());
}

/// A connection looks as it did for a moment after the network went.
#[test]
fn a_connected_machine_is_no_proof_right_after_the_network_went() {
    LATER.set(0.0);
    let mut runtime = scene_timed("offline-no-internet-list", goes_on);
    runtime.state.machines.known[0].origin = "https://desk.example.net".to_owned();
    runtime.state.network_changed(NetworkStatus::OFFLINE);
    settle(&mut runtime);
    assert!(is_drawn(&runtime, "This device has no network"));
    // It answered the question whether it is still there.
    later(20.0);
    settle(&mut runtime);
    assert!(runtime.find("network-trouble").is_none());
}

#[test]
fn a_sleep_ends_what_was_known_before() {
    let mut runtime = scene("offline-no-internet");
    runtime.state.woke(Wake::Slept);
    settle(&mut runtime);
    assert_ne!(reason(&runtime).as_deref(), Some(NO_INTERNET));
}

/// Something that answered is at fault itself, whatever else is silent.
#[test]
fn a_machine_that_refuses_is_not_excused_by_the_network() {
    let mut runtime = scene("offline-refused");
    runtime.state.network_changed(NetworkStatus::OFFLINE);
    settle(&mut runtime);
    let refused = Some("Sign-in refused. Pair again.");
    assert_eq!(reason(&runtime).as_deref(), refused);
}

#[test]
fn the_machines_say_once_that_there_is_no_internet_and_never_of_one_at_home() {
    const WORDS: &str = "This device seems to have no internet";
    const FAILED: &str = "talia on Tower did not answer";
    for name in ["offline-no-internet-list", "offline-no-internet-map"] {
        let mut runtime = scene(name);
        settle(&mut runtime);
        assert!(runtime.find("network-trouble").is_some(), "{name}");
        assert!(is_drawn(&runtime, WORDS) && !is_drawn(&runtime, FAILED));
        // It would lead to where one is.
        assert!(runtime.find("environments-lost").is_none(), "{name}");
    }
    let mut runtime = scene("offline-no-internet-sidebar");
    settle(&mut runtime);
    assert!(runtime.find("environments-lost").is_some());
    // The line is narrow: the short words, whole.
    assert!(is_drawn(&runtime, "No internet here, it seems"));
    runtime.click("environments-lost");
    settle(&mut runtime);
    assert!(runtime.find("network-trouble").is_some());
    assert!(runtime.find("environments-lost").is_none());
    runtime.update(|app, _| app.main_mut().expect("a server").close_settings());
    settle(&mut runtime);
    assert!(runtime.find("environments-lost").is_some());

    let mut runtime = scene("offline-no-internet-list");
    runtime.state.machines.known[1].origin = "http://192.168.1.21:3773".to_owned();
    settle(&mut runtime);
    assert!(!is_drawn(&runtime, WORDS));
    assert!(is_drawn(&runtime, FAILED));
}

/// Every few seconds another attempt begins and fails. The buttons stay where they are, and one that
/// is pressed right then answers.
#[test]
fn an_attempt_that_begins_or_fails_moves_no_button_and_costs_no_press() {
    let waiting = |failures| Connection::Waiting {
        failures,
        reason: "Connection refused (os error 111)".into(),
    };
    let place = |runtime: &Runtime<App>, key: &str| {
        let mut all = runtime.elements().into_iter();
        let found = all.find(|one| !one.exiting && one.key.as_deref() == Some(key));
        found.map(|one| one.rect)
    };
    let keys = ["disconnect-server", "pair-again", "retry"];
    for next in [
        vec![Connection::Connecting { failures: 2 }],
        vec![Connection::Connecting { failures: 2 }, waiting(3)],
    ] {
        let mut runtime = scene("offline-long");
        crate::stands(&mut runtime);
        let before = keys.map(|key| place(&runtime, key).expect(key));
        for connection in next {
            runtime.update(|app, _| {
                let main = app.main_mut().expect("a server");
                let mut view = main.view.clone();
                view.connection = connection;
                main.show_at_once(view);
            });
            for _ in 0..3 {
                runtime.frame(FRAME);
            }
            let after = keys.map(|key| place(&runtime, key).expect(key));
            assert_eq!(after, before);
        }
        runtime.click("disconnect-server");
        settle(&mut runtime);
        // Nothing is saved in a scene, which is what the press comes to.
        let said = crate::window::toasted(&runtime);
        assert!(
            said.as_ref()
                .is_some_and(|(title, _)| title.starts_with("Could not disconnect server")),
            "{said:?}"
        );
    }
}

fn banner(runtime: &Runtime<App>) -> Banner {
    let main = runtime.state.main().expect("a server");
    main.connection_banner().expect("a banner")
}

/// Text that is drawn, and not only read out.
fn is_drawn(runtime: &Runtime<App>, words: &str) -> bool {
    let all = runtime.elements();
    all.iter()
        .any(|one| { one.text.as_deref() }.is_some_and(|text| text.contains(words)))
}

#[test]
fn the_banner_names_the_part_that_failed() {
    let tunnel = banner(&scene("offline-tunnel"));
    assert_eq!(tunnel.title, "Workshop is reconnecting");
    assert_eq!(
        tunnel.headline.as_deref(),
        Some("Workshop's tunnel is offline")
    );
    let service = banner(&scene("offline-service"));
    assert_eq!(
        service.headline.as_deref(),
        Some("This device can't reach Talia Connect")
    );
    let expired = banner(&scene("offline-expired"));
    assert_eq!(
        expired.headline.as_deref(),
        Some("This device's session on Workshop expired")
    );
    let reason = expired.reason.expect("a reason");
    assert!(reason.starts_with("Session expired."), "{reason}");
    // Where it stopped is known, and why is not.
    let unknown = banner(&scene("offline-unknown"));
    assert_eq!(
        unknown.headline.as_deref(),
        Some("Talia Connect could not reach Workshop's tunnel")
    );
}

#[test]
fn a_device_that_waits_to_be_approved_shows_no_fault_and_keeps_its_words_while_it_asks() {
    const TITLE: &str = "Workshop is waiting to approve this device";
    const WORDS: &str = "The code is K7QX-29MD. Approve this device on Workshop.";
    let mut runtime = scene("offline-unapproved");
    let look = |runtime: &Runtime<App>| {
        let said = banner(runtime);
        assert_eq!(said.title, TITLE);
        assert_eq!(said.reason.as_deref(), Some(WORDS));
        assert_eq!((said.headline, said.countdown), (None, None));
        assert!(!said.blocked && !said.pair && !said.first);
        assert!(is_drawn(runtime, TITLE) && is_drawn(runtime, "K7QX-29MD"));
    };
    look(&runtime);
    let shows = |runtime: &mut Runtime<App>, connection: Connection| {
        runtime.update(|app, _| {
            let main = app.main_mut().expect("a server");
            let mut view = main.view.clone();
            view.connection = connection;
            main.show_at_once(view);
        });
        settle(runtime);
    };
    // It asks again every few seconds.
    shows(&mut runtime, Connection::Connecting { failures: 0 });
    look(&runtime);
    // Another reason takes its place, also after an attempt that a person asked for.
    let gone = Connection::Blocked {
        reason: "Another server answers at this address now.".into(),
        way_out: WayOut::None,
    };
    shows(&mut runtime, gone);
    assert_eq!(banner(&runtime).title, "Workshop is offline");
    shows(&mut runtime, Connection::Connecting { failures: 0 });
    let waits = runtime.state.main().and_then(Main::connection_banner);
    assert!(waits.is_none_or(|said| said.title == "Workshop is reconnecting"));
}

#[test]
fn the_row_of_a_machine_says_what_failed() {
    let row = |name: &str| {
        let mut runtime = scene(name);
        settle(&mut runtime);
        assert!(runtime.find("machine-why:env-tower").is_some());
        runtime
    };
    let runtime = row("offline-row-tunnel");
    assert!(is_drawn(&runtime, "Tower's tunnel is offline"));
    let first = "Make sure Tower is awake and talia is running on it.";
    assert!(is_drawn(&runtime, first));
    // What the service said helps nobody at first.
    assert!(!is_drawn(&runtime, "(endpoint_request_failed)"));
    let runtime = row("offline-row-unapproved");
    assert!(is_drawn(&runtime, "Waiting for approval"));
    assert!(is_drawn(
        &runtime,
        "Tower is waiting to approve this device"
    ));
    assert!(is_drawn(&runtime, "It shows code K7QX-29MD."));
}

#[test]
fn details_of_a_machine_say_where_it_stopped_and_what_to_try_and_stay_while_it_tries() {
    let mut runtime = scene("offline-row-tunnel");
    settle(&mut runtime);
    let shown = [
        "Tower tunnel",
        "Not checked",
        "attempt 2",
        "port 7844",
        "(endpoint_request_failed)",
        "tunnel_down",
    ];
    assert!(!is_drawn(&runtime, "Tower tunnel"));
    runtime.click("machine-details:env-tower");
    settle(&mut runtime);
    for words in shown {
        assert!(is_drawn(&runtime, words), "{words}");
    }
    runtime.click("machine-retry:env-tower");
    settle(&mut runtime);
    let shows = |runtime: &mut Runtime<App>, connection: Connection| {
        runtime.update(|app, _| {
            let main = app.screen_of_mut("env-tower").expect("a server");
            let mut view = main.view.clone();
            view.connection = connection;
            main.show_at_once(view);
        });
        settle(runtime);
    };
    let asked = runtime.state.screen_of_mut("env-tower").expect("a server");
    let Screen::Scripted(asked) = &asked.server else {
        panic!("a scene has no server");
    };
    assert!(asked.iter().any(|one| matches!(one, Action::RetryNow)));
    // The next attempt takes nothing away; that it is connected does, and it does not come back.
    let main = runtime.state.screen_of_mut("env-tower").expect("a server");
    let away = main.view.connection.clone();
    shows(&mut runtime, away.clone());
    shows(&mut runtime, Connection::Connecting { failures: 2 });
    assert!(is_drawn(&runtime, "Tower tunnel") && is_drawn(&runtime, "attempt 3"));
    shows(&mut runtime, Connection::Connected { failures: 0 });
    assert!(!is_drawn(&runtime, "Tower tunnel"));
    shows(&mut runtime, away);
    assert!(is_drawn(&runtime, "Tower's tunnel is offline"));
    assert!(!is_drawn(&runtime, "Tower tunnel"));
}

/// The headline, and after it what to try, each once. The short reason is for the closed notice.
#[test]
fn a_session_that_ended_is_said_once() {
    let count = |runtime: &Runtime<App>, words: &str| {
        let all = runtime.elements();
        let texts = all.iter().filter_map(|one| one.text.as_deref());
        texts.filter(|text| text.contains(words)).count()
    };
    let mut runtime = scene("offline-expired");
    settle(&mut runtime);
    assert!(is_drawn(&runtime, "Session expired."));
    reached(&mut runtime, "connection-details");
    crate::stands(&mut runtime);
    let once = |runtime: &Runtime<App>, host: &str| {
        let headline = format!("This device's session on {host} expired");
        assert_eq!(count(runtime, &headline), 1);
        assert_eq!(count(runtime, "Retry, or sign out of Talia Connect"), 1);
        assert_eq!(count(runtime, "Session expired."), 0);
    };
    once(&runtime, "Workshop");
    runtime.click("connection-details");
    settle(&mut runtime);
    crate::stands(&mut runtime);
    once(&runtime, "Workshop");
    let mut runtime = scene("offline-row-expired");
    settle(&mut runtime);
    once(&runtime, "Tower");
}

#[test]
fn a_place_that_nobody_named_has_no_cross() {
    let runtime = scene("offline-row-details-banner");
    assert!(is_drawn(&runtime, "Probably failed"));
    assert!(!is_drawn(&runtime, "×"));
    let runtime = scene("offline-row-details");
    assert!(is_drawn(&runtime, "×"));
}

#[test]
fn copy_diagnostics_copies_what_is_known_and_no_code() {
    let copies = |runtime: &mut Runtime<App>, key: &str| {
        let board = clipboard::memory();
        runtime.use_clipboard(&board);
        runtime.click(key);
        settle(runtime);
        assert!(is_drawn(runtime, "Diagnostics copied"), "{key}");
        board.text().expect("a text").to_string()
    };
    let mut runtime = scene("offline-row-details");
    let text = copies(&mut runtime, "machine-copy:env-tower");
    assert!(
        text.starts_with("talia connection to Tower: Tower's tunnel is offline"),
        "{text}"
    );
    assert!(text.contains("Tower tunnel: FAILED"), "{text}");
    assert!(text.ends_with("#the-machines-tunnel-is-offline"), "{text}");
    assert!(runtime.find("machine-more:env-tower").is_some());
    // The code is on the screen, and stays there.
    let mut runtime = scene("offline-row-details-unapproved");
    assert!(is_drawn(&runtime, "K7QX-29MD"));
    let text = copies(&mut runtime, "machine-copy:env-tower");
    assert!(text.contains("waiting for approval"), "{text}");
    for part in ["K7QX", "29MD"] {
        assert!(!text.contains(part), "{text}");
    }
    // The notice over the message field has the same, and its own button to try again.
    let mut runtime = scene("offline-tunnel");
    reached(&mut runtime, "connection-details");
    runtime.click("connection-details");
    settle(&mut runtime);
    crate::stands(&mut runtime);
    let text = copies(&mut runtime, "connection-copy");
    assert!(text.contains("Workshop tunnel: FAILED"), "{text}");
}

#[test]
fn a_machine_that_waits_for_approval_is_not_called_reconnecting() {
    for name in ["offline-unapproved", "offline-map-unapproved"] {
        let mut runtime = scene(name);
        settle(&mut runtime);
        assert!(is_drawn(&runtime, "Waiting for approval"), "{name}");
        assert!(!is_drawn(&runtime, "Reconnecting"), "{name}");
    }
}

fn wakes(runtime: &Runtime<App>) -> Vec<Wake> {
    let main = runtime.state.main().expect("the main screen");
    let Screen::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    { actions.iter() }
        .filter_map(|action| match action {
            Action::Wake(wake) => Some(*wake),
            _ => None,
        })
        .collect()
}

#[test]
fn the_window_seen_again_and_another_network_wake_the_connection() {
    let mut runtime = scene("tools");
    runtime.window_focus(false);
    settle(&mut runtime);
    assert_eq!(wakes(&runtime), []);
    runtime.window_focus(true);
    settle(&mut runtime);
    assert_eq!(wakes(&runtime), [Wake::Seen]);
    let wifi = NetworkStatus::new(true, false, false, NetworkKind::Wifi);
    let metered = NetworkStatus::new(true, true, false, NetworkKind::Wifi);
    // The first word, the same words again (another network), and another estimate.
    for status in [wifi, wifi, metered] {
        runtime.state.network_changed(status);
    }
    assert_eq!(wakes(&runtime), [Wake::Seen, Wake::Network, Wake::Network]);
    runtime.state.network_changed(NetworkStatus::OFFLINE);
    runtime.state.network_changed(wifi);
    assert_eq!(wakes(&runtime).len(), 5);
}

#[test]
fn the_connection_hears_whether_somebody_sees_the_app() {
    let mut runtime = scene("tools");
    for hidden in [true, false] {
        runtime.state.window_is_hidden(hidden);
    }
    let main = runtime.state.main().expect("the main screen");
    let Screen::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    let heard = actions.iter().filter_map(|action| match action {
        Action::Hidden(hidden) => Some(*hidden),
        _ => None,
    });
    assert_eq!(heard.collect::<Vec<_>>(), [true, false]);
}

/// The kit gives a button an empty description, which would take the place of its help.
#[test]
fn what_switching_a_server_off_does_is_read_aloud_at_its_button() {
    let mut runtime = scene("offline-long");
    crate::stands(&mut runtime);
    let nodes = runtime.accessibility_tree().nodes;
    let found = { nodes.iter() }.find(|(_, node)| node.label() == Some("Disconnect server"));
    let (_, node) = found.expect("the button");
    let said = node.description().unwrap_or_default();
    assert!(said.starts_with("Hide this server's threads."), "{said}");
}
