//! The server on this computer, with the real program in a temporary home.

use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::time::Duration;

use talia_native_client::access::{self, Extent, Reply};
use talia_native_client::connect::{Ask, Heard, Known};
use talia_native_client::connection::State;
use talia_native_client::first_run::{
    Local, Look, Marker, Record, Status, Supervisor, pairing_url, record,
};
use talia_native_client::{Action, Client, Event, Pairing, Session, Store, http};
use talia_native_testing::{Home, PATIENCE, Server, Tailscale, server_environment, server_program};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

use crate::{ONE_AT_A_TIME, event, until};

fn local(home: &Home) -> Local {
    let user = home.path().join("home");
    Local {
        program: Some(server_program()),
        base_dir: home.path().join("base"),
        config_home: Some(user.join(".config")),
        env: Some(server_environment(home)),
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

/// Whether this session may link the server to Talia Connect, and which session it is.
async fn may_link(session: &Session) -> (bool, String) {
    let mut client = Client::start(session.clone(), || {}).expect("a thread");
    until(&mut client, "the connection", |view| {
        matches!(view.connection, State::Connected { .. })
    })
    .await;
    let (number, ask) = (1, Ask::State);
    client.act(Action::Connect { number, ask });
    let (number, ask) = (2, access::Ask::Own);
    client.act(Action::Access { number, ask });
    let (mut may, mut id) = (None, None);
    loop {
        match event(&mut client).await {
            Event::Connect {
                heard: Heard::State(Known::Read(state)),
                ..
            } => may = Some(state.linkable_here()),
            Event::Access {
                answer: Ok(Reply::Own { session_id, .. }),
                ..
            } => id = Some(session_id),
            other => panic!("{other:?}"),
        }
        if let Some(both) = may.zip(id.clone()) {
            return both;
        }
    }
}

/// By a link of `talia pair`, as a person makes one.
async fn by_a_link(home: &Home) -> Session {
    by_a_link_for(home, &[]).await
}

async fn by_a_link_for(home: &Home, scopes: &[&str]) -> Session {
    let printed = std::process::Command::new(server_program())
        .env_clear()
        .envs(server_environment(home))
        .args(["pair", "--base-dir"])
        .arg(home.path().join("base"))
        .args(scopes.iter().flat_map(|scope| ["--scope", scope]))
        .output()
        .expect("it runs");
    let printed = String::from_utf8(printed.stdout).expect("text");
    let link = pairing_url(&printed).expect("a link");
    let link = Pairing::parse(link).expect("a link");
    http::pair(&link).await.expect("a session")
}

async fn id_and_extent(session: &Session) -> (String, Extent) {
    let (id, scopes) = http::own_session(session).await.expect("it is signed in");
    (id, access::extent(&scopes))
}

/// Nothing more was made: what is said is that the server is there.
fn none_made(told: &mut UnboundedReceiver<Status>) {
    while let Ok(status) = told.try_recv() {
        assert!(
            matches!(status, Status::Ready { session: None, .. }),
            "{status:?}"
        );
    }
}

/// `cloud/http.test.ts`, "offers Turn on to any session allowed to configure the relay": the app has
/// what upstream's desktop app has at its own server, and a device with a link has not.
#[tokio::test]
async fn the_apps_own_sign_in_may_link_the_server_and_that_of_a_link_may_not() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let home = Home::new();
    let store = Store::in_home(&home.path().join("home"));
    let (supervisor, mut told) = look_after(local(&home), &store);
    let session = signed_in(settled(&mut told).await);
    store.save(&session).expect("it is kept");
    assert!(may_link(&session).await.0);
    assert_eq!(Marker::read(&store).no_every_scope, None);
    assert!(!may_link(&by_a_link(&home).await).await.0);
    drop(supervisor);
}

#[tokio::test]
async fn a_sign_in_of_an_older_app_gets_another_beside_it_once() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let home = Home::new();
    let server = Server::start(&home, 0).await;
    let store = Store::in_home(&home.path().join("home"));
    let older = by_a_link(&home).await;
    store.save(&older).expect("it is kept");
    let (may, id) = may_link(&older).await;
    assert!(!may);
    let (supervisor, mut told) = look_after(local(&home), &store);
    let Status::Ready { session: None, .. } = settled(&mut told).await else {
        panic!("it was signed in already");
    };

    supervisor.every_scope(&id);
    let session = signed_in(settled(&mut told).await);
    let (may, new) = may_link(&session).await;
    assert!(may && new != id);
    // Which one is to be ended is known also after a quit, and that nobody goes by the new one yet.
    let marker = Marker::read(&store);
    assert_eq!(marker.replaces, std::slice::from_ref(&id));
    assert_eq!(marker.made_here(), std::slice::from_ref(&new));
    supervisor.goes_by(&new, Extent::Every, false);
    supervisor.ended(&id);
    supervisor.every_scope(&id);
    supervisor.have_asked().await;
    none_made(&mut told);
    let marker = Marker::read(&store);
    assert!(marker.replaces.is_empty() && marker.made.is_empty());
    assert_eq!(marker.goes_by, Some(new));
    drop(supervisor);
    server.kill().await;
}

