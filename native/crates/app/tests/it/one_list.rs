//! The one list of the threads of every server.

use std::net::TcpListener;
use std::time::{Duration, Instant};

use rune::{Env, Key, KeyEvent, Mods, PhysicalInput, PhysicalKeyCode, Runtime};
use talia_native::app::alerts::{Told, clicked};
use talia_native::app::settings::Page;
use talia_native::app::{App, Main};
use talia_native::{SIZE, host_with};
use talia_native_client::connection::State as Connection;
use talia_native_client::{Session, Store};
use talia_native_testing::{Home, PATIENCE, PROJECT, Server, call};

use crate::keyboard::{letter, step};
use crate::machines::{draft, open, write};
use crate::palette::chord;
use crate::server::{now, until};
use crate::threads::{choose, git, right_click, wait_out_a_double_click};
use crate::window::main_of;
use crate::{FRAME, enter, settle};

pub(crate) fn started(store: &Store) -> Runtime<App> {
    let host = host_with(store.clone(), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime
}

/// A real server with one project and one thread in it, and a link that pairs with it.
pub(crate) fn serve(
    tokio: &tokio::runtime::Runtime,
    home: &Home,
    thread: &str,
    title: &str,
) -> (Server, String) {
    let (server, _, link) = serve_signed_in(tokio, home, thread, title);
    (server, link)
}

/// The same, and the session that filled it: the printed link signs in once.
pub(crate) fn serve_signed_in(
    tokio: &tokio::runtime::Runtime,
    home: &Home,
    thread: &str,
    title: &str,
) -> (Server, Session, String) {
    tokio.block_on(async {
        let server = Server::start(home, 0).await;
        let session = server.pair().await;
        server.create_project(home, &session).await;
        server.create_thread(&session, thread, title).await;
        let link = server.new_pairing_url(&session).await;
        (server, session, link)
    })
}

/// Pairs the app with both, the second one last, and returns their environments.
pub(crate) fn pair_both(store: &Store, link_a: &str, link_b: &str) -> (String, String) {
    let mut runtime = started(store);
    runtime.click("link");
    enter(&mut runtime, link_a);
    until(&mut runtime, "the first server", |runtime| {
        open(runtime) == Some("one")
    });
    let id_a = store.load().expect("a session").environment_id;
    runtime.click("environments");
    runtime.click("add-environment");
    runtime.click("link");
    enter(&mut runtime, link_b);
    until(&mut runtime, "both in the list", |runtime| {
        open(runtime) == Some("two")
            && runtime.find("one/card").is_some()
            && runtime.find("two/card").is_some()
    });
    let id_b = store.load().expect("a session").environment_id;
    (id_a, id_b)
}

#[test]
fn the_threads_of_every_server_are_in_one_list_and_a_press_goes_to_its_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second, own) = (Home::new(), Home::new(), Home::new());
    let (a, link_a) = serve(&tokio, &first, "one", "First thread");
    let (b, link_b) = serve(&tokio, &second, "two", "Second thread");
    let store = Store::in_home(&own.path().join("home"));
    let (id_a, id_b) = pair_both(&store, &link_a, &link_b);

    // After a start the one that was not shown is in the list without being opened.
    let mut runtime = started(&store);
    until(&mut runtime, "both servers' threads", |runtime| {
        open(runtime) == Some("two") && runtime.find("one/card").is_some()
    });
    assert!(runtime.state.machines.parked(&id_a).is_some());

    runtime.click("one/card");
    until(&mut runtime, "the thread on its server", |runtime| {
        open(runtime) == Some("one")
    });
    assert_eq!(runtime.state.machines.current.as_ref(), Some(&id_a));
    assert_eq!(store.load().expect("a session").environment_id, id_a);
    assert!(runtime.find("two/card").is_some());
    drop(runtime);

    // A server that takes the connection and never answers holds nothing up.
    let origin = { store.machines().into_iter() }
        .find(|one| one.environment_id == id_b)
        .expect("the second server")
        .origin;
    tokio.block_on(b.kill());
    let silent = TcpListener::bind(origin.trim_start_matches("http://")).expect("its port");
    let mut runtime = started(&store);
    until(&mut runtime, "the shown server", |runtime| {
        open(runtime) == Some("one")
    });
    let kept = runtime.state.machines.parked(&id_b).expect("beside");
    assert!(!matches!(
        kept.view.connection,
        Connection::Connected { .. }
    ));
    settle(&mut runtime);
    // A settle that cannot be sent to its server waits for it, and its row says so.
    runtime.click("two/card/row-settle");
    // The answer comes from the connection's own thread, which no count of frames waits for.
    until(&mut runtime, "the waiting change", |runtime| {
        let kept = runtime.state.machines.parked(&id_b).expect("beside");
        (kept.view.shell.thread("two")).is_some_and(|row| row.pending)
    });
    assert_eq!(runtime.state.machines.current.as_ref(), Some(&id_a));
    drop(runtime);
    drop(silent);
    tokio.block_on(a.kill());
}

/// Waits until the server that is not shown has answered. Before that its rows are the kept copy,
/// which is drawn like any other: a drop does nothing to them, and a settle waits in the outbox.
fn until_beside_is_live(runtime: &mut Runtime<App>, id: &str) {
    until(runtime, "the other server's own list", |runtime| {
        runtime.state.machines.parked(id).is_some_and(|there| {
            matches!(there.view.connection, Connection::Connected { .. })
                && !there.view.shell.copied
        })
    });
}

