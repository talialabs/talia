//! The server on this computer, with the real program in a temporary home.

use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::time::Duration;

use talia_native_client::first_run::{Local, Marker, Record, Status, Supervisor, record};
use talia_native_client::{Session, Store, http};
use talia_native_testing::{Home, PATIENCE, Server, server_path, server_program};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

use crate::ONE_AT_A_TIME;

fn local(home: &Home) -> Local {
    let user = home.path().join("home");
    let path = server_path(home);
    Local {
        program: Some(server_program()),
        base_dir: home.path().join("base"),
        config_home: Some(user.join(".config")),
        env: Some(vec![
            ("PATH".into(), path),
            ("HOME".into(), user.clone().into_os_string()),
            ("TALIA_AGENT_SCOPES".into(), "".into()),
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

    // Known a moment after it was said to be ready.
    let ends = async {
        while !supervisor.ends_with_it() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let ends = tokio::time::timeout(PATIENCE, ends).await;
    ends.expect("it is one that ends with the app");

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

/// What an app that is over wrote down of the server it started.
fn left_by_another(left: Record) -> Marker {
    let mut over = std::process::Command::new("true").spawn().expect("true");
    over.wait().expect("it ends");
    Marker {
        pid: Some(left.pid),
        started_at: Some(left.started_at),
        by: Some(over.id()),
        ..Marker::default()
    }
}

#[tokio::test]
async fn a_server_left_by_an_app_that_was_killed_ends_with_the_next() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let home = Home::new();
    let mut server = Server::start(&home, 0).await;
    let left = record(&home.path().join("base")).expect("its record");
    let store = Store::in_home(&home.path().join("home"));
    let marker = left_by_another(left);
    marker.write(&store).expect("written");
    let (supervisor, mut told) = look_after(local(&home), &store);
    signed_in(settled(&mut told).await);

    let quit = tokio::task::spawn_blocking(move || drop(supervisor));
    let ended = tokio::time::timeout(PATIENCE, server.ended()).await;
    ended.expect("it is this app's now");
    quit.await.expect("the app quits");
}

/// What starts after the app may need its data: the new version of an update does.
#[tokio::test]
async fn a_server_left_by_another_app_that_does_not_end_is_waited_for_and_then_killed() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let home = Home::new();
    let mut server = Server::start(&home, 0).await;
    let left = record(&home.path().join("base")).expect("its record");
    let store = Store::in_home(&home.path().join("home"));
    left_by_another(left).write(&store).expect("written");
    let (supervisor, mut told) = look_after(local(&home), &store);
    signed_in(settled(&mut told).await);

    server.freeze();
    let quit = tokio::task::spawn_blocking(move || drop(supervisor));
    let ended = tokio::time::timeout(PATIENCE, server.ended()).await;
    ended.expect("it is gone, as the app's own would be");
    quit.await.expect("the app quits");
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

// ---- Review of 2c3041902 ----

/// A program that is `first` at its first start and the real server after that.
fn at_first(home: &Home, first: &str) -> std::path::PathBuf {
    let script = home.path().join("talia");
    let text = format!(
        "#!/bin/sh\nif [ \"$1\" = serve ]; then echo start >> '{0}'; \
         if [ $(wc -l < '{0}') -eq 1 ]; then {first}; fi; fi\nexec '{1}' \"$@\"\n",
        home.path().join("starts").display(),
        server_program().display()
    );
    std::fs::write(&script, text).expect("the script");
    let run = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(&script, run).expect("a program");
    script
}

#[tokio::test]
async fn review_a_computer_that_was_removed_stays_removed() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let home = Home::new();
    let server = Server::start(&home, 0).await;
    let store = Store::in_home(&home.path().join("home"));
    // Signed in at an earlier start of the app.
    let session = server.pair().await;
    store.save(&session).expect("it is kept");
    let (_supervisor, mut told) = look_after(local(&home), &store);
    let Status::Ready { session: None, .. } = settled(&mut told).await else {
        panic!("it was signed in already");
    };
    store.remove(&session.environment_id).expect("removed");
    let said = tokio::time::timeout(Duration::from_secs(8), told.recv()).await;
    assert!(said.is_err(), "it signs in again by itself: {said:?}");
    server.kill().await;
}

#[tokio::test]
async fn review_a_folder_that_was_let_go_is_taken() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let home = Home::new();
    let store = Store::in_home(&home.path().join("home"));
    // The server of an app that just quit is still ending: 78, and a moment later the folder is free.
    let local = Local {
        program: Some(at_first(&home, "exit 78")),
        ..local(&home)
    };
    let (_supervisor, mut told) = look_after(local, &store);
    signed_in(settled(&mut told).await);
}

#[tokio::test]
async fn review_a_server_that_hung_and_was_killed_is_replaced() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let home = Home::new();
    let server = Server::start(&home, 0).await;
    let store = Store::in_home(&home.path().join("home"));
    server.freeze();
    let (_supervisor, mut told) = look_after(local(&home), &store);
    // One look takes 15 seconds, then the start that is refused.
    tokio::time::sleep(Duration::from_secs(20)).await;
    server.kill().await;
    signed_in(settled(&mut told).await);
}

#[tokio::test]
async fn review_the_second_app_goes_on_when_the_first_quits() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let home = Home::new();
    let base = home.path().join("base");
    let stores = ["one", "two"].map(|name| Store::new(home.path().join(name)));
    let (one, mut told_one) = look_after(local(&home), &stores[0]);
    let (two, mut told_two) = look_after(local(&home), &stores[1]);
    for (store, told) in stores.iter().zip([&mut told_one, &mut told_two]) {
        let session = signed_in(settled(told).await);
        store.save(&session).expect("kept");
    }
    let running = record(&base).expect("its record");
    let first_owns = Marker::read(&stores[0]).pid == Some(running.pid);
    let second_owns = Marker::read(&stores[1]).pid == Some(running.pid);
    assert_ne!(first_owns, second_owns, "one of them started it");
    let (quits, stays, mut told) = if first_owns {
        (one, two, told_two)
    } else {
        (two, one, told_one)
    };
    let start = std::time::Instant::now();
    drop(quits);
    eprintln!("quit took {:?}", start.elapsed());
    let again = settled(&mut told).await;
    eprintln!("after {:?}: {again:?}", start.elapsed());
    assert!(matches!(again, Status::Ready { .. }), "{again:?}");
    drop(stays);
}