/// A program that does `instead` when it is asked for every scope. How often it was asked is in
/// `asked`.
fn asked_for_every_scope(home: &Home, instead: &str) -> std::path::PathBuf {
    let script = home.path().join("talia");
    let text = format!(
        "#!/bin/sh\ncase \" $* \" in *' --administrative '*) echo asked >> '{0}'\n{instead};; esac\n\
         exec '{1}' \"$@\"\n",
        home.path().join("asked").display(),
        server_program().display()
    );
    std::fs::write(&script, text).expect("the script");
    let run = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(&script, run).expect("a program");
    script
}

fn times_asked(home: &Home) -> usize {
    let asked = std::fs::read_to_string(home.path().join("asked"));
    asked.unwrap_or_default().lines().count()
}

/// One of a time before `talia pair --administrative`.
const OLDER: &str = "echo 'Unrecognized flag: --administrative in command talia pair' >&2; exit 1";

#[tokio::test]
async fn a_program_that_does_not_know_every_scope_is_asked_once_and_the_next_one_too() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let home = Home::new();
    let store = Store::in_home(&home.path().join("home"));
    let local = Local {
        program: Some(asked_for_every_scope(&home, OLDER)),
        ..local(&home)
    };
    let (supervisor, mut told) = look_after(local, &store);
    let session = signed_in(settled(&mut told).await);
    store.save(&session).expect("it is kept");
    let (id, extent) = id_and_extent(&session).await;
    assert_eq!(extent, Extent::Standard);
    supervisor.goes_by(&id, extent, false);
    supervisor.every_scope(&id);
    supervisor.have_asked().await;
    none_made(&mut told);
    assert_eq!(times_asked(&home), 1);

    // Another version takes its place, as an update puts it there.
    asked_for_every_scope(&home, "true");
    supervisor.every_scope(&id);
    supervisor.have_asked().await;
    let session = signed_in(told_session(&mut told).await);
    assert_eq!(id_and_extent(&session).await.1, Extent::Every);
    assert_eq!(times_asked(&home), 2);
    drop(supervisor);
}

/// The next that has a sign-in.
async fn told_session(told: &mut UnboundedReceiver<Status>) -> Status {
    loop {
        match settled(told).await {
            Status::Ready { session: None, .. } => {}
            status => return status,
        }
    }
}