/// Presses it once it takes a press: a row on its way out still answers `find`, and the one that
/// comes back may not be there yet.
fn press_once_live(runtime: &mut Runtime<App>, key: &str) {
    let start = Instant::now();
    while let Err(error) = runtime.try_click(key) {
        assert!(start.elapsed() < PATIENCE, "{error}");
        runtime.frame(FRAME);
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn what_is_done_to_a_row_of_another_server_is_done_there() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second, own) = (Home::new(), Home::new(), Home::new());
    let (a, link_a) = serve(&tokio, &first, "one", "First thread");
    let (b, link_b) = serve(&tokio, &second, "two", "Second thread");
    let store = Store::in_home(&own.path().join("home"));
    let (id_a, id_b) = pair_both(&store, &link_a, &link_b);
    let mut runtime = started(&store);
    until(&mut runtime, "both servers' threads", |runtime| {
        open(runtime) == Some("two") && runtime.find("one/card/row-settle").is_some()
    });
    until_beside_is_live(&mut runtime, &id_a);
    let stays = |runtime: &Runtime<App>| {
        assert_eq!(open(runtime), Some("two"));
        assert_eq!(runtime.state.machines.current.as_ref(), Some(&id_b));
    };

    // Its buttons.
    runtime.click("one/card/row-settle");
    // It is offered back though its server is not shown.
    until(&mut runtime, "the offer, and the row gone", |runtime| {
        runtime.find("undo-last").is_some() && runtime.find("one/card").is_none()
    });
    runtime.click("undo-last");
    until(&mut runtime, "taken back by Undo", |runtime| {
        runtime.find("one/card/row-settle").is_some() && runtime.find("undo-last").is_none()
    });
    assert_eq!(open(&runtime), Some("two"));
    press_once_live(&mut runtime, "one/card/row-settle");
    until(&mut runtime, "it is settled", |runtime| {
        runtime.find("one/card").is_none()
    });
    stays(&runtime);
    runtime.click("Settled");
    settle(&mut runtime);
    press_once_live(&mut runtime, "one/card/row-back");
    until(&mut runtime, "it is back", |runtime| {
        runtime.find("one/card/row-settle").is_some()
    });
    stays(&runtime);

    // Its menu, and the field it puts in the row.
    right_click(&mut runtime, "one");
    choose(&mut runtime, "Rename…");
    enter(&mut runtime, "Renamed there");
    until(&mut runtime, "the new title", |runtime| {
        let there = runtime.state.machines.parked(&id_a).expect("beside");
        let row = there.view.shell.thread("one");
        row.is_some_and(|row| row.title == "Renamed there")
    });
    stays(&runtime);

    // The question before a removal is over the shown server's screen.
    right_click(&mut runtime, "one");
    choose(&mut runtime, "Delete…");
    assert!(runtime.find("delete-cancel").is_some());
    wait_out_a_double_click(&mut runtime);
    runtime.click("delete-cancel");
    settle(&mut runtime);
    assert!(runtime.find("delete-cancel").is_none());
    stays(&runtime);

    // The filter by project has the projects of both, and hides the other server's threads.
    runtime.click("project-list");
    settle(&mut runtime);
    let theirs = format!("scope:{id_a}:");
    let choice = { runtime.elements().into_iter() }
        .find(|one| one.path.contains(&theirs))
        .expect("the other server's project");
    runtime.click(&choice.path);
    settle(&mut runtime);
    assert!(runtime.find("one/card").is_some());
    assert!(runtime.find("two/card").is_none());
    stays(&runtime);
    runtime.click("project-list");
    settle(&mut runtime);
    runtime.click("scope-all");
    settle(&mut runtime);
    assert!(runtime.find("two/card").is_some());

    // The search finds it, and Return goes to it.
    runtime.click("search");
    settle(&mut runtime);
    for letter in "Renamed".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    until(&mut runtime, "the result", |runtime| {
        runtime.find("found:one").is_some()
    });
    assert!(runtime.find("found:two").is_none());
    runtime.key(KeyEvent::from(Key::Enter));
    until(&mut runtime, "the thread on its server", |runtime| {
        open(runtime) == Some("one")
    });
    assert_eq!(runtime.state.machines.current.as_ref(), Some(&id_a));
    // The words stay in the field over there.
    let shown = runtime.state.main().expect("the screen");
    assert_eq!(&*shown.search.text, "Renamed");

    drop(runtime);
    tokio.block_on(async {
        a.kill().await;
        b.kill().await;
    });
}

/// Two servers may have a project of one id: a found thread has the icon of its own one.
#[test]
fn a_found_thread_has_the_icon_of_its_own_servers_project() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second, own) = (Home::new(), Home::new(), Home::new());
    let (a, session_a, link_a) = serve_signed_in(&tokio, &first, "one", "First thread");
    let (b, session_b, link_b) = serve_signed_in(&tokio, &second, "two", "Second thread");
    tokio.block_on(async {
        for (session, emoji) in [(&session_a, "🦀"), (&session_b, "🐝")] {
            let change = serde_json::json!({
                "type": "project.update", "commandId": "command-icon", "projectId": PROJECT,
                "projectIcon": {"kind": "emoji", "emoji": emoji},
            });
            call(session, "projects.mutate", &change).await;
        }
    });
    let store = Store::in_home(&own.path().join("home"));
    pair_both(&store, &link_a, &link_b);
    let mut runtime = started(&store);
    until(&mut runtime, "both servers' threads", |runtime| {
        open(runtime) == Some("two") && runtime.find("one/card").is_some()
    });
    runtime.click("search");
    settle(&mut runtime);
    for letter in "thread".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    let drawn = |runtime: &Runtime<App>, row: &str, emoji: &str| {
        let mut elements = runtime.elements().into_iter();
        elements.any(|one| one.path.contains(row) && format!("{one:?}").contains(emoji))
    };
    until(&mut runtime, "both rows with their icons", |runtime| {
        drawn(runtime, "found:one", "🦀") && drawn(runtime, "found:two", "🐝")
    });
    assert!(!drawn(&runtime, "found:one", "🐝"));

    drop(runtime);
    tokio.block_on(async {
        a.kill().await;
        b.kill().await;
    });
}

#[test]
fn the_search_finds_a_machines_threads_by_its_name() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second, own) = (Home::new(), Home::new(), Home::new());
    let (a, link_a) = serve(&tokio, &first, "one", "First thread");
    let (b, link_b) = serve(&tokio, &second, "two", "Second thread");
    let store = Store::in_home(&own.path().join("home"));
    pair_both(&store, &link_a, &link_b);
    let mut runtime = started(&store);
    until(&mut runtime, "both servers' threads", |runtime| {
        open(runtime) == Some("two") && runtime.find("one/card").is_some()
    });
    let machine = runtime
        .state
        .main()
        .expect("the screen")
        .environment
        .clone();
    assert!(!machine.is_empty());
    runtime.click("search");
    settle(&mut runtime);
    for letter in machine.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    // Both test servers run on this machine, so its name finds the threads of both.
    until(&mut runtime, "the machine's threads", |runtime| {
        runtime.find("found:one").is_some() && runtime.find("found:two").is_some()
    });

    drop(runtime);
    tokio.block_on(async {
        a.kill().await;
        b.kill().await;
    });
}

