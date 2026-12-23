//! The reports that the app is looked at.

use rune::{Env, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::{SIZE, host_with};
use talia_native_client::Store;
use talia_native_testing::{Home, Server};

use crate::server::{now, until};
use crate::window::main_of;
use crate::{FRAME, enter, scene, settle};

fn reports(runtime: &Runtime<App>) -> Vec<Value> {
    main_of(runtime).activity.said.clone()
}

#[test]
fn the_app_says_what_it_shows_and_again_when_the_window_is_left() {
    let mut runtime = scene("tools");
    let first = reports(&runtime);
    assert_eq!(first.len(), 1, "{first:?}");
    assert_eq!(first[0]["visible"], true);
    assert_eq!(first[0]["focused"], true);
    assert_eq!(first[0]["scopes"][0], json!({"type": "provider-status"}));
    let folder = main_of(&runtime)
        .thread_row()
        .expect("a thread")
        .cwd
        .clone();
    assert_eq!(
        first[0]["scopes"][1],
        json!({"type": "vcs-status", "cwd": folder})
    );
    // At rest nothing more is said.
    settle(&mut runtime);
    assert_eq!(reports(&runtime).len(), 1);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.set_viewing(false);
    });
    settle(&mut runtime);
    let after = reports(&runtime);
    assert_eq!(after.len(), 2, "{after:?}");
    assert_eq!(after[1]["focused"], false);
    assert_eq!(after[1]["clientId"], after[0]["clientId"]);
}

#[test]
fn a_real_server_takes_the_reports() {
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
    until(&mut runtime, "a report taken", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.activity.taken > 0 && main.thread().is_some())
    });
    drop(runtime);
    tokio.block_on(server.kill());
}
