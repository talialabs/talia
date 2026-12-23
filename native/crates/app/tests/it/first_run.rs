//! The first start: a server on this computer, with the real program in a temporary home.

use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::time::Duration;

use rune::{Env, Runtime};
use talia_native::app::App;
use talia_native::{SIZE, host_with};
use talia_native_client::connection::State as Connection;
use talia_native_client::first_run::{Local, record};
use talia_native_client::{Store, http};
use talia_native_testing::{Home, server_program};

use crate::FRAME;
use crate::server::{now, until};

fn local(home: &Home, program: PathBuf) -> Local {
    let user = home.path().join("home");
    // Not the machine's: the server would start the agents installed on it.
    let path = std::ffi::OsString::from("/usr/bin:/bin");
    Local {
        program: Some(program),
        base_dir: home.path().join("base"),
        config_home: Some(user.join(".config")),
        env: Some(vec![
            ("PATH".into(), path),
            ("HOME".into(), user.clone().into_os_string()),
        ]),
        home: user,
        first_port: Some(0),
        first_delay: Duration::from_millis(1),
    }
}

fn start(home: &Home, program: PathBuf) -> Runtime<App> {
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.state.look_after(local(home, program));
    runtime.frame(FRAME);
    runtime
}

fn says(runtime: &Runtime<App>, words: &str) -> bool {
    let mut elements = runtime.elements().into_iter();
    elements.any(|element| {
        let name = element.accessible_name;
        name.is_some_and(|name| name.contains(words))
    })
}

fn connected(runtime: &Runtime<App>) -> bool {
    runtime.state.main().is_some_and(|main| {
        matches!(main.view.connection, Connection::Connected { .. }) && main.view.shell.loaded
    })
}

fn answers(origin: &str) -> bool {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime");
    runtime.block_on(http::environment(origin)).is_ok()
}

#[test]
fn the_app_starts_a_server_and_brings_it_back() {
    let home = Home::new();
    let base = home.path().join("base");
    let mut runtime = start(&home, server_program());
    assert!(says(&runtime, "Starting talia on this computer"));
    until(&mut runtime, "the server", connected);

    let first = record(&base).expect("its record");
    let killed = std::process::Command::new("kill")
        .args(["-KILL", &first.pid.to_string()])
        .status();
    assert!(killed.is_ok_and(|status| status.success()));
    until(&mut runtime, "another server", |_| {
        record(&base).is_some_and(|record| record.pid != first.pid)
    });
    until(&mut runtime, "the connection", |runtime| {
        connected(runtime)
            && runtime
                .state
                .main()
                .is_some_and(|main| main.connection_banner().is_none())
    });

    // The server is removed here: the app offers to sign in to it again, and does not by itself.
    let id = runtime.state.machines.current.clone().expect("a server");
    runtime.click("environments");
    runtime.click(&format!("remove-environment:{id}"));
    runtime.click("remove-confirm");
    until(&mut runtime, "the offer", |runtime| {
        says(runtime, "Connect to this computer")
    });
    runtime.click("here-connect");
    until(&mut runtime, "the server again", connected);

    // It ends with the app.
    let origin = record(&base).expect("its record").origin;
    drop(runtime);
    assert!(!answers(&origin));
}

#[test]
fn a_server_that_does_not_start_is_spoken_of_and_can_be_tried_again() {
    let home = Home::new();
    let script = home.path().join("talia");
    let starts = home.path().join("starts");
    let text = format!(
        "#!/bin/sh\necho start >> '{}'\necho 'it would not start' >&2\nexit 1\n",
        starts.display()
    );
    std::fs::write(&script, text).expect("the script");
    let run = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(&script, run).expect("a program");
    let mut runtime = start(&home, script);
    let count = || {
        let starts = std::fs::read_to_string(&starts).unwrap_or_default();
        starts.lines().count()
    };

    until(&mut runtime, "the failure", |runtime| {
        says(runtime, "did not start")
    });
    assert!(says(&runtime, "it would not start"));
    assert_eq!(count(), 5);
    runtime.click("here-retry");
    until(&mut runtime, "the second round", |_| count() == 10);
}

// ---- Review of 2c3041902 ----

/// Somebody whose server is elsewhere pastes its link while the app starts one here.
#[test]
fn review_a_link_that_is_being_typed_is_not_taken_away() {
    let home = Home::new();
    let mut runtime = start(&home, server_program());
    runtime.click("link");
    let link = "http://elsewhere.example:4773/pair#tok";
    for letter in link.chars() {
        let key = rune::Key::Text(letter.to_string());
        runtime.key(rune::KeyEvent::from(key));
    }
    runtime.frame(FRAME);
    let typed = |runtime: &Runtime<App>| match &runtime.state.screen {
        talia_native::app::Screen::Pairing(pairing) => Some(pairing.link.text.to_string()),
        talia_native::app::Screen::Main(_) => None,
    };
    assert_eq!(typed(&runtime).as_deref(), Some(link));
    until(&mut runtime, "the sign-in", |runtime| {
        runtime.state.here.status.as_ref().is_some_and(|status| {
            matches!(status, talia_native_client::first_run::Status::Ready { .. })
        })
    });
    assert_eq!(
        typed(&runtime).as_deref(),
        Some(link),
        "the typed link is gone"
    );
}

/// The app was signed in at an earlier start, and the person removes this computer.
#[test]
fn review_this_computer_does_not_come_back_after_it_was_removed() {
    let home = Home::new();
    let mut runtime = start(&home, server_program());
    until(&mut runtime, "the server", connected);
    drop(runtime);
    let mut runtime = start(&home, server_program());
    until(&mut runtime, "the server at the second start", connected);
    let id = runtime.state.machines.current.clone().expect("a server");
    runtime.click("environments");
    runtime.click(&format!("remove-environment:{id}"));
    runtime.click("remove-confirm");
    for _ in 0..1_000 {
        runtime.frame(FRAME);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        runtime.state.main().is_none(),
        "it signed in again by itself"
    );
}