/// The settings page's list has the projects of both, and a press opens the project's page without
/// going to its server.
#[test]
fn a_project_of_another_server_is_set_up_from_the_list() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second, own) = (Home::new(), Home::new(), Home::new());
    let (a, link_a) = serve(&tokio, &first, "one", "First thread");
    let (b, link_b) = serve(&tokio, &second, "two", "Second thread");
    let store = Store::in_home(&own.path().join("home"));
    let (id_a, id_b) = pair_both(&store, &link_a, &link_b);
    let mut runtime = started(&store);
    until(&mut runtime, "both servers' threads", |runtime| {
        open(runtime) == Some("two") && runtime.find("one/card").is_some()
    });
    let main = runtime.state.main_mut().expect("the screen");
    main.open_settings(Page::Projects);
    let theirs = format!("open-project-{id_a}:{PROJECT}");
    until(&mut runtime, "the other server's project", |runtime| {
        runtime.find(&theirs).is_some()
    });
    // Two of one name: the shown machine's first, and each says its machine and its folder.
    let own = format!("open-project-{PROJECT}");
    let place = |key: &str| {
        let row = runtime.find(key).expect("a project");
        let all = runtime.elements();
        let said = all.iter().filter(|one| one.path.contains(key));
        let mut said = said.filter_map(|one| one.text.clone());
        let place = said.rfind(|words| words.contains(" · "));
        (row.1, place.expect("its machine and folder"))
    };
    let ((at, said), (below, theirs_said)) = (place(&own), place(&theirs));
    assert!(at < below);
    assert_ne!(said, theirs_said);
    assert_eq!(runtime.state.machines.current.as_ref(), Some(&id_b));
    runtime.click(&theirs);
    until(&mut runtime, "its page", |runtime| {
        runtime.find("project-name").is_some()
    });
    // The window stays on the server that is shown; the page is that of the project's server,
    // which has the project open, and the settings that are shown are about it.
    assert_eq!(runtime.state.machines.current.as_ref(), Some(&id_b));
    let shown = runtime.state.main().expect("the screen");
    assert_eq!(shown.settings_about(), Some(id_a.as_str()));
    let far = runtime.state.machines.parked(&id_a).expect("beside");
    assert!(far.project_page().is_some());
    assert!(shown.project_page().is_none());

    drop(runtime);
    tokio.block_on(async {
        a.kill().await;
        b.kill().await;
    });
}

/// Off, two checkouts of one repository are two projects; on again, they are joined as they were.
#[test]
fn the_switch_of_project_grouping_splits_and_joins_the_projects() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second, own) = (Home::new(), Home::new(), Home::new());
    checkout(&first);
    checkout(&second);
    let (a, link_a) = serve(&tokio, &first, "one", "First thread");
    let (b, link_b) = serve(&tokio, &second, "two", "Second thread");
    let store = Store::in_home(&own.path().join("home"));
    pair_both(&store, &link_a, &link_b);
    let mut runtime = started(&store);
    until(&mut runtime, "both servers' threads", |runtime| {
        open(runtime) == Some("two") && runtime.find("one/card").is_some()
    });
    let go = |runtime: &mut Runtime<App>, page: Page| {
        let main = runtime.state.main_mut().expect("the screen");
        main.open_settings(page);
        settle(runtime);
    };
    let press = |runtime: &mut Runtime<App>, key: &'static str| {
        go(runtime, Page::General);
        runtime.update(|_, tx| tx.scroll_center(key.to_owned()));
        settle(runtime);
        runtime.click(key);
        settle(runtime);
    };
    let kept = |store: &Store| store.device().value("sidebarProjectGroupingMode");

    // Whether the project's page lists the other checkout with this one.
    let joined = |runtime: &mut Runtime<App>| {
        go(runtime, Page::Projects);
        let main = runtime.state.main_mut().expect("the screen");
        main.open_project_page(PROJECT);
        settle(runtime);
        runtime.find("checkout-grouping-1-trigger").is_some()
    };

    // Joined by folder, which switching on again gives back.
    let main = runtime.state.main_mut().expect("the screen");
    main.keep_preference(
        "sidebarProjectGroupingMode",
        serde_json::json!("repository_path"),
    );
    go(&mut runtime, Page::Projects);
    let main = runtime.state.main_mut().expect("the screen");
    main.open_project_page(PROJECT);
    until(&mut runtime, "both checkouts of the project", |runtime| {
        runtime.find("checkout-grouping-1-trigger").is_some()
    });

    press(&mut runtime, "set-project-grouping");
    assert_eq!(kept(&store), "separate");
    assert!(!joined(&mut runtime));

    press(&mut runtime, "set-project-grouping");
    assert_eq!(kept(&store), "repository_path");
    assert!(joined(&mut runtime));

    // The arrow takes it to the web app's default.
    press(&mut runtime, "reset-project-grouping");
    assert_eq!(kept(&store), "repository");

    drop(runtime);
    tokio.block_on(async {
        a.kill().await;
        b.kill().await;
    });
}

/// The page lists the checkouts of the project; one kept separate leaves it, and comes back when it
/// follows the device again.
#[test]
fn a_checkout_has_its_own_grouping_rule() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second, own) = (Home::new(), Home::new(), Home::new());
    checkout(&first);
    checkout(&second);
    let (a, link_a) = serve(&tokio, &first, "one", "First thread");
    let (b, link_b) = serve(&tokio, &second, "two", "Second thread");
    let store = Store::in_home(&own.path().join("home"));
    let (_, id_b) = pair_both(&store, &link_a, &link_b);
    let mut runtime = started(&store);
    until(&mut runtime, "both servers' threads", |runtime| {
        open(runtime) == Some("two") && runtime.find("one/card").is_some()
    });
    let main = runtime.state.main_mut().expect("the screen");
    main.open_settings(Page::Projects);
    main.open_project_page(PROJECT);
    until(&mut runtime, "both checkouts of the project", |runtime| {
        runtime.find("checkout-grouping-1-trigger").is_some()
    });
    let rules = |store: &Store| store.device().value("sidebarProjectGroupingOverrides");

    // The first is the shown server's.
    // The checkouts are near the end of the page.
    runtime.wheel(800.0, 450.0, -2000.0);
    settle(&mut runtime);
    runtime.click("checkout-grouping-0-trigger");
    settle(&mut runtime);
    runtime.click("checkout-grouping-0-option-separate");
    settle(&mut runtime);
    let kept = rules(&store);
    let kept = kept.as_object().expect("overrides");
    assert_eq!(kept.values().collect::<Vec<_>>(), ["separate"]);
    assert!(kept.keys().all(|key| key.starts_with(&format!("{id_b}:"))));
    // It is a project of its own, so its page no longer lists the other checkout.
    assert!(runtime.find("checkout-grouping-0-trigger").is_some());
    assert!(runtime.find("checkout-grouping-1-trigger").is_none());

    runtime.wheel(800.0, 450.0, -2000.0);
    settle(&mut runtime);
    runtime.click("checkout-grouping-0-trigger");
    settle(&mut runtime);
    runtime.click("checkout-grouping-0-option-inherit");
    settle(&mut runtime);
    assert!(runtime.find("checkout-grouping-1-trigger").is_some());
    assert!(rules(&store).as_object().is_none_or(|kept| kept.is_empty()));

    drop(runtime);
    tokio.block_on(async {
        a.kill().await;
        b.kill().await;
    });
}

