//! The one list of the threads of every server.

use std::net::TcpListener;

use rune::{Env, Runtime};
use talia_native::app::App;
use talia_native::{SIZE, host_with};
use talia_native_client::Store;
use talia_native_client::connection::State as Connection;
use talia_native_testing::{Home, Server};

use crate::machines::open;
use crate::server::{now, until};
use crate::{FRAME, enter, settle};

fn started(store: &Store) -> Runtime<App> {
    let host = host_with(store.clone(), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime
}

#[test]
fn the_threads_of_every_server_are_in_one_list_and_a_press_goes_to_its_server() {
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

    let mut runtime = started(&store);
    runtime.click("link");
    enter(&mut runtime, &link_a);
    until(&mut runtime, "the first server", |runtime| {
        open(runtime) == Some("one")
    });
    let id_a = store.load().expect("a session").environment_id;
    runtime.click("environments");
    runtime.click("add-environment");
    runtime.click("link");
    enter(&mut runtime, &link_b);
    until(&mut runtime, "both in the list", |runtime| {
        open(runtime) == Some("two")
            && runtime.find("one/card").is_some()
            && runtime.find("two/card").is_some()
    });
    let id_b = store.load().expect("a session").environment_id;
    drop(runtime);

    // After a start the one that was not shown is in the list without being opened.
    let mut runtime = started(&store);
    until(&mut runtime, "both servers' threads", |runtime| {
        open(runtime) == Some("two") && runtime.find("one/card").is_some()
    });
    assert!(runtime.state.machines.parked(&id_a).is_some());
    // Its row is for opening it: what a row can do besides is of the shown server only.
    assert!(runtime.find("two/card/row-settle").is_some());
    assert!(runtime.find("one/card/row-settle").is_none());

    runtime.click("one/card");
    until(&mut runtime, "the thread on its server", |runtime| {
        open(runtime) == Some("one")
    });
    assert_eq!(runtime.state.machines.current.as_ref(), Some(&id_a));
    assert_eq!(store.load().expect("a session").environment_id, id_a);
    assert!(runtime.find("two/card").is_some());
    assert!(runtime.find("one/card/row-settle").is_some());
    assert!(runtime.find("two/card/row-settle").is_none());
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
    drop(runtime);
    drop(silent);
    tokio.block_on(a.kill());
}
