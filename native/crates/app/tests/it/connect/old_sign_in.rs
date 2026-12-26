//! The switch "Talia Connect" of a machine that the app was signed in to before it paired itself,
//! with a real server and a stand-in for the account.

use talia_native_client::connect::Control;
use talia_native_client::http;
use talia_native_testing::{Home, Server};

use super::stand_in::Real;
use super::*;

#[test]
fn an_old_sign_in_is_replaced_at_the_press_and_ends_once_the_app_goes_by_the_new_one() {
    let stage = Stage::new();
    // What is in the account's list would get a way of its own here.
    stage.there.unlinked.store(true, Ordering::SeqCst);
    let home = Home::new();
    let (server, old) = stage.threads.block_on(async {
        let server = Server::start(&home, 0).await;
        let old = server.issued(&home, &[]).await;
        (server, old)
    });
    let id = old.environment_id.clone();
    *stage.there.real.lock().expect("a server") = Some(Real {
        environment_id: id.clone(),
        origin: server.origin.clone(),
        code: String::new(),
    });
    let own = |session: &Session| stage.threads.block_on(http::own_session(session));
    let (old_id, _) = own(&old).expect("a session");
    stage.store().save(&old).expect("saved");

    let mut runtime = signed_in(&stage);
    until(&mut runtime, "the connection", |runtime| {
        is_connected(runtime, &id)
    });
    let main = runtime.state.main_mut().expect("its screen");
    main.open_settings(Page::Access);
    let control = |runtime: &Runtime<App>| {
        let row = runtime.state.main()?.connect_row()?;
        Some(row.control)
    };
    let off = Control::Switch {
        on: false,
        ready: true,
    };
    until(&mut runtime, "the switch", |runtime| {
        control(runtime) == Some(off)
    });
    // Nothing is done before the press.
    let saved = || stage.store().open(&id).expect("saved").expect("a token");
    assert_eq!(saved(), old);

    runtime.click("talia-connect");
    // The server takes no link of a service without `https`, as the stand-in. By then the app has
    // its new sign-in.
    until(&mut runtime, "the end of the press", |runtime| {
        let row = { runtime.state.main() }.and_then(|main| main.connect_row());
        let note = row.and_then(|row| row.note).unwrap_or_default();
        note.contains("secure absolute HTTPS URL")
    });
    let new = saved();
    assert_ne!(new, old);
    until(&mut runtime, "the end of the old one", |_| {
        stage.store().replaced_sign_ins(&id).is_empty()
    });
    own(&old).expect_err("it is over");
    let (new_id, scopes) = own(&new).expect("a session");
    assert_ne!(new_id, old_id);
    assert!(scopes.iter().any(|scope| scope == "relay:configure"));

    // Authorized clients has the one with the right, and not the one before.
    until(&mut runtime, "the list of clients", |runtime| {
        let main = runtime.state.main().expect("its screen");
        let devices = main.devices().unwrap_or_default();
        let has = |id: &str| devices.iter().find(|one| one.session_id == id);
        let right = "relay:configure".to_owned();
        has(&new_id).is_some_and(|one| one.scopes.contains(&right)) && has(&old_id).is_none()
    });

    // The app goes by the new one, now and after a restart.
    some_frames(&mut runtime);
    assert!(is_connected(&runtime, &id));
    until(&mut runtime, "the switch", |runtime| {
        control(runtime) == Some(off)
    });
    drop(runtime);
    let mut runtime = stage.app();
    until(&mut runtime, "the connection", |runtime| {
        is_connected(runtime, &id)
    });
    assert_eq!(saved(), new);
}