/// Makes the project's folder a checkout of one repository, the same on every server.
fn checkout(home: &Home) {
    let folder = home.path().join("project");
    git(&folder, &["init", "-q", "-b", "main"]);
    let remote = "git@github.com:acme/lantern.git";
    git(&folder, &["remote", "add", "origin", remote]);
}

/// The lines of the open list of projects that are of projects.
fn projects(runtime: &Runtime<App>) -> Vec<String> {
    { runtime.elements().into_iter() }
        .filter(|one| one.role == "menuitemcheckbox")
        .filter_map(|one| one.label)
        .filter(|label| label != "All projects")
        .collect()
}

/// The rows of the open palette.
fn options(runtime: &Runtime<App>) -> Vec<String> {
    { runtime.elements().into_iter() }
        .filter(|one| one.role == "option")
        .filter_map(|one| one.label)
        .collect()
}

#[test]
fn one_repository_is_one_project_and_the_thread_keys_go_through_every_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second, own) = (Home::new(), Home::new(), Home::new());
    checkout(&first);
    checkout(&second);
    let (a, link_a) = serve(&tokio, &first, "one", "First thread");
    let (b, link_b) = serve(&tokio, &second, "two", "Second thread");
    let store = Store::in_home(&own.path().join("home"));
    let (id_a, id_b) = pair_both(&store, &link_a, &link_b);
    let mut runtime = started(&store);
    until(&mut runtime, "both servers' threads", |runtime| {
        open(runtime) == Some("two") && runtime.find("one/card").is_some()
    });

    // Whether a server has its data on this computer is read from its configuration, which comes
    // after its threads on a stream of its own: a line read before says "Also on" of it.
    until(&mut runtime, "both configurations", |runtime| {
        let known =
            |main: &Main| main.server_config().value()["environment"]["environmentId"].is_string();
        let far = runtime.state.machines.parked(&id_a);
        runtime.state.main().is_some_and(known) && far.is_some_and(known)
    });
    runtime.click("project-list");
    // Each server says which repository its project is only after its list.
    until(&mut runtime, "one project", |runtime| {
        projects(runtime).len() == 1
    });
    let line = projects(&runtime).remove(0);
    // Both have their data here, so no other machine is said.
    assert_eq!(line, "Lighthouse");
    runtime.click(&format!("scope:{PROJECT}"));
    settle(&mut runtime);
    assert!(runtime.find("one/card").is_some() && runtime.find("two/card").is_some());

    // The newer thread is on top; the next one is the other server's, and after it comes the top.
    step(&mut runtime, false);
    until(&mut runtime, "the next thread", |runtime| {
        open(runtime) == Some("one")
    });
    assert_eq!(runtime.state.machines.current.as_ref(), Some(&id_a));
    step(&mut runtime, false);
    until(&mut runtime, "round to the top", |runtime| {
        open(runtime) == Some("two")
    });
    assert_eq!(runtime.state.machines.current.as_ref(), Some(&id_b));
    letter(&mut runtime, '2');
    until(&mut runtime, "the second of the list", |runtime| {
        open(runtime) == Some("one")
    });
    assert_eq!(runtime.state.machines.current.as_ref(), Some(&id_a));

    // The palette lists the threads of both and the repository once, and picking a thread of the
    // other server goes there.
    chord(&mut runtime);
    for words in ["thread", "lighthouse"] {
        for one in words.chars() {
            runtime.key(KeyEvent::from(Key::Text(one.to_string())));
        }
        settle(&mut runtime);
        let listed = options(&runtime);
        if words == "thread" {
            let has = |title: &str| listed.iter().any(|one| one.starts_with(title));
            assert!(has("First thread") && has("Second thread"), "{listed:?}");
            for _ in words.chars() {
                runtime.key(KeyEvent::from(Key::Backspace));
            }
        } else {
            let here = |one: &&String| *one == "Lighthouse" || one.starts_with("Lighthouse, ");
            let named = listed.iter().filter(here).count();
            assert_eq!(named, 1, "{listed:?}");
        }
    }
    for _ in "lighthouse".chars() {
        runtime.key(KeyEvent::from(Key::Backspace));
    }
    for one in "second".chars() {
        runtime.key(KeyEvent::from(Key::Text(one.to_string())));
    }
    settle(&mut runtime);
    runtime.key(KeyEvent::from(Key::Enter));
    until(&mut runtime, "the thread found", |runtime| {
        open(runtime) == Some("two")
    });
    assert_eq!(runtime.state.machines.current.as_ref(), Some(&id_b));
    assert!(runtime.find("palette").is_none());

    drop(runtime);
    tokio.block_on(async {
        a.kill().await;
        b.kill().await;
    });
}

/// Where a thread's card is.
fn card(runtime: &Runtime<App>, thread: &str) -> [f32; 4] {
    let card = format!("{thread}/card");
    let elements = runtime.elements();
    let found = elements.iter().find(|one| one.path.ends_with(&card));
    found.expect("the thread's row").rect
}

fn pinned(runtime: &Runtime<App>, thread: &str) -> bool {
    let card = format!("{thread}/card/");
    let elements = runtime.elements();
    let mut marks = elements.iter().filter(|one| one.path.ends_with("/unpin"));
    marks.any(|one| one.path.contains(&card))
}

fn above(runtime: &Runtime<App>, first: &str, second: &str) -> bool {
    card(runtime, first)[1] < card(runtime, second)[1]
}

/// Drags the card of `thread` to the upper part of the card of `onto`.
fn drag_above(runtime: &mut Runtime<App>, thread: &str, onto: &str) {
    let [x, y, _, h] = card(runtime, thread);
    let to = card(runtime, onto)[1] + 8.0;
    runtime.pointer_down(x + 40.0, y + h / 2.0);
    runtime.frame(FRAME);
    runtime.pointer_move(x + 40.0, to);
    settle(runtime);
    assert!(runtime.find("drop-line").is_some(), "no line");
    runtime.pointer_up(x + 40.0, to);
    settle(runtime);
}

