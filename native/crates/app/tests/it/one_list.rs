//! The one list of the threads of every server.

use std::net::TcpListener;

use rune::{Env, Key, KeyEvent, Runtime};
use talia_native::app::App;
use talia_native::{SIZE, host_with};
use talia_native_client::Store;
use talia_native_client::connection::State as Connection;
use talia_native_testing::{Home, PROJECT, Server};

use crate::keyboard::{letter, step};
use crate::machines::open;
use crate::palette::chord;
use crate::server::{now, until};
use crate::threads::{choose, git, right_click, wait_out_a_double_click};
use crate::{FRAME, enter, settle};

pub(crate) fn started(store: &Store) -> Runtime<App> {
    let host = host_with(store.clone(), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime
}

/// A real server with one project and one thread in it, and a link that pairs with it.
fn serve(
    tokio: &tokio::runtime::Runtime,
    home: &Home,
    thread: &str,
    title: &str,
) -> (Server, String) {
    tokio.block_on(async {
        let server = Server::start(home, 0).await;
        let session = server.pair().await;
        server.create_project(home, &session).await;
        server.create_thread(&session, thread, title).await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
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
    // A press that cannot be sent to its server fails at once, and says so where it is seen.
    runtime.click("two/card/row-settle");
    settle(&mut runtime);
    let said = runtime.state.main().expect("the screen").notices_said();
    assert!(
        said.iter()
            .any(|(_, title, _)| title == "Failed to settle thread"),
        "{said:?}"
    );
    assert_eq!(runtime.state.machines.current.as_ref(), Some(&id_a));
    drop(runtime);
    drop(silent);
    tokio.block_on(a.kill());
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
    let stays = |runtime: &Runtime<App>| {
        assert_eq!(open(runtime), Some("two"));
        assert_eq!(runtime.state.machines.current.as_ref(), Some(&id_b));
    };

    // Its buttons.
    runtime.click("one/card/row-settle");
    until(&mut runtime, "it is settled", |runtime| {
        runtime.find("one/card").is_none()
    });
    stays(&runtime);
    runtime.click("Settled");
    settle(&mut runtime);
    runtime.click("one/card/row-back");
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

    runtime.click("project-list");
    // Each server says which repository its project is only after its list.
    until(&mut runtime, "one project", |runtime| {
        projects(runtime).len() == 1
    });
    let line = projects(&runtime).remove(0);
    assert!(line.starts_with("Lighthouse on "), "{line}");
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
            let has = |title: &str| listed.iter().any(|one| one == title);
            assert!(has("First thread") && has("Second thread"), "{listed:?}");
            for _ in words.chars() {
                runtime.key(KeyEvent::from(Key::Backspace));
            }
        } else {
            let named = listed.iter().filter(|one| *one == "Lighthouse").count();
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