/// A record left by a crash whose process id and port are others' by now: another talia server
/// with another data folder.
#[tokio::test]
async fn review_a_stale_record_does_not_keep_the_server_from_starting() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let (home, other) = (Home::new(), Home::new());
    let server = Server::start(&other, 0).await;
    let file = "base/userdata/server-runtime.json";
    std::fs::copy(other.path().join(file), home.path().join(file)).expect("the stale record");
    let store = Store::in_home(&home.path().join("home"));
    let (_supervisor, mut told) = look_after(local(&home), &store);
    let status = settled(&mut told).await;
    server.kill().await;
    let session = signed_in(status);
    assert_ne!(session.origin, server_origin(&other));
}

fn server_origin(home: &Home) -> String {
    record(&home.path().join("base")).map_or_else(String::new, |record| record.origin)
}

/// Upstream waits on while its server migrates (`onReadinessFailure`) and never ends it.
#[tokio::test]
async fn review_a_long_first_start_is_not_killed() {
    let home = Home::new();
    let store = Store::in_home(&home.path().join("home"));
    let script = home.path().join("talia");
    let starts = home.path().join("starts");
    let text = format!(
        "#!/bin/sh\necho $$ >> '{}'\nexec sleep 600\n",
        starts.display()
    );
    std::fs::write(&script, text).expect("the script");
    let run = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(&script, run).expect("a program");
    let local = Local {
        program: Some(script),
        ..local(&home)
    };
    let (_supervisor, _told) = look_after(local, &store);
    tokio::time::sleep(Duration::from_secs(200)).await;
    let starts = std::fs::read_to_string(&starts).expect("it started");
    assert_eq!(starts.lines().count(), 1, "it was killed and started again");
}