#[test]
fn a_dragged_row_is_placed_among_the_threads_of_every_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second, own) = (Home::new(), Home::new(), Home::new());
    let (a, link_a) = serve(&tokio, &first, "one", "First thread");
    let (b, link_b) = serve(&tokio, &second, "two", "Second thread");
    let store = Store::in_home(&own.path().join("home"));
    let (id_a, id_b) = pair_both(&store, &link_a, &link_b);
    let mut runtime = started(&store);
    until(&mut runtime, "both servers' threads", |runtime| {
        open(runtime) == Some("two") && runtime.find("one/card").is_some()
    });
    until_beside_is_live(&mut runtime, &id_a);
    settle(&mut runtime);
    let (top, under) = if above(&runtime, "one", "two") {
        ("one", "two")
    } else {
        ("two", "one")
    };

    drag_above(&mut runtime, under, top);
    // It stands there at once, and nothing was opened.
    assert!(above(&runtime, under, top));
    assert_eq!(runtime.state.machines.current.as_ref(), Some(&id_b));
    assert!(runtime.find("drop-line").is_none());
    let words = runtime.state.main().expect("the screen").draft_words();
    assert!(!words.contains("t3-context"), "{words}");
    // Its server has it so: a second start reads that from there.
    let mut other = started(&store);
    until(&mut other, "the order from the servers", |other| {
        other.find("one/card").is_some()
            && other.find("two/card").is_some()
            && above(other, under, top)
    });
    drop(other);
    settle(&mut runtime);
    assert!(above(&runtime, under, top));

    // Pinned by its menu, the other can be given to the pinned block, which pins the one dragged.
    right_click(&mut runtime, under);
    choose(&mut runtime, "Pin");
    until(&mut runtime, "the pin", |runtime| pinned(runtime, under));
    drag_above(&mut runtime, top, under);
    until(&mut runtime, "both pinned", |runtime| {
        pinned(runtime, top) && above(runtime, top, under)
    });
    drop(runtime);

    // The order is the servers' now.
    let mut runtime = started(&store);
    until(&mut runtime, "the order after a start", |runtime| {
        pinned(runtime, "one") && pinned(runtime, "two") && above(runtime, top, under)
    });
    tokio.block_on(a.kill());
    tokio.block_on(b.kill());
}

#[test]
fn a_row_has_the_icon_of_its_servers_machine() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second, own) = (Home::new(), Home::new(), Home::new());
    let (a, session_a, link_a) = serve_signed_in(&tokio, &first, "one", "First thread");
    let (b, session_b, link_b) = serve_signed_in(&tokio, &second, "two", "Second thread");
    // What a server finds is the machine the test runs on, so each is told.
    let choose_icon = |session: &Session, kind: &str| {
        let payload = serde_json::json!({"patch": {"environmentIcon": kind}});
        let called = talia_native_testing::call(session, "server.updateSettings", &payload);
        tokio.block_on(called);
    };
    choose_icon(&session_a, "laptop");
    choose_icon(&session_b, "linux");
    let store = Store::in_home(&own.path().join("home"));
    pair_both(&store, &link_a, &link_b);

    let mut runtime = started(&store);
    until(&mut runtime, "each row's own icon", |runtime| {
        runtime.find("one/card/machine-laptop").is_some()
            && runtime.find("two/card/machine-linux").is_some()
    });
    // A row of the server that is not shown is drawn anew when its icon is changed.
    choose_icon(&session_a, "mac-studio");
    until(&mut runtime, "the new icon", |runtime| {
        runtime.find("one/card/machine-mac-studio").is_some()
    });
    drop(runtime);
    tokio.block_on(a.kill());
    tokio.block_on(b.kill());
}

#[test]
fn a_mark_on_a_row_of_another_server_opens_it_there() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second, own) = (Home::new(), Home::new(), Home::new());
    let (a, session, link_a) = serve_signed_in(&tokio, &first, "one", "First thread");
    let (b, link_b) = serve(&tokio, &second, "two", "Second thread");
    tokio.block_on(async {
        let link = serde_json::json!({
            "type": "thread.pull-request.link", "commandId": "command-link", "threadId": "one",
            "host": "github.com", "repository": "example/lighthouse", "number": 7,
            "url": "https://github.com/example/lighthouse/pull/7", "source": "manual",
        });
        talia_native_testing::call(&session, "orchestration.dispatchCommand", &link).await;
    });
    let store = Store::in_home(&own.path().join("home"));
    let (id_a, _) = pair_both(&store, &link_a, &link_b);

    let mut runtime = started(&store);
    until(&mut runtime, "the mark on the other row", |runtime| {
        open(runtime) == Some("two") && runtime.find("one/card/row-pull").is_some()
    });
    runtime.click("one/card/row-pull");
    until(&mut runtime, "its thread on its server", |runtime| {
        open(runtime) == Some("one")
    });
    assert_eq!(runtime.state.machines.current.as_ref(), Some(&id_a));
    drop(runtime);
    tokio.block_on(a.kill());
    tokio.block_on(b.kill());
}

/// The drafts in the list from the top: what each says, and the path of its row.
fn drafts(runtime: &Runtime<App>) -> Vec<(String, String)> {
    let mut rows: Vec<(f32, String, String)> = { runtime.elements().into_iter() }
        .filter_map(|one| {
            let name = one.accessible_name.as_deref()?;
            let (says, _) = name.split_once(", Unsent draft, ")?;
            Some((one.rect[1], says.to_owned(), one.path.to_string()))
        })
        .collect();
    rows.sort_by(|one, other| one.0.total_cmp(&other.0));
    { rows.into_iter() }
        .map(|(_, says, path)| (says, path))
        .collect()
}

fn says(runtime: &Runtime<App>) -> Vec<String> {
    drafts(runtime).into_iter().map(|(says, _)| says).collect()
}

fn draft_row(runtime: &Runtime<App>, words: &str) -> String {
    let found = drafts(runtime).into_iter().find(|(says, _)| says == words);
    found.unwrap_or_else(|| panic!("no draft {words}")).1
}

fn draft_menu(runtime: &mut Runtime<App>, words: &str) {
    // A row that comes or goes above moves this one: where it is counts when all stand still.
    settle(runtime);
    let row = draft_row(runtime, words);
    let (x, y) = runtime.find(&row).expect("the row");
    runtime.pointer_move(x, y);
    settle(runtime);
    runtime.secondary_down(x, y);
    runtime.secondary_up(x, y);
    settle(runtime);
}

/// A new thread of the shown server with these words in its field.
fn draft_with(runtime: &mut Runtime<App>, words: &str) {
    press_once_live(runtime, "new-thread");
    crate::take_the_current(runtime);
    until(runtime, "the new thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.new_draft().is_some()) && runtime.find("message").is_some()
    });
    write(runtime, words);
    settle(runtime);
}