#[tokio::test]
async fn a_failure_that_passes_does_not_cost_the_scopes() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let home = Home::new();
    let store = Store::in_home(&home.path().join("home"));
    let asked = home.path().join("asked");
    // Busy at the first two questions.
    let busy = format!(
        "[ $(wc -l < '{}') -gt 2 ] || {{ echo 'database is locked' >&2; exit 1; }}",
        asked.display()
    );
    let local = Local {
        program: Some(asked_for_every_scope(&home, &busy)),
        ..local(&home)
    };
    let (supervisor, mut told) = look_after(local, &store);
    let session = signed_in(settled(&mut told).await);
    store.save(&session).expect("it is kept");
    let (id, extent) = id_and_extent(&session).await;
    assert_eq!((extent, times_asked(&home)), (Extent::Standard, 1));
    assert_eq!(Marker::read(&store).no_every_scope, None);

    supervisor.goes_by(&id, extent, false);
    supervisor.every_scope(&id);
    // As after a connection that was lost meanwhile.
    supervisor.every_scope(&id);
    supervisor.have_asked().await;
    let session = signed_in(told_session(&mut told).await);
    let (new, extent) = id_and_extent(&session).await;
    assert_eq!((extent, times_asked(&home)), (Extent::Every, 3));
    assert_eq!(Marker::read(&store).made_here(), [new]);
    drop(supervisor);
}

/// The person removes it while a sign-in with every scope is being made for it.
#[tokio::test]
async fn a_computer_that_is_removed_meanwhile_does_not_come_back() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let home = Home::new();
    let server = Server::start(&home, 0).await;
    let store = Store::in_home(&home.path().join("home"));
    let session = by_a_link(&home).await;
    store.save(&session).expect("it is kept");
    let (id, _) = id_and_extent(&session).await;
    // The first question is never answered; a second one would be.
    let hangs = format!(
        "[ $(wc -l < '{}') -gt 1 ] || exec sleep 60",
        home.path().join("asked").display()
    );
    let local = Local {
        program: Some(asked_for_every_scope(&home, &hangs)),
        ..local(&home)
    };
    let (supervisor, mut told) = look_after(local, &store);
    settled(&mut told).await;
    supervisor.every_scope(&id);
    let asked = async {
        while times_asked(&home) == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let asked = tokio::time::timeout(PATIENCE, asked).await;
    asked.expect("it is being made");

    store.remove(&session.environment_id).expect("removed");
    supervisor.removed(&session.environment_id);
    supervisor.have_asked().await;
    // Nor when it is asked for by a screen that has not closed yet.
    supervisor.every_scope(&id);
    supervisor.have_asked().await;
    supervisor.try_again();
    let said = settled(&mut told).await;
    assert!(matches!(said, Status::Ready { session: None, .. }));
    none_made(&mut told);
    assert_eq!(times_asked(&home), 1);
    assert!(Marker::read(&store).made.is_empty());
    drop(supervisor);
    server.kill().await;
}

/// The server has another port than the saved sign-in: the app signs in anew by itself.
#[tokio::test]
async fn what_is_made_in_the_place_of_a_sign_in_for_less_has_the_standard_scopes_at_most() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let less = ["orchestration:read", "access:read"];
    for (scopes, extent) in [(&[][..], Extent::Every), (&less[..], Extent::Standard)] {
        let home = Home::new();
        let server = Server::start(&home, 0).await;
        let store = Store::in_home(&home.path().join("home"));
        let session = by_a_link_for(&home, scopes).await;
        let (old, _) = id_and_extent(&session).await;
        let saved = Session {
            origin: "http://127.0.0.1:9".to_owned(),
            ..session
        };
        store.save(&saved).expect("it is kept");
        let (supervisor, mut told) = look_after(local(&home), &store);
        let session = signed_in(settled(&mut told).await);
        let (new, now) = id_and_extent(&session).await;
        assert_eq!(now, extent);
        assert_eq!(Marker::read(&store).replaces, [old]);

        // Nor is it widened afterwards, although it looks like one of an older app.
        store.save(&session).expect("it is kept");
        supervisor.goes_by(&new, now, false);
        if now == Extent::Standard {
            supervisor.every_scope(&new);
            supervisor.have_asked().await;
        }
        none_made(&mut told);
        drop(supervisor);
        server.kill().await;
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

async fn told_so(what: &str, done: impl Fn() -> bool) {
    let wait = async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let waited = tokio::time::timeout(PATIENCE, wait).await;
    waited.unwrap_or_else(|_| panic!("{what} did not happen"));
}

/// What `work` answers, which holds its thread until then.
async fn aside<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    let done = tokio::task::spawn_blocking(work).await;
    done.expect("it ends")
}

