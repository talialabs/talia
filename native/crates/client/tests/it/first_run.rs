//! The server on this computer, with the real program in a temporary home.

use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::time::Duration;

use talia_native_client::first_run::{Local, Marker, Status, Supervisor, record};
use talia_native_client::{Session, Store, http};
use talia_native_testing::{Home, PATIENCE, Server, server_program};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

use crate::ONE_AT_A_TIME;

fn local(home: &Home) -> Local {
    let user = home.path().join("home");
    let path = std::env::var_os("PATH").unwrap_or_default();
    Local {
        program: Some(server_program()),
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

fn look_after(local: Local, store: &Store) -> (Supervisor, UnboundedReceiver<Status>) {
    let (tell, told) = unbounded_channel();
    let supervisor = Supervisor::start(local, store.clone(), move |status| {
        let _ = tell.send(status);
    });
    (supervisor.expect("a thread"), told)
}

/// The next that is not "starting".
async fn settled(told: &mut UnboundedReceiver<Status>) -> Status {
    loop {
        let status = tokio::time::timeout(PATIENCE, told.recv()).await;
        match status.expect("nothing was said").expect("it looks on") {
            Status::Starting => {}
            status => return status,
        }
    }
}

fn signed_in(status: Status) -> Session {
    match status {
        Status::Ready {
            session: Some(session),
            ..
        } => session,
        other => panic!("not signed in: {other:?}"),
    }
}

fn private(file: &Path) -> bool {
    let mode = std::fs::metadata(file)
        .expect("the file")
        .permissions()
        .mode();
    mode & 0o077 == 0
}

fn kill(pid: u32) {
    let done = std::process::Command::new("kill")
        .args(["-KILL", &pid.to_string()])
        .status();
    assert!(done.is_ok_and(|status| status.success()));
}

#[tokio::test]
async fn a_server_is_started_signed_in_to_started_again_and_ended() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let home = Home::new();
    let store = Store::in_home(&home.path().join("home"));
    let base = home.path().join("base");
    let (supervisor, mut told) = look_after(local(&home), &store);

    let session = signed_in(settled(&mut told).await);
    store.save(&session).expect("it is kept");
    let first = record(&base).expect("its record");
    let marker = Marker::read(&store);
    assert_eq!(
        marker.environment_id.as_ref(),
        Some(&session.environment_id)
    );
    assert_eq!(marker.pid, Some(first.pid));
    assert_eq!(marker.port, Some(first.port));
    let folder = home.path().join(if cfg!(target_os = "macos") {
        "home/Library/Application Support/talia desktop"
    } else {
        "home/.local/share/talia-desktop"
    });
    let output = folder.join("local-server.log");
    assert!(private(&output) && private(&folder.join("local-server.json")));

    // It ends: it comes back at the same address, and the sign-in still holds.
    kill(first.pid);
    while told.recv().await.expect("it looks on") != Status::Starting {}
    let again = settled(&mut told).await;
    let Status::Ready {
        origin,
        session: none,
        ..
    } = again
    else {
        panic!("it did not come back: {again:?}");
    };
    assert_eq!((origin, none), (first.origin.clone(), None));
    let second = record(&base).expect("its record");
    assert_ne!(second.pid, first.pid);

    // The pairing link was asked for, not printed.
    let printed = std::fs::read_to_string(output).expect("what it printed");
    assert!(!printed.contains("Pairing URL"), "{printed}");

    drop(supervisor);
    let gone = async {
        while http::environment(&second.origin).await.is_ok() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let gone = tokio::time::timeout(PATIENCE, gone).await;
    gone.expect("the server it started ends with it");
}

#[tokio::test]
async fn a_server_that_runs_is_used_and_left_running() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let home = Home::new();
    let server = Server::start(&home, 0).await;
    let base = home.path().join("base");
    let before = record(&base).expect("its record");
    let store = Store::in_home(&home.path().join("home"));
    let (supervisor, mut told) = look_after(local(&home), &store);

    let session = signed_in(settled(&mut told).await);
    assert_eq!(session.origin, server.origin);
    assert_eq!(record(&base), Some(before));
    assert_eq!(Marker::read(&store).pid, None);

    drop(supervisor);
    let answers = http::environment(&server.origin).await;
    answers.expect("it is not the app's to stop");
    server.kill().await;
}

#[tokio::test]
async fn a_server_left_by_an_app_that_was_killed_ends_with_the_next() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let home = Home::new();
    let server = Server::start(&home, 0).await;
    let left = record(&home.path().join("base")).expect("its record");
    let store = Store::in_home(&home.path().join("home"));
    // An app that is over.
    let mut over = std::process::Command::new("true").spawn().expect("true");
    over.wait().expect("it ends");
    let marker = Marker {
        pid: Some(left.pid),
        started_at: Some(left.started_at),
        by: Some(over.id()),
        ..Marker::default()
    };
    marker.write(&store).expect("written");
    let (supervisor, mut told) = look_after(local(&home), &store);
    signed_in(settled(&mut told).await);

    drop(supervisor);
    let gone = async {
        while http::environment(&server.origin).await.is_ok() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let gone = tokio::time::timeout(PATIENCE, gone).await;
    gone.expect("it is this app's now");
}

#[tokio::test]
async fn a_server_that_fails_at_once_is_not_started_for_ever() {
    let home = Home::new();
    let starts = home.path().join("starts");
    let script = home.path().join("talia");
    let text = format!(
        "#!/bin/sh\necho start >> '{}'\necho 'it would not start' >&2\nexit 1\n",
        starts.display()
    );
    std::fs::write(&script, text).expect("the script");
    let run = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(&script, run).expect("a program");
    let store = Store::in_home(&home.path().join("home"));
    let local = Local {
        program: Some(script),
        ..local(&home)
    };
    let (supervisor, mut told) = look_after(local, &store);
    let count = || {
        let starts = std::fs::read_to_string(&starts).unwrap_or_default();
        starts.lines().count()
    };

    for round in 1..=2 {
        let failed = settled(&mut told).await;
        let Status::Failed { reason, lines } = failed else {
            panic!("it did not give up: {failed:?}");
        };
        assert!(reason.contains("did not start"), "{reason}");
        assert_eq!(lines, ["it would not start"]);
        assert_eq!(count(), 5 * round);
        supervisor.try_again();
    }
}