#[test]
fn the_drafts_of_every_server_stand_above_the_threads_and_stay_on_their_own() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second, own) = (Home::new(), Home::new(), Home::new());
    let (a, link_a) = serve(&tokio, &first, "one", "First thread");
    let (b, link_b) = serve(&tokio, &second, "two", "Second thread");
    let store = Store::in_home(&own.path().join("home"));
    let (id_a, id_b) = pair_both(&store, &link_a, &link_b);
    let mut runtime = started(&store);
    until(&mut runtime, "both servers' threads", |runtime| {
        open(runtime) == Some("two") && runtime.find("one/card").is_some()
    });
    until_beside_is_live(&mut runtime, &id_a);
    let current = |runtime: &Runtime<App>| runtime.state.machines.current.clone();

    let shown_tab = |runtime: &Runtime<App>| {
        let main = runtime.state.main()?;
        Some(main.tab_pane()?.shown()?.content.key())
    };
    draft_with(&mut runtime, "Written on the second");
    let tab = shown_tab(&runtime);
    runtime.click("one/card");
    until(&mut runtime, "the first server", |runtime| {
        open(runtime) == Some("one")
    });
    assert_eq!(says(&runtime), ["Written on the second"]);
    draft_with(&mut runtime, "Written on the first");
    runtime.click("one/card");
    until(&mut runtime, "its thread", |runtime| {
        open(runtime) == Some("one")
    });
    // The latest begun first, whichever server has it.
    let both = ["Written on the first", "Written on the second"];
    assert_eq!(says(&runtime), both);

    // The keys through the list stop at both, and go to the server of each.
    // The other thread can stand between.
    for _ in 0..2 {
        if draft(&runtime).is_empty() {
            step(&mut runtime, true);
            settle(&mut runtime);
        }
    }
    assert_eq!(draft(&runtime), both[1]);
    assert_eq!(current(&runtime).as_ref(), Some(&id_b));
    assert_eq!(says(&runtime), both);
    step(&mut runtime, true);
    settle(&mut runtime);
    assert_eq!(draft(&runtime), both[0]);
    assert_eq!(current(&runtime).as_ref(), Some(&id_a));

    // So does a press, and what is typed then is the second one's.
    let row = draft_row(&runtime, both[1]);
    runtime.click(&row);
    settle(&mut runtime);
    assert_eq!(current(&runtime).as_ref(), Some(&id_b));
    assert!(tab.is_some());
    assert_eq!(shown_tab(&runtime), tab, "its tab is there again");
    write(&mut runtime, "!");
    assert_eq!(draft(&runtime), "Written on the second!");

    // The first one's is thrown away and taken back from here, and nothing of this one changes.
    draft_menu(&mut runtime, both[0]);
    choose(&mut runtime, "Discard draft");
    until(&mut runtime, "it is gone, and offered back", |runtime| {
        says(runtime) == [both[1]] && runtime.find("undo-last").is_some()
    });
    assert_eq!(draft(&runtime), "Written on the second!");
    assert_eq!(current(&runtime).as_ref(), Some(&id_b));
    runtime.click("undo-last");
    until(&mut runtime, "both again", |runtime| says(runtime) == both);
    assert_eq!(draft(&runtime), "Written on the second!");
    assert_eq!(current(&runtime).as_ref(), Some(&id_b));

    // One that is thrown away on its own server leaves the other.
    draft_menu(&mut runtime, both[1]);
    assert_eq!(says(&runtime), both, "both stay while a menu is open");
    choose(&mut runtime, "Discard draft");
    until(&mut runtime, "only the first one's", |runtime| {
        says(runtime) == [both[0]]
    });
    let there = runtime.state.machines.parked(&id_a).expect("beside");
    assert_eq!(there.listed_drafts()[0].preview, both[0]);

    drop(runtime);
    tokio.block_on(async {
        a.kill().await;
        b.kill().await;
    });
}

/// The Shift key goes down, or comes up.
fn shift(runtime: &mut Runtime<App>, down: bool) {
    let mods = Mods {
        shift: down,
        ..Mods::NONE
    };
    runtime.physical_input(PhysicalInput::Key {
        key: PhysicalKeyCode::ShiftLeft,
        mods,
        pressed: down,
        repeat: false,
        text: None,
        consumed_mods: Mods::NONE,
    });
    settle(runtime);
}

/// The rows of the open palette that say all of `words`: their key and what else stands in them.
fn rows_saying(runtime: &Runtime<App>, words: &[&str]) -> Vec<(String, String)> {
    let elements = runtime.elements();
    { elements.iter() }
        .filter(|row| row.role == "option" && !row.exiting)
        .filter_map(|row| {
            let within = elements
                .iter()
                .filter(|one| one.path.starts_with(&row.path));
            let says: String = within.map(|one| format!("{one:?}")).collect();
            let all = words.iter().all(|word| says.contains(word));
            all.then(|| (row.key.clone().unwrap_or_default(), says))
        })
        .collect()
}

/// "New thread" asks where: the projects of every server, each with where it is, the one in use
/// first. A thread of another server's is begun and sent there, and this one gets nothing.
#[test]
fn new_thread_offers_the_projects_of_every_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second, own) = (Home::new(), Home::new(), Home::new());
    let (a, link_a) = serve(&tokio, &first, "one", "First thread");
    let (b, link_b) = serve(&tokio, &second, "two", "Second thread");
    let store = Store::in_home(&own.path().join("home"));
    let (id_a, id_b) = pair_both(&store, &link_a, &link_b);
    let mut runtime = started(&store);
    until(&mut runtime, "both servers' threads", |runtime| {
        open(runtime) == Some("two") && runtime.find("one/card").is_some()
    });
    until_beside_is_live(&mut runtime, &id_a);
    let folder = |home: &Home| {
        let name = home.path().file_name().expect("a name");
        name.to_string_lossy().into_owned()
    };
    let (here, there) = (folder(&second), folder(&first));

    // With Shift it is begun at once where the open one is.
    shift(&mut runtime, true);
    press_once_live(&mut runtime, "new-thread");
    shift(&mut runtime, false);
    settle(&mut runtime);
    assert!(runtime.find("palette").is_none());
    assert!(main_of(&runtime).new_draft().is_some());
    press_once_live(&mut runtime, "new-thread");
    settle(&mut runtime);
    let current = rows_saying(&runtime, &["Current \u{b7} ", &here]);
    assert_eq!(current.len(), 1, "{:?}", options(&runtime));
    assert!(rows_saying(&runtime, &["Current \u{b7} ", &there]).is_empty());
    let theirs = rows_saying(&runtime, &[&there]);
    assert_eq!(theirs.len(), 1, "{:?}", options(&runtime));

    runtime.click(&theirs[0].0);
    until(&mut runtime, "a new thread there", |runtime| {
        let main = runtime.state.main();
        runtime.state.machines.current.as_ref() == Some(&id_a)
            && main.is_some_and(|main| main.new_draft().is_some())
            && runtime.find("message").is_some()
    });
    settle(&mut runtime);
    assert!(runtime.find("palette").is_none());
    let id = main_of(&runtime).thread_id().expect("a new thread");
    let id = id.to_owned();
    enter(&mut runtime, "Trim the wick");
    until(&mut runtime, "the thread on that server", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.new_draft().is_none() && main.view.shell.thread(&id).is_some())
    });
    let other = runtime.state.machines.parked(&id_b).expect("beside");
    assert!(other.view.shell.thread(&id).is_none());
    assert!(other.listed_drafts().is_empty());

    drop(runtime);
    tokio.block_on(async {
        a.kill().await;
        b.kill().await;
    });
}