/// The switch "Tailscale HTTPS": the app's server starts again with the option and without it, at
/// the same address, and the next one that the app starts has it too.
#[tokio::test]
async fn the_apps_server_is_published_on_the_tailnet_and_taken_back() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let home = Home::new();
    let tailscale = Tailscale::new(&home);
    let store = Store::in_home(&home.path().join("home"));
    let base = home.path().join("base");
    let port = || record(&base).and_then(|record| record.tailscale_serve_port);
    let (supervisor, mut told) = look_after(local(&home), &store);
    let session = signed_in(settled(&mut told).await);
    store.save(&session).expect("it is kept");
    let first = record(&base).expect("its record");
    assert_eq!(port(), None);

    let here = local(&home);
    let look = aside(move || (here.look_at_tailnet(None), here.look_at_tailnet(Some(8443)))).await;
    assert_eq!(look.0, Ok(Look::default()));
    let there = Look {
        address: Some("https://desktop.invalid:8443".into()),
        ..Look::default()
    };
    assert_eq!(look.1, Ok(there));

    let on = supervisor.publish(Some(8443));
    aside(move || on.recv()).await.expect("an answer").unwrap();
    let ready = Status::Ready {
        origin: first.origin.clone(),
        environment_id: session.environment_id.clone(),
        session: None,
    };
    assert_eq!(settled(&mut told).await, ready);
    assert_eq!(port(), Some(8443));
    let publish = format!("serve --bg --https=8443 http://127.0.0.1:{}", first.port);
    told_so("publishing", || tailscale.was_told(&publish)).await;
    tailscale.leads(8443, first.port);

    let off = supervisor.publish(None);
    aside(move || off.recv()).await.expect("an answer").unwrap();
    assert!(tailscale.was_told("serve --https=8443 --set-path=/ off"));
    assert_eq!(settled(&mut told).await, ready);
    assert_eq!((port(), Marker::read(&store).serve_port), (None, None));

    // An app that starts again starts it so again.
    let on = supervisor.publish(Some(443));
    aside(move || on.recv()).await.expect("an answer").unwrap();
    drop(supervisor);
    let (_supervisor, mut told) = look_after(local(&home), &store);
    assert_eq!(settled(&mut told).await, ready);
    assert_eq!(port(), Some(443));
}

/// The installed service is changed by the server's program, whose refusal the person reads.
#[tokio::test]
async fn the_service_is_published_by_the_program() {
    let home = Home::new();
    let script = home.path().join("talia");
    let text = "#!/bin/sh\necho \"$*\" >> \"$HOME/asked\"\n\
                [ \"$3\" = on ] && exit 0\necho 'It is not installed.' >&2\nexit 1\n";
    std::fs::write(&script, text).expect("the script");
    let run = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(&script, run).expect("a program");
    let local = Local {
        program: Some(script),
        ..local(&home)
    };
    let done = aside(move || {
        (
            local.publish_service(Some(443)),
            local.publish_service(None),
        )
    })
    .await;
    assert_eq!(done, (Ok(()), Err("It is not installed.".to_owned())));
    let asked = std::fs::read_to_string(home.path().join("home/asked")).expect("it was asked");
    let base = home.path().join("base").display().to_string();
    let words = ["on --port 443", "off"];
    let words = words.map(|words| format!("service tailscale {words} --base-dir {base}\n"));
    assert_eq!(asked, words.concat());
}