/// Mod+N asks as the button does: the list, with the project in use first and "No project" after
/// it, and nothing is begun until one is chosen.
#[test]
fn mod_n_asks_where_and_begins_nothing() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second, own) = (Home::new(), Home::new(), Home::new());
    let (a, link_a) = serve(&tokio, &first, "one", "First thread");
    let (b, link_b) = serve(&tokio, &second, "two", "Second thread");
    let store = Store::in_home(&own.path().join("home"));
    let (id_a, _) = pair_both(&store, &link_a, &link_b);
    let mut runtime = started(&store);
    until(&mut runtime, "both servers' threads", |runtime| {
        open(runtime) == Some("two") && runtime.find("one/card").is_some()
    });
    until_beside_is_live(&mut runtime, &id_a);
    let name = second.path().file_name().expect("a name");
    let here = name.to_string_lossy().into_owned();

    let mods = Mods {
        cmd: true,
        ctrl: !cfg!(target_os = "macos"),
        logo: cfg!(target_os = "macos"),
        ..Mods::default()
    };
    runtime.key(KeyEvent {
        key: Key::Command('n'),
        mods,
    });
    settle(&mut runtime);
    assert!(main_of(&runtime).new_draft().is_none());
    let rows = rows_saying(&runtime, &[]);
    assert!(rows.len() >= 3, "{:?}", options(&runtime));
    let current = rows_saying(&runtime, &["Current \u{b7} ", &here]);
    assert_eq!(current.len(), 1, "{:?}", options(&runtime));
    assert_eq!(rows[0].0, current[0].0, "{:?}", options(&runtime));
    assert!(rows[1].1.contains("No project"), "{:?}", options(&runtime));

    runtime.key(KeyEvent::from(Key::Escape));
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(runtime.find("palette").is_none());
    assert!(main_of(&runtime).new_draft().is_none());
    assert_eq!(open(&runtime), Some("two"));

    drop(runtime);
    tokio.block_on(async {
        a.kill().await;
        b.kill().await;
    });
}

#[test]
fn after_a_settle_of_the_open_thread_the_next_of_the_whole_list_is_open() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second, own) = (Home::new(), Home::new(), Home::new());
    let (a, link_a) = serve(&tokio, &first, "one", "First thread");
    let (b, link_b) = serve(&tokio, &second, "two", "Second thread");
    let store = Store::in_home(&own.path().join("home"));
    let (id_a, id_b) = pair_both(&store, &link_a, &link_b);
    let mut runtime = started(&store);
    until(&mut runtime, "both servers' threads", |runtime| {
        open(runtime) == Some("two") && runtime.find("one/card/row-settle").is_some()
    });
    until_beside_is_live(&mut runtime, &id_a);
    settle(&mut runtime);

    // The lower of the two is opened, so that the next one is at the top and of the other server.
    let top = |runtime: &Runtime<App>, key: &str| runtime.find(key).expect("its row").1;
    let (upper, lower) = if top(&runtime, "one/card") < top(&runtime, "two/card") {
        (("one", &id_a), ("two", &id_b))
    } else {
        (("two", &id_b), ("one", &id_a))
    };
    if open(&runtime) != Some(lower.0) {
        runtime.click(&format!("{}/card", lower.0));
        until(&mut runtime, "the lower one", |runtime| {
            open(runtime) == Some(lower.0)
        });
    }
    until_beside_is_live(&mut runtime, upper.1);
    wait_out_a_double_click(&mut runtime);
    press_once_live(&mut runtime, &format!("{}/card/row-settle", lower.0));
    until(
        &mut runtime,
        "the next one, of the other server",
        |runtime| open(runtime) == Some(upper.0),
    );
    assert_eq!(runtime.state.machines.current.as_ref(), Some(upper.1));

    // None is left: a new thread, where the settled one was.
    until_beside_is_live(&mut runtime, lower.1);
    wait_out_a_double_click(&mut runtime);
    press_once_live(&mut runtime, &format!("{}/card/row-settle", upper.0));
    until(&mut runtime, "a new thread", |runtime| {
        runtime
            .state
            .main()
            .is_some_and(|main| main.new_draft().is_some())
    });
    assert_eq!(runtime.state.machines.current.as_ref(), Some(upper.1));
    drop(runtime);
    tokio.block_on(a.kill());
    tokio.block_on(b.kill());
}

/// The filter by project, over the projects of two servers of which the first is taken for one of
/// another machine: its label and its sign, and the second one's label. With `remote`, both
/// projects are copies of one repository.
fn filter_of_two(remote: Option<&str>) {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second, own) = (Home::new(), Home::new(), Home::new());
    for home in [&first, &second] {
        if let Some(url) = remote {
            git(&home.path().join("project"), &["init", "-q"]);
            git(
                &home.path().join("project"),
                &["remote", "add", "origin", url],
            );
        }
    }
    let (_a, link_a) = serve(&tokio, &first, "one", "First thread");
    let (_b, link_b) = serve(&tokio, &second, "two", "Second thread");
    let store = Store::in_home(&own.path().join("home"));
    let (id_a, _) = pair_both(&store, &link_a, &link_b);
    // The servers of a test have their data on this machine. Without its own id beside it, the
    // first one's is not taken for this machine's.
    std::fs::remove_file(first.path().join("base/userdata/environment-id")).expect("the id");

    let mut runtime = started(&store);
    until(&mut runtime, "both servers' threads", |runtime| {
        open(runtime) == Some("two") && runtime.find("one/card").is_some()
    });
    runtime.click("project-list");
    settle(&mut runtime);
    let elements = runtime.elements();
    let rows: Vec<_> = elements
        .iter()
        .filter(|one| one.role == "menuitemcheckbox" && one.key.as_deref() != Some("scope-all"))
        .filter_map(|one| Some((one.key.as_deref()?, one.label.as_deref()?, &one.path)))
        .collect();
    let signs = |of: &str| {
        let inside = elements.iter().filter(|one| one.path.starts_with(of));
        let found = inside.filter_map(|one| one.key.as_deref());
        found.filter(|key| key.starts_with("machine-")).count()
    };
    let there = &runtime
        .state
        .machines
        .parked(&id_a)
        .expect("beside")
        .environment;
    if remote.is_some() {
        let [(_, label, path)] = rows[..] else {
            panic!("one line for the two copies: {rows:?}");
        };
        assert!(label.ends_with(&format!(", Also on {there}")), "{label:?}");
        assert_eq!(signs(path), 1);
    } else {
        assert_eq!(rows.len(), 2, "{rows:?}");
        for (key, label, path) in rows {
            if key.contains(&id_a) {
                assert_eq!(label, format!("Lighthouse, On {there}"));
                assert_eq!(signs(path), 1);
            } else {
                // The one that is here has its name and nothing else.
                assert_eq!(label, "Lighthouse");
                assert_eq!(signs(path), 0);
            }
        }
    }
}

/// A sign says that a project is on another machine, and the name keeps its room
/// (`ProjectEnvironmentBadge`).
#[test]
fn a_project_of_another_machine_has_its_sign_in_the_filter() {
    filter_of_two(None);
}

#[test]
fn a_repository_on_this_machine_and_another_says_also_on() {
    filter_of_two(Some("git@example.invalid:keeper/lighthouse.git"));
}

/// Which server is shown, and what on it: a page's name, or the open thread.
fn standing(runtime: &Runtime<App>, first: &str) -> (&'static str, String) {
    let server = if runtime.state.machines.current.as_deref() == Some(first) {
        "first"
    } else {
        "second"
    };
    let main = runtime.state.main().expect("the main screen");
    let shown = main.page().map(|page| format!("{page:?}"));
    (
        server,
        shown
            .or_else(|| open(runtime).map(str::to_owned))
            .unwrap_or_default(),
    )
}

#[test]
fn back_and_forward_go_through_the_places_of_every_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second, own) = (Home::new(), Home::new(), Home::new());
    let (a, link_a) = serve(&tokio, &first, "one", "First thread");
    let (b, link_b) = serve(&tokio, &second, "two", "Second thread");
    let store = Store::in_home(&own.path().join("home"));
    let (id_a, id_b) = pair_both(&store, &link_a, &link_b);
    let mut runtime = started(&store);
    until(&mut runtime, "both servers' threads", |runtime| {
        open(runtime) == Some("two") && runtime.find("one/card").is_some()
    });
    until_beside_is_live(&mut runtime, &id_a);
    let goes = |runtime: &mut Runtime<App>, key: &str, server: &str, shown: &str| {
        runtime.click(key);
        until(runtime, &format!("{key} to {server} {shown}"), |runtime| {
            standing(runtime, &id_a) == (server, shown.to_owned())
        });
    };

    // A thread of the other server, and back to the one that was left.
    goes(&mut runtime, "one/card", "first", "one");
    goes(&mut runtime, "back", "second", "two");
    goes(&mut runtime, "forward", "first", "one");
    goes(&mut runtime, "back", "second", "two");

    // A page of the first server is a place too, and stays in the row when that server is left.
    goes(&mut runtime, "one/card", "first", "one");
    goes(&mut runtime, "open-pulls", "first", "Pulls");
    goes(&mut runtime, "two/card", "second", "two");
    goes(&mut runtime, "back", "first", "Pulls");
    goes(&mut runtime, "back", "first", "one");
    goes(&mut runtime, "back", "second", "two");
    assert!(!runtime.state.main().expect("shown").can_go(true));
    goes(&mut runtime, "forward", "first", "one");
    goes(&mut runtime, "forward", "first", "Pulls");
    goes(&mut runtime, "forward", "second", "two");
    assert!(!runtime.state.main().expect("shown").can_go(false));

    // A server that is removed takes its places with it.
    goes(&mut runtime, "one/card", "first", "Pulls");
    crate::beside::open_conversation(&mut runtime);
    assert!(runtime.state.main().expect("shown").can_go(true));
    runtime.click("environments");
    runtime.click(&format!("remove-environment:{id_b}"));
    runtime.click("remove-confirm");
    assert!(runtime.state.machines.parked(&id_b).is_none());
    assert_eq!(open(&runtime), Some("one"));
    // What stays is the first server's own places.
    let escape = KeyEvent {
        key: Key::Escape,
        mods: Default::default(),
    };
    runtime.key(escape);
    settle(&mut runtime);
    goes(&mut runtime, "back", "first", "Pulls");
    goes(&mut runtime, "back", "first", "one");
    assert!(!runtime.state.main().expect("shown").can_go(true));
    drop(runtime);
    tokio.block_on(a.kill());
    tokio.block_on(b.kill());
}

/// Opens a thread of the server that is not shown from outside the list, and goes Back: to where
/// one was, not to what that server happened to have open.
fn back_from_a_thread_of_another_server(reach: impl FnOnce(&mut Runtime<App>, String)) {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second, own) = (Home::new(), Home::new(), Home::new());
    let (a, link_a) = serve(&tokio, &first, "one", "First thread");
    let (b, session, link_b) = serve_signed_in(&tokio, &second, "two", "Second thread");
    let store = Store::in_home(&own.path().join("home"));
    let (id_a, id_b) = pair_both(&store, &link_a, &link_b);
    tokio.block_on(b.create_thread(&session, "three", "Third thread"));
    let mut runtime = started(&store);
    until(&mut runtime, "both servers' threads", |runtime| {
        runtime.find("three/card").is_some() && runtime.find("one/card").is_some()
    });
    until_beside_is_live(&mut runtime, &id_a);
    let stands = |runtime: &mut Runtime<App>, what: &str, server: &str, shown: &str| {
        until(runtime, &format!("{what}: {server} {shown}"), |runtime| {
            standing(runtime, &id_a) == (server, shown.to_owned())
        });
    };
    runtime.click("two/card");
    stands(&mut runtime, "a press", "second", "two");
    runtime.click("one/card");
    stands(&mut runtime, "a press", "first", "one");

    reach(&mut runtime, id_b);
    stands(&mut runtime, "reached", "second", "three");
    runtime.click("back");
    stands(&mut runtime, "back", "first", "one");
    runtime.click("back");
    stands(&mut runtime, "back again", "second", "two");
    drop(runtime);
    tokio.block_on(a.kill());
    tokio.block_on(b.kill());
}

#[test]
fn back_from_a_clicked_notification_goes_where_one_was() {
    back_from_a_thread_of_another_server(|runtime, server| {
        let thread = "three".to_owned();
        let of = Told { server, thread };
        runtime.update(|app, tx| clicked(app, &of, tx));
    });
}

#[test]
fn back_from_a_moved_thread_goes_where_one_was() {
    back_from_a_thread_of_another_server(|runtime, server| {
        runtime.update(|app, tx| app.open_moved(&server, "three", tx));
    });
}
