//! The first start: a server on this computer, with the real program in a temporary home.

use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::time::Duration;

use rune::{Env, QuitCleanupStatus, QuitReason, Runtime};
use talia_native::app::App;
use talia_native::{SIZE, host_with, scenes};
use talia_native_client::connect::pair_by_address_blocking;
use talia_native_client::connection::State as Connection;
use talia_native_client::first_run::{
    Local, Made, Marker, app_import, pairing_url, record, sessions, welcome,
};
use talia_native_client::{Client, Pairing, Route, Session, Store, http};
use talia_native_testing::{
    Home, PATIENCE, Server, Tailscale, server_environment, server_program, token_of,
};

use crate::FRAME;
use crate::held_keys::{ENTER, has_the_keyboard, hit, tab_to};
use crate::server::{now, until};
use crate::threads::wait_out_a_double_click;

fn local(home: &Home, program: PathBuf) -> Local {
    let user = home.path().join("home");
    Local {
        program: Some(program),
        base_dir: home.path().join("base"),
        config_home: Some(user.join(".config")),
        env: Some(server_environment(home)),
        home: user,
        first_port: Some(0),
        first_delay: Duration::from_millis(1),
    }
}

fn store(home: &Home) -> Store {
    Store::in_home(&home.path().join("home"))
}

fn start(home: &Home, program: PathBuf) -> Runtime<App> {
    let host = host_with(store(home), now);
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

/// A server with nothing in it: the welcome comes first, and "Start" leaves it.
fn past_the_welcome(runtime: &mut Runtime<App>) {
    until(runtime, "the welcome", |runtime| {
        says(runtime, "1 agent ready") || says(runtime, "agents ready")
    });
    runtime.click("start");
    runtime.frame(FRAME);
}

fn answers(origin: &str) -> bool {
    tokio().block_on(http::environment(origin)).is_ok()
}

fn tokio() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime")
}

#[test]
fn the_app_starts_a_server_and_brings_it_back() {
    let home = Home::new();
    let base = home.path().join("base");
    let mut runtime = start(&home, server_program());
    assert!(says(&runtime, "Starting talia on this computer"));
    past_the_welcome(&mut runtime);
    assert!(welcome::welcomed(&store(&home)));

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
    crate::machines::forget(&mut runtime, &id);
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

/// The app with a program for a server that writes `asked` when it is asked to end, and ends once
/// there is a file `go`.
fn with_a_slow_server(home: &Home) -> Runtime<App> {
    let script = home.path().join("talia");
    let text = format!(
        "#!/bin/sh\ncd '{}' || exit 1\n\
         [ \"$1\" = serve ] || exit 1\n\
         trap 'touch asked; while ! [ -e go ]; do sleep 0.01; done; touch ended; exit 0' TERM\n\
         touch up\nwhile :; do sleep 0.01; done\n",
        home.path().display()
    );
    std::fs::write(&script, text).expect("the script");
    let run = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(&script, run).expect("a program");
    let mut runtime = start(home, script);
    let up = home.path().join("up");
    until(&mut runtime, "the server's program", |_| up.exists());
    runtime
}

/// Waits for a file without drawing: a frame moves the clock of the quit, which gives up after 7 s.
fn written(file: &std::path::Path) {
    let begun = std::time::Instant::now();
    while !file.exists() {
        assert!(begun.elapsed() < PATIENCE, "{} is missing", file.display());
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_quit_takes_the_window_away_before_the_server_has_ended() {
    let home = Home::new();
    let mut runtime = with_a_slow_server(&home);
    runtime.request_quit(QuitReason::User);
    // The window's thread is free again, and what it waits for has not happened.
    assert_eq!(runtime.quit_cleanup_status(), QuitCleanupStatus::Waiting);
    let mut seen = true;
    runtime.update(|_, tx| seen = tx.window_visible());
    assert!(!seen);
    written(&home.path().join("asked"));
    runtime.frame(FRAME);
    assert_eq!(runtime.quit_cleanup_status(), QuitCleanupStatus::Waiting);
    // Nothing starts another one meanwhile.
    assert!(!runtime.state.runs_here());

    std::fs::write(home.path().join("go"), "").expect("a file");
    written(&home.path().join("ended"));
    until(&mut runtime, "the end of the app", |runtime| {
        runtime.quit_cleanup_status() == QuitCleanupStatus::Completed
    });
}

/// The computer goes off: nothing runs after the quit, so all of it is done in it.
#[test]
fn at_the_end_of_the_session_the_quit_waits_for_the_server() {
    let home = Home::new();
    let mut runtime = with_a_slow_server(&home);
    std::fs::write(home.path().join("go"), "").expect("a file");
    runtime.request_quit(QuitReason::SessionEnd);
    assert!(home.path().join("ended").exists());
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

/// "Tailscale HTTPS" of Sharing & access, with the real server and a scripted `tailscale`.
#[test]
fn the_switch_opens_this_computers_server_to_the_tailnet_and_closes_it() {
    let home = Home::new();
    let tailscale = Tailscale::new(&home);
    // Open to the whole internet, were anything published there.
    let funnel = r#"{"AllowFunnel":{"desktop.invalid:443":true}}"#;
    tailscale.answers("serve.json", funnel);
    let mut runtime = start(&home, server_program());
    past_the_welcome(&mut runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::Access);
    let may_press = |runtime: &Runtime<App>| runtime.state.may_publish();
    until(&mut runtime, "the switch", may_press);
    runtime.frame(FRAME);
    assert!(says(
        &runtime,
        "Lets everyone on your tailnet reach this server"
    ));

    runtime.click("tailscale-switch");
    until(&mut runtime, "the refusal", |runtime| {
        says(runtime, "Tailscale Funnel is on for port 443")
    });
    assert!(says(&runtime, "No threads are running there."));
    tailscale.answers("serve.json", "{}");
    let first = record(&home.path().join("base")).expect("its record");
    // "Check", until the port was found to be good.
    tab_to(&mut runtime, "tailscale-yes");
    hit(&mut runtime, ENTER, false);
    until(&mut runtime, "the address", |runtime| {
        says(runtime, "https://desktop.invalid")
    });
    // A second Return was for "Check" too.
    assert!(says(&runtime, "Restart and enable"));
    assert!(has_the_keyboard(&runtime, "tailscale-yes"));
    let asks = |runtime: &Runtime<App>| runtime.state.tailnet.question().is_some();
    hit(&mut runtime, ENTER, false);
    assert!(asks(&runtime), "a second Return opened it");
    // In the field it only looks at the port, however often and long it is pressed.
    runtime.click("tailscale-port");
    for repeat in [false, false, true, true] {
        hit(&mut runtime, ENTER, repeat);
    }
    until(&mut runtime, "the answer", |runtime| {
        let question = runtime.state.tailnet.question();
        question.is_some_and(|question| !question.checking())
    });
    wait_out_a_double_click(&mut runtime);
    hit(&mut runtime, ENTER, false);
    assert!(asks(&runtime), "Return in the field opened it");
    until(&mut runtime, "the last answer", |runtime| {
        let question = runtime.state.tailnet.question();
        question.is_some_and(|question| !question.checking())
    });
    let runs = |home: &Home| record(&home.path().join("base"));
    assert_eq!(runs(&home), Some(first.clone()), "nothing before the yes");

    wait_out_a_double_click(&mut runtime);
    runtime.click("tailscale-yes");
    until(&mut runtime, "the server again", |runtime| {
        let port = runs(&home).and_then(|record| record.tailscale_serve_port);
        port == Some(443) && connected(runtime) && may_press(runtime)
    });
    let publish = format!("serve --bg --https=443 http://127.0.0.1:{}", first.port);
    until(&mut runtime, "publishing", |_| tailscale.was_told(&publish));
    // The name leads nowhere, so the server does not say the address.
    until(&mut runtime, "the row", |runtime| {
        says(runtime, "Switched on, but not connected.")
    });
    tailscale.leads(443, first.port);

    runtime.click("tailscale-switch");
    runtime.frame(FRAME);
    assert!(says(&runtime, "Disable Tailscale HTTPS?"));
    wait_out_a_double_click(&mut runtime);
    runtime.click("tailscale-yes");
    until(&mut runtime, "the server without it", |runtime| {
        let port = runs(&home).map(|record| record.tailscale_serve_port);
        port == Some(None) && connected(runtime) && may_press(runtime)
    });
    assert!(tailscale.was_told("serve --https=443 --set-path=/ off"));
    let left = "The Tailscale route on port 443 could not be taken down yet";
    assert!(!says(&runtime, left));

    // As one of a server that could not take its route down: the row says so until it is gone.
    let note = home.path().join("base/userdata/tailscale-serve.json");
    let text = r#"{"host":"127.0.0.1","localPort":1,"servePort":443}"#;
    std::fs::write(&note, text).expect("the note");
    let open = |runtime: &mut Runtime<App>, page: Page| {
        let main = runtime.state.main_mut().expect("the main screen");
        main.open_settings(page);
        runtime.frame(FRAME);
    };
    open(&mut runtime, Page::Home);
    open(&mut runtime, Page::Access);
    until(&mut runtime, "the word of the route", |runtime| {
        says(runtime, left)
    });
    // The server says why.
    let text = r#"{"host":"127.0.0.1","localPort":1,"servePort":443,"tailnet":"a","stands":"otherNetwork"}"#;
    std::fs::write(&note, text).expect("the note");
    until(&mut runtime, "the other network", |runtime| {
        !says(runtime, left) && says(runtime, "Tailscale is on another network now.")
    });
    std::fs::remove_file(&note).expect("it is gone");
    until(&mut runtime, "the end of the route", |runtime| {
        !says(runtime, "Tailscale is on another network now.")
    });
}

/// An app from before it asked for every scope left a sign-in without that for Talia Connect. Its
/// server is not running any more.
fn an_older_sign_in(home: &Home) -> Session {
    let script = home.path().join("talia");
    let text = format!(
        "#!/bin/sh\ncase \" $* \" in *' --administrative '*) \
         echo 'Unrecognized flag: --administrative' >&2; exit 1;; esac\nexec '{}' \"$@\"\n",
        server_program().display()
    );
    std::fs::write(&script, text).expect("the script");
    let run = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(&script, run).expect("a program");
    let mut runtime = start(home, script);
    past_the_welcome(&mut runtime);
    drop(runtime);
    store(home).load().expect("a session")
}

fn configures(runtime: &Runtime<App>) -> bool {
    let scopes = runtime.state.main().and_then(|main| main.session_scopes());
    scopes.is_some_and(|scopes| scopes.iter().any(|scope| scope == "relay:configure"))
}

fn at_the_devices(home: &Home) -> Runtime<App> {
    let mut runtime = start(home, server_program());
    until(&mut runtime, "its screen", |runtime| {
        runtime.state.main().is_some()
    });
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::Access);
    runtime
}

/// The server has no other session than the app's, and the app has written that down.
fn alone(home: &Home, runtime: &Runtime<App>) -> bool {
    let marker = Marker::read(&store(home));
    let devices = runtime.state.main().and_then(|main| main.devices());
    devices.is_some_and(|devices| devices.len() == 1 && devices[0].current)
        && marker.replaces.is_empty()
        && marker.made.is_empty()
}

#[test]
fn an_older_sign_in_at_this_computer_is_replaced_without_a_break() {
    let home = Home::new();
    an_older_sign_in(&home);
    let mut runtime = at_the_devices(&home);
    until(&mut runtime, "the scope", configures);
    // The one before is ended, and that is written down.
    until(&mut runtime, "the end of the one before", |runtime| {
        alone(&home, runtime)
    });
    // The same screen: one that is paired anew by hand closes its settings.
    let main = runtime.state.main().expect("the main screen");
    assert_eq!(main.settings_page(), Some(Page::Access));
    assert!(connected(&runtime));
    drop(runtime);

    // The new sign-in is the one that was kept, and it is not replaced again.
    let kept = store(&home).load().expect("a session");
    let mut runtime = at_the_devices(&home);
    until(&mut runtime, "the scope at the next start", configures);
    assert!(connected(&runtime));
    drop(runtime);
    assert!(store(&home).load() == Some(kept));
}

/// This computer's server was paired by a link here, as another address of it was: both are bound to
/// this device's key. The app goes over to a sign-in with every scope, and ends nothing of the key.
#[test]
fn a_sign_in_by_a_link_is_replaced_and_what_else_the_key_opens_stays() {
    let home = Home::new();
    let tokio = tokio();
    let server = tokio.block_on(Server::start(&home, 0));
    let stage = crate::connect::Stage::new();
    let account = stage.account_in(store(&home));
    let key = account.device_key();
    let [own, other] = [(), ()].map(|()| {
        let link = tokio.block_on(server.pair_command(&home, None));
        pair_by_address_blocking(&link, None, Some(&key)).expect("a session")
    });
    store(&home).save(&own).expect("it is kept");
    let marker = Marker {
        environment_id: Some(own.environment_id.clone()),
        ..Marker::default()
    };
    marker.write(&store(&home)).expect("written");

    let host = host_with(store(&home), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.state.use_connect(account);
    runtime.frame(FRAME);
    runtime.state.look_after(local(&home, server_program()));
    until(&mut runtime, "another sign-in", |runtime| {
        let kept = store(&home).load();
        let marker = Marker::read(&store(&home));
        connected(runtime)
            && kept.is_some_and(|kept| !token_of(&kept).starts_with("DPoP"))
            && marker.goes_by.is_some()
            && !marker.by_key
            && marker.replaces.is_empty()
            && marker.made.is_empty()
    });
    // It is let in with what it was given before.
    tokio.block_on(async {
        let route = Route::paired_with(&other.origin, other.clone(), Some(&key));
        let mut client = Client::start_over(route, Vec::new(), None, || {}).expect("a thread");
        let view = client.until(|view| {
            matches!(
                view.connection,
                Connection::Connected { .. } | Connection::Blocked { .. }
            )
        });
        let view = tokio::time::timeout(PATIENCE, view).await;
        let view = view.expect("in time").expect("a view");
        assert!(matches!(view.connection, Connection::Connected { .. }));
    });
    drop(runtime);
    tokio.block_on(server.kill());
}

/// A session and its id, made at the server that runs, as the app makes one.
fn another_session(home: &Home) -> (Session, String) {
    let printed = std::process::Command::new(server_program())
        .env_clear()
        .envs(server_environment(home))
        .args(["pair", "--administrative", "--base-dir"])
        .arg(home.path().join("base"))
        .output()
        .expect("it runs");
    let printed = String::from_utf8(printed.stdout).expect("text");
    let link = pairing_url(&printed).expect("a link");
    let session = http::pair_blocking(&Pairing::parse(link).expect("a link"));
    let session = session.expect("a session");
    let id = id_of(&session);
    (session, id)
}

fn id_of(session: &Session) -> String {
    let own = tokio().block_on(http::own_session(session));
    own.expect("it is signed in").0
}

/// The app quit after it kept the new sign-in and before it ended the one before; and earlier it
/// quit before it kept one that it had made, whose token nobody has.
#[test]
fn what_a_quit_left_of_other_sign_ins_is_ended_at_the_next_start() {
    let home = Home::new();
    let older = an_older_sign_in(&home);
    let tokio = tokio();
    let server = tokio.block_on(Server::start(&home, 0));
    let older = id_of(&Session {
        origin: record(&home.path().join("base")).expect("it runs").origin,
        ..older
    });
    let (new, new_id) = another_session(&home);
    let (_, lost) = another_session(&home);
    store(&home).save(&new).expect("it is kept");
    let mut gone = std::process::Command::new("true").spawn().expect("it runs");
    let by = gone.id();
    gone.wait().expect("it ends");
    let made = [&lost, &new_id].map(|session| Made {
        by,
        ..Made::here(session)
    });
    let marker = Marker {
        replaces: vec![older],
        made: made.to_vec(),
        ..Marker::read(&store(&home))
    };
    marker.write(&store(&home)).expect("written");

    let mut runtime = at_the_devices(&home);
    until(&mut runtime, "the end of the others", |runtime| {
        alone(&home, runtime)
    });
    assert!(connected(&runtime));
    assert_eq!(Marker::read(&store(&home)).goes_by, Some(new_id));
    drop(runtime);
    tokio.block_on(server.kill());
}

/// The app goes on with what it has, and nothing stays that may do more and nobody holds.
#[test]
fn a_new_sign_in_that_cannot_be_kept_is_ended() {
    let home = Home::new();
    let older = an_older_sign_in(&home);
    let mut runtime = start(&home, server_program());
    // Nothing can take the place of the file of the sessions.
    let beside = crate::kept_folder(&home.path().join("home")).join("sessions.json.new");
    std::fs::create_dir_all(beside.join("in the way")).expect("a folder");
    until(&mut runtime, "its screen", |runtime| {
        runtime.state.main().is_some()
    });
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::Access);
    until(&mut runtime, "another sign-in and its end", |runtime| {
        let marker = Marker::read(&store(&home));
        let devices = runtime.state.main().and_then(|main| main.devices());
        // Both are written down at once: whose place it was to take, and what was made.
        !marker.replaces.is_empty()
            && marker.made.is_empty()
            && devices.is_some_and(|devices| devices.len() == 1 && devices[0].current)
    });
    assert!(connected(&runtime));
    assert!(!configures(&runtime));
    drop(runtime);
    assert_eq!(
        store(&home).load().map(|kept| kept.token),
        Some(older.token)
    );
}

/// Nor does each start leave one behind, where not even the first can be kept.
#[test]
fn first_sign_ins_that_cannot_be_kept_do_not_pile_up() {
    let home = Home::new();
    let beside = crate::kept_folder(&home.path().join("home")).join("sessions.json.new");
    std::fs::create_dir_all(beside.join("in the way")).expect("a folder");
    let tokio = tokio();
    // One server for both starts, so that it is seen what is left there.
    let server = tokio.block_on(Server::start(&home, 0));
    let mut before = None;
    for _ in 0..2 {
        let mut runtime = start(&home, server_program());
        if before.is_none() {
            past_the_welcome(&mut runtime);
        }
        until(&mut runtime, "its screen", |runtime| {
            runtime.state.main().is_some()
        });
        let main = runtime.state.main_mut().expect("the main screen");
        main.open_settings(Page::Access);
        until(&mut runtime, "one session with every scope", |runtime| {
            alone(&home, runtime) && configures(runtime)
        });
        drop(runtime);
        assert!(store(&home).machines().is_empty());
        let goes_by = Marker::read(&store(&home)).goes_by;
        assert!(goes_by.is_some() && goes_by != before);
        before = goes_by;
    }
    tokio.block_on(server.kill());
}

/// A history of Claude Code with one thread, about a folder of the user's.
fn history(home: &Home) -> PathBuf {
    let user = home.path().join("home");
    let folder = user.join("work/buoys");
    std::fs::create_dir_all(&folder).expect("a folder");
    let sessions = user.join(".claude/projects/buoys");
    std::fs::create_dir_all(&sessions).expect("a folder");
    let session = "01234567-89ab-4def-8123-456789abcdef";
    let line = |kind: &str, message: serde_json::Value| {
        let line = serde_json::json!({
            "type": kind, "timestamp": "2026-05-01T10:00:01.000Z", "cwd": folder,
            "sessionId": session, "message": message,
        });
        format!("{line}\n")
    };
    let asked = serde_json::json!({"role": "user", "content": "Count the buoys"});
    let answered = serde_json::json!({"role": "assistant", "model": "claude-test",
        "content": [{"type": "text", "text": "Nine."}]});
    let lines = line("user", asked) + &line("assistant", answered);
    std::fs::write(sessions.join(format!("{session}.jsonl")), lines).expect("a transcript");
    folder
}

#[test]
fn the_welcome_makes_a_project_of_a_history_and_imports_it() {
    let home = Home::new();
    let folder = history(&home);
    let mut runtime = start(&home, server_program());
    until(&mut runtime, "the welcome", |runtime| {
        says(runtime, "Find my projects")
    });
    runtime.click("Find my projects");
    until(&mut runtime, "the sessions", |runtime| {
        says(runtime, "Count the buoys")
    });
    // Asked for with the folders: the server may read what Claude may still use.
    until(&mut runtime, "the leave", |runtime| {
        runtime.state.main().is_some_and(|main| {
            let config = main.server_config().value();
            config["settings"]["providerInstances"]["claudeAgent"]["usageAccess"] == "allowed"
        })
    });
    // Its file was written just now, so it is ticked.
    assert!(says(&runtime, &folder.display().to_string()));
    assert!(says(&runtime, "1 of 1 selected"));
    assert!(says(&runtime, "Import 1 thread and start"));
    press(&mut runtime, "start");

    until(&mut runtime, "the project and its thread", |runtime| {
        runtime.state.main().is_some_and(|main| {
            let shell = &main.view.shell;
            main.first_run.welcome.is_none()
                && shell.projects.len() == 1
                && !shell.threads.is_empty()
                && main.new_draft().is_some()
        })
    });
    assert!(says(&runtime, "1 thread imported"));
    let main = runtime.state.main().expect("the main screen");
    assert_eq!(
        main.view.shell.projects[0].workspace_root,
        folder.display().to_string()
    );

    // Gone through once: not again, and not for a server that has projects.
    drop(runtime);
    let flag = crate::kept_folder(&home.path().join("home")).join("welcomed");
    std::fs::remove_file(flag).expect("the flag");
    let mut runtime = start(&home, server_program());
    until(&mut runtime, "the list", |runtime| {
        connected(runtime) && welcome::welcomed(&store(&home))
    });
    let main = runtime.state.main().expect("the main screen");
    assert!(main.first_run.welcome.is_none());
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
    past_the_welcome(&mut runtime);
    drop(runtime);
    let mut runtime = start(&home, server_program());
    until(&mut runtime, "the server at the second start", connected);
    let id = runtime.state.machines.current.clone().expect("a server");
    crate::machines::forget(&mut runtime, &id);
    for _ in 0..1_000 {
        runtime.frame(FRAME);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        runtime.state.main().is_none(),
        "it signed in again by itself"
    );
}

/// The pictures of the welcome show it: a scene that did not would pass the walk unseen.
#[test]
fn the_welcomes_scenes_show_it() {
    for (name, words) in [
        ("welcome", "1 agent ready"),
        ("welcome-projects", "harbour-review"),
        ("import-sessions", "Repaint the harbour crane"),
        ("import-sessions-result", "42 threads imported"),
    ] {
        let store = Store::new(crate::scene_folder());
        let host = host_with(store, now);
        let mut runtime = host.headless_runtime(SIZE, Env::new(false, 1.0));
        let (_, fill) = { scenes::ALL.iter() }
            .find(|(scene, _)| *scene == name)
            .expect("a scene");
        fill(&mut runtime.state);
        runtime.frame(FRAME);
        assert!(says(&runtime, words), "{name}");
    }
}

// ---- Review of 27c763351 ----

use rune::{Key, KeyEvent, Mods};
use serde_json::{Value, json};
use talia_native::app::settings::Page;
use talia_native_client::attached::{File, Source};
use talia_native_client::updates::install;
use talia_native_client::usage::SESSION;
use talia_native_client::{Action, Event, News};

use crate::window::{actions, main_of};
use crate::{scene, settle};

fn provider(driver: &str, name: &str, more: Value) -> Value {
    let mut one = json!({"instanceId": driver, "driver": driver, "displayName": name,
        "enabled": true, "installed": true, "status": "ready",
        "auth": {"status": "authenticated"}, "models": []});
    for (key, value) in more.as_object().into_iter().flatten() {
        one[key] = value.clone();
    }
    one
}

/// The welcome is longer than the window: who presses scrolls there first.
fn press(runtime: &mut Runtime<App>, key: &str) {
    if runtime.find(key).is_some() {
        runtime.update(|_, tx| tx.scroll_into_view(key.to_owned()));
        settle(runtime);
    }
    runtime.click(key);
    settle(runtime);
}

/// The server's configuration changes to these agents.
fn agents(runtime: &mut Runtime<App>, providers: Value) {
    let mut config = main_of(runtime).server_config().value().clone();
    config["providers"] = providers;
    let main = runtime.state.main_mut().expect("the main screen");
    main.set_config(&config);
    settle(runtime);
}

fn asked(runtime: &Runtime<App>, wanted: &str) -> Vec<u64> {
    (actions(runtime).iter())
        .filter_map(|action| match action {
            Action::Call { number, call } if call.method == wanted => Some(*number),
            _ => None,
        })
        .collect()
}

/// The list goes away with the last ready agent; what was picked in it must not be imported
/// (`selected` is empty while `projectsOpen` is false in `WelcomePage.tsx`).
#[test]
fn review_start_without_an_agent_imports_nothing() {
    let mut runtime = scene("welcome-projects");
    press(&mut runtime, "import-all");
    let signed_out = json!({"status": "error", "auth": {"status": "unauthenticated"}});
    agents(
        &mut runtime,
        json!([provider("claudeAgent", "Claude", signed_out)]),
    );
    assert!(!says(&runtime, "harbour-review"), "the list is hidden");
    press(&mut runtime, "Start without an agent");
    assert_eq!(asked(&runtime, "projects.mutate"), [] as [u64; 0]);
}

/// `onImportSourceEnabled`: the scan reads only agents that are on.
#[test]
fn review_an_agent_turned_on_after_the_search_is_searched_too() {
    let mut runtime = scene("welcome-projects");
    let before = asked(&runtime, welcome::SCAN).len();
    let off = json!({"enabled": false, "status": "disabled"});
    agents(
        &mut runtime,
        json!([
            provider("claudeAgent", "Claude", json!({})),
            provider("codex", "Codex", off)
        ]),
    );
    press(&mut runtime, "Turn on");
    let number = *asked(&runtime, "server.updateSettings")
        .last()
        .expect("it is turned on");
    let settings = main_of(&runtime).server_config().value()["settings"].clone();
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered {
        number,
        answer: Ok(settings),
    });
    settle(&mut runtime);
    agents(
        &mut runtime,
        json!([
            provider("claudeAgent", "Claude", json!({})),
            provider("codex", "Codex", json!({}))
        ]),
    );
    let searched = asked(&runtime, welcome::SCAN).len() > before;
    assert!(searched || runtime.find("Find my projects").is_some());
}

/// `found` in `groupWelcomeAgents`: agents that are on this computer are listed at once.
#[test]
fn review_an_agent_that_is_there_is_not_behind_add_more() {
    let mut runtime = scene("welcome");
    let away = || json!({"installed": false, "status": "error"});
    agents(
        &mut runtime,
        json!([
            provider("claudeAgent", "Claude", away()),
            provider("codex", "Codex", away()),
            provider("antigravity", "Antigravity", away()),
            provider("opencode", "OpenCode", json!({}))
        ]),
    );
    assert!(says(&runtime, "1 agent ready"));
    assert!(says(&runtime, "OpenCode"), "which one is ready is not said");
}

fn chord(runtime: &mut Runtime<App>, letter: char) {
    let mods = Mods {
        cmd: true,
        ctrl: !cfg!(target_os = "macos"),
        logo: cfg!(target_os = "macos"),
        ..Mods::default()
    };
    runtime.key(KeyEvent {
        key: Key::Command(letter),
        mods,
    });
    settle(runtime);
}

/// The welcome is drawn alone, but the keys of the screen behind it go on working.
#[test]
fn review_no_palette_is_open_unseen_behind_the_welcome() {
    let mut runtime = scene("welcome");
    chord(&mut runtime, 'k');
    let open = main_of(&runtime).palette().is_some();
    assert!(!open || runtime.find("palette").is_some());
}

#[test]
fn review_no_command_runs_unseen_behind_the_welcome() {
    let seen = |runtime: &Runtime<App>| {
        let main = main_of(runtime);
        (
            main.new_draft().is_some(),
            main.settings_page(),
            format!("{:?}", main.page()),
        )
    };
    for letter in ['n', ','] {
        let mut runtime = scene("welcome");
        let before = seen(&runtime);
        chord(&mut runtime, letter);
        assert_eq!(seen(&runtime), before, "mod+{letter}");
    }
}

/// `ImportProjectsSection`: the way back to the welcome's projects, and out of it again.
#[test]
fn settings_projects_opens_the_welcome_at_its_projects() {
    let mut runtime = scene("tools");
    agents(
        &mut runtime,
        json!([provider("claudeAgent", "Claude", json!({}))]),
    );
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::Projects);
    settle(&mut runtime);
    assert!(says(&runtime, "Brings your past sessions of Claude Code"));
    press(&mut runtime, "import-projects");
    assert_eq!(main_of(&runtime).settings_page(), None);
    assert!(says(&runtime, "Projects"));
    assert_eq!(asked(&runtime, welcome::SCAN).len(), 1);
    press(&mut runtime, "Back");
    assert!(runtime.find("welcome").is_none());
    assert_eq!(asked(&runtime, "projects.mutate"), [] as [u64; 0]);
}

/// The scene "tools" on a server that found T3 Code, at the projects' settings.
fn beside_the_other_app(providers: Value) -> Runtime<App> {
    let mut runtime = scene("tools");
    agents(&mut runtime, providers);
    let mut config = main_of(&runtime).server_config().value().clone();
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::Projects);
    settle(&mut runtime);
    assert!(runtime.find("import-app").is_none(), "nothing is there");
    config["environment"]["capabilities"]["appImport"] = json!(true);
    let main = runtime.state.main_mut().expect("the main screen");
    main.set_config(&config);
    settle(&mut runtime);
    runtime
}

/// What the one thread that was started was asked for with.
fn the_launch(runtime: &Runtime<App>) -> Value {
    let mut launches: Vec<Value> = { actions(runtime).iter() }
        .filter_map(|action| match action {
            Action::Call { call, .. } if call.method == "orchestration.launchThread" => {
                Some(call.payload.clone())
            }
            _ => None,
        })
        .collect();
    assert_eq!(launches.len(), 1, "threads were started");
    launches.remove(0)
}

/// The button starts a thread in which an agent that can ask the person imports.
#[test]
fn t3_code_is_imported_by_an_agent_in_a_new_thread() {
    let with =
        |driver: &str| json!({"models": [{"slug": format!("{driver}-model"), "name": "It"}]});
    let mut runtime = beside_the_other_app(json!([
        provider("cursor", "Cursor", with("cursor")),
        provider("codex", "Codex", with("codex")),
    ]));
    press(&mut runtime, "import-app");
    assert_eq!(main_of(&runtime).settings_page(), None);
    let launch = the_launch(&runtime);
    let words = launch["initialMessage"]["text"].as_str().expect("words");
    assert!(words.contains("`import_from_t3_code`"), "{words}");
    assert_eq!(launch["modelSelection"]["instanceId"], "codex");
    assert_eq!(launch["modelSelection"]["model"], "codex-model");
}

/// On a server without a folder for threads of no project it is a thread of the first project. That
/// one works in the project's own folder: a new worktree would wait for a branch.
#[test]
fn the_import_from_t3_code_waits_for_no_branch() {
    let models = json!({"models": [{"slug": "claude-model", "name": "It"}]});
    let mut runtime = beside_the_other_app(json!([provider("claudeAgent", "Claude", models)]));
    let mut config = main_of(&runtime).server_config().value().clone();
    config["settings"]["defaultThreadEnvMode"] = json!("worktree");
    let main = runtime.state.main_mut().expect("the main screen");
    main.set_config(&config);
    let project = main.view.shell.projects[0].id.clone();
    settle(&mut runtime);
    press(&mut runtime, "import-app");
    assert!(!says(&runtime, "Select a base branch"));
    let launch = the_launch(&runtime);
    assert_eq!(launch["projectId"], json!(project));
    assert_eq!(launch["workspaceStrategy"], json!({"type": "root"}));
}

/// An empty new thread that is still open is taken for it. It may be for several models, each in a
/// worktree of the default branch: the import is one agent, on the branch that the folder is on.
#[test]
fn one_agent_imports_from_t3_code_where_several_models_were_chosen() {
    let mut runtime = crate::many::writing_in(&json!([
        {"name": "feature", "current": true},
        {"name": "main", "isDefault": true},
    ]));
    let mut config = main_of(&runtime).server_config().value().clone();
    config["environment"]["capabilities"]["appImport"] = json!(true);
    config["settings"]["defaultThreadEnvMode"] = json!("worktree");
    let main = runtime.state.main_mut().expect("the main screen");
    assert_eq!(main.several_models().map(<[_]>::len), Some(2));
    main.set_config(&config);
    main.open_settings(Page::Projects);
    settle(&mut runtime);
    press(&mut runtime, "import-app");
    let launch = the_launch(&runtime);
    assert_eq!(launch["workspaceStrategy"], json!({"type": "root"}));
}

/// The first start, at the end of its agents and projects, on a server that found T3 Code.
fn past_the_agents(provider: Value, start: &str) -> Runtime<App> {
    let mut runtime = scene("welcome");
    agents(&mut runtime, json!([provider]));
    let mut config = main_of(&runtime).server_config().value().clone();
    config["environment"]["capabilities"]["appImport"] = json!(true);
    let main = runtime.state.main_mut().expect("the main screen");
    main.set_config(&config);
    settle(&mut runtime);
    assert!(runtime.find("import-app").is_none(), "it is offered later");
    press(&mut runtime, start);
    assert!(runtime.find("other-app-page").is_some(), "the last page");
    runtime
}

#[test]
fn the_first_start_ends_with_the_import_from_t3_code() {
    let models = json!({"models": [{"slug": "claude-model", "name": "It"}]});
    let claude = || provider("claudeAgent", "Claude", models.clone());
    let launches = |runtime: &Runtime<App>| asked(runtime, "orchestration.launchThread").len();

    let mut runtime = past_the_agents(claude(), "start");
    press(&mut runtime, "other-app-skip");
    assert!(runtime.find("welcome").is_none());
    assert_eq!(launches(&runtime), 0);

    let mut runtime = past_the_agents(claude(), "start");
    press(&mut runtime, "other-app-import");
    assert!(runtime.find("welcome").is_none());
    assert_eq!(launches(&runtime), 1);

    // Without an agent it says what is missing, and leads back to it.
    let away = json!({"installed": false, "status": "error"});
    let away = provider("claudeAgent", "Claude", away);
    let mut runtime = past_the_agents(away, "Start without an agent");
    assert!(says(&runtime, "Claude Code or Codex does this"));
    assert!(runtime.find("other-app-import").is_none());
    press(&mut runtime, "other-app-back");
    assert!(runtime.find("agents").is_some());
}

/// Its thread would be covered by the page that comes after the choice.
#[test]
fn the_import_from_t3_code_begins_after_talia_connect() {
    let launches = |runtime: &Runtime<App>| asked(runtime, "orchestration.launchThread").len();
    let mut runtime = scene("welcome-other-app");
    press(&mut runtime, "other-app-import");
    assert!(says(
        &runtime,
        "The import from T3 Code starts after this page."
    ));
    assert_eq!(launches(&runtime), 0);
    press(&mut runtime, "welcome-skip");
    assert!(runtime.find("welcome").is_none());
    assert_eq!(launches(&runtime), 1);
    // The box was not ticked.
    assert_eq!(asked(&runtime, app_import::ALLOW_KEYS).len(), 0);
}

/// What the calls of `method` said.
fn told(runtime: &Runtime<App>, method: &str) -> Vec<(u64, Value)> {
    let all = actions(runtime).iter();
    all.filter_map(|action| match action {
        Action::Call { number, call } if call.method == method => {
            Some((*number, call.payload.clone()))
        }
        _ => None,
    })
    .collect()
}

/// Settings, Projects, on a server that can copy the keys of T3 Code.
fn where_keys_can_come() -> Runtime<App> {
    let words = json!({"models": [{"slug": "claude-model", "name": "It"}]});
    let claude = json!([provider("claudeAgent", "Claude", words)]);
    let mut runtime = beside_the_other_app(claude);
    // A server that cannot copy them has no box, and hears nothing of it.
    assert!(runtime.find("import-keys").is_none());
    let mut config = main_of(&runtime).server_config().value().clone();
    config["environment"]["capabilities"][app_import::KEYS] = json!(true);
    let main = runtime.state.main_mut().expect("the main screen");
    main.set_config(&config);
    settle(&mut runtime);
    runtime
}

/// The box is off until the person ticks it, and counts for the thread that begins then.
#[test]
fn api_keys_come_only_when_the_box_is_ticked() {
    let launches = |runtime: &Runtime<App>| asked(runtime, "orchestration.launchThread").len();
    let ticked = |runtime: &Runtime<App>| main_of(runtime).import_copies_keys();
    let mut runtime = where_keys_can_come();
    assert_eq!(ticked(&runtime), Some(false));
    press(&mut runtime, "import-keys-box");
    assert_eq!(ticked(&runtime), Some(true));
    press(&mut runtime, "import-app");
    // A second press meanwhile begins no second one.
    runtime.update(|app, _| app.import_other_app());
    let said = told(&runtime, app_import::ALLOW_KEYS);
    let [(number, allowed)] = &said[..] else {
        panic!("the server is told once");
    };
    assert_eq!(launches(&runtime), 0);
    let (number, answer) = (*number, Ok(allowed.clone()));
    hear(&mut runtime, Event::Answered { number, answer });
    let started = told(&runtime, "orchestration.launchThread");
    let [(_, launch)] = &started[..] else {
        panic!("one thread starts");
    };
    assert_eq!(allowed["threadId"], launch["threadId"]);
    assert!(allowed["threadId"].is_string(), "{allowed}");
    assert_eq!(allowed["allow"], true);
    assert_eq!(ticked(&runtime), Some(false), "for one import");
}

/// The next press takes the same new thread, of which the server may have heard already.
#[test]
fn keys_that_are_unticked_before_the_thread_starts_do_not_come() {
    let toggle = |runtime: &mut Runtime<App>| {
        runtime.update(|app, _| {
            app.main_mut()
                .expect("the main screen")
                .toggle_import_keys()
        });
    };
    let import = |runtime: &mut Runtime<App>| {
        runtime.update(|app, _| app.import_other_app());
        settle(runtime);
    };
    let said = |runtime: &Runtime<App>| -> Vec<bool> {
        let calls = told(runtime, app_import::ALLOW_KEYS);
        let thread = &calls[0].1["threadId"];
        assert!(calls.iter().all(|(_, said)| &said["threadId"] == thread));
        calls
            .iter()
            .map(|(_, said)| said["allow"] == true)
            .collect()
    };
    let hears = |runtime: &mut Runtime<App>, reached: bool| {
        let (number, said) = told(runtime, app_import::ALLOW_KEYS).pop().expect("a call");
        let lost = talia_native_client::Refusal {
            tag: talia_native_client::NOT_REACHED.into(),
            text: "The server is not connected.".into(),
        };
        let answer = if reached { Ok(said) } else { Err(lost) };
        hear(runtime, Event::Answered { number, answer });
    };
    let launches = |runtime: &Runtime<App>| told(runtime, "orchestration.launchThread");

    // The answer was lost: nobody knows whether the server heard it.
    let mut runtime = where_keys_can_come();
    toggle(&mut runtime);
    import(&mut runtime);
    hears(&mut runtime, false);
    toggle(&mut runtime);
    import(&mut runtime);
    assert_eq!(said(&runtime), [true, false]);
    assert_eq!(launches(&runtime).len(), 0);
    hears(&mut runtime, true);
    assert_eq!(launches(&runtime).len(), 1);

    // While the server is told.
    let mut runtime = where_keys_can_come();
    toggle(&mut runtime);
    import(&mut runtime);
    toggle(&mut runtime);
    hears(&mut runtime, true);
    assert_eq!(said(&runtime), [true, false]);
    assert_eq!(launches(&runtime).len(), 0);
    hears(&mut runtime, true);
    assert_eq!(launches(&runtime).len(), 1);
}

/// Without the server's word nothing begins, and the box stays as it was.
#[test]
fn no_import_begins_when_the_server_does_not_hear_of_the_keys() {
    let mut runtime = scene("welcome-other-app");
    press(&mut runtime, "import-keys-box");
    press(&mut runtime, "other-app-import");
    press(&mut runtime, "welcome-skip");
    let number = asked(&runtime, app_import::ALLOW_KEYS)[0];
    let answer = Err(talia_native_client::Refusal {
        tag: talia_native_client::NOT_REACHED.into(),
        text: "The server is not connected.".into(),
    });
    hear(&mut runtime, Event::Answered { number, answer });
    assert!(says(&runtime, "Could not start the import"));
    let launches = asked(&runtime, "orchestration.launchThread");
    assert_eq!(launches, [] as [u64; 0]);
    assert_eq!(main_of(&runtime).import_copies_keys(), Some(true));

    // Who skips it has taken it back.
    let mut runtime = scene("welcome-other-app");
    press(&mut runtime, "import-keys-box");
    press(&mut runtime, "other-app-skip");
    assert_eq!(main_of(&runtime).import_copies_keys(), Some(false));
}

/// The first start with what its import came to, on a server that found T3 Code.
fn past_the_import(unanswered: usize) -> Runtime<App> {
    let mut runtime = scene("import-sessions-result");
    let mut config = main_of(&runtime).server_config().value().clone();
    config["environment"]["capabilities"]["appImport"] = json!(true);
    let main = runtime.state.main_mut().expect("the main screen");
    main.set_config(&config);
    let welcome = main.first_run.welcome.as_mut().expect("the welcome");
    welcome.review = false;
    let came = welcome.listing.result.as_mut().expect("its result");
    came.unanswered = unanswered;
    settle(&mut runtime);
    runtime
}

#[test]
fn what_an_import_came_to_leads_to_the_last_page_or_is_offered_again() {
    // It stays to be read, and leads on, when the agent signs out meanwhile.
    let mut runtime = past_the_import(0);
    let signed_out = json!({"status": "error", "auth": {"status": "unauthenticated"}});
    agents(
        &mut runtime,
        json!([provider("claudeAgent", "Claude", signed_out)]),
    );
    assert!(says(&runtime, "42 threads imported"));
    press(&mut runtime, "sessions-done");
    assert!(runtime.find("other-app-page").is_some(), "the last page");

    // The server went away before all of it: the next start offers the rest, then that page.
    let mut runtime = past_the_import(3);
    press(&mut runtime, "sessions-done");
    assert!(runtime.find("welcome").is_none());
}

/// It would end the welcome, and with it what is on its way there.
#[test]
fn t3_code_waits_for_the_projects_that_are_being_imported() {
    let mut runtime = scene("import-sessions");
    press(&mut runtime, "start");
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::Projects);
    settle(&mut runtime);
    press(&mut runtime, "import-app");
    runtime.update(|app, _| app.import_other_app());
    settle(&mut runtime);
    assert!(says(&runtime, "Projects and threads are being imported."));
    assert_eq!(
        asked(&runtime, "orchestration.launchThread"),
        [] as [u64; 0]
    );
    let welcome = main_of(&runtime).first_run.welcome.as_ref();
    assert!(welcome.is_some_and(|one| one.importing));
}

#[test]
fn t3_code_is_not_imported_by_an_agent_that_cannot_ask() {
    let cursor = provider(
        "cursor",
        "Cursor",
        json!({"models": [{"slug": "a", "name": "A"}]}),
    );
    let mut runtime = beside_the_other_app(json!([cursor]));
    press(&mut runtime, "import-app");
    assert!(says(&runtime, "Claude Code or Codex does this"));
    assert_eq!(
        asked(&runtime, "orchestration.launchThread"),
        [] as [u64; 0]
    );
}

/// The imports that were asked for, as streams.
fn imports(runtime: &Runtime<App>) -> Vec<(u64, Value)> {
    { actions(runtime).iter() }
        .filter_map(|action| match action {
            Action::Follow { number, follow } if follow.method == sessions::IMPORT => {
                Some((*number, follow.payload.clone()))
            }
            _ => None,
        })
        .collect()
}

/// Session by session, on a server that lists them: ticked, imported folder by folder, and what
/// did not come is said with its reason.
#[test]
fn sessions_are_chosen_and_what_did_not_come_is_said() {
    let mut runtime = scene("import-sessions");
    assert!(says(&runtime, "4 of 8 selected"));
    // Those of the last 30 days, which its button therefore brings back.
    press(&mut runtime, "sessions-None");
    assert!(says(&runtime, "0 of 8 selected"));
    press(&mut runtime, "sessions-Recent");
    assert!(says(&runtime, "4 of 8 selected"));
    assert!(says(&runtime, "14 more sessions ran in folders"));
    press(&mut runtime, "pick-session:4");
    assert!(says(&runtime, "4 of 8 selected"), "it is here already");
    press(&mut runtime, "pick-session:6");
    assert!(says(&runtime, "5 of 8 selected"));
    let notes = "pick-folder:/home/keeper/notes";
    press(&mut runtime, notes);
    assert!(says(&runtime, "6 of 8 selected"));
    press(&mut runtime, notes);
    assert!(says(&runtime, "4 of 8 selected"));

    press(&mut runtime, "sessions-search");
    for letter in "galley".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    assert!(says(&runtime, "Shopping for the galley"));
    assert!(!says(&runtime, "Night watch plan"));
    press(&mut runtime, "sessions-All");
    assert!(says(&runtime, "5 of 8 selected"));
    press(&mut runtime, "sessions-None");

    press(&mut runtime, "start");
    let created = asked(&runtime, "projects.mutate");
    assert_eq!((created.len(), imports(&runtime).len()), (1, 0));
    let answer = Ok(the_harbour());
    let number = created[0];
    hear(&mut runtime, Event::Answered { number, answer });
    let [(number, payload)] = &imports(&runtime)[..] else {
        panic!("one folder has something ticked");
    };
    let number = *number;
    assert_eq!(payload["sessions"], json!(["1", "2", "3", "6"]));
    assert_eq!(payload["expectedWorkspaceRoot"], "/home/keeper/harbour");
    let news = News::Values(vec![json!({"type": "progress", "processedCount": 3})]);
    hear(&mut runtime, Event::Streamed { number, news });
    assert!(says(&runtime, "Importing 3 of 4…"));
    press(&mut runtime, "Back");
    assert!(runtime.find("welcome").is_some(), "it is still at work");

    let result = json!({"importedCount": 2, "continuedCount": 1, "hereCount": 0,
        "skipped": [{"id": "6", "title": "6", "why": "It is too large."}]});
    let news = News::Values(vec![json!({"type": "complete", "result": result})]);
    hear(&mut runtime, Event::Streamed { number, news });
    let words = "2 threads imported, 1 brought up to date, 1 not imported";
    assert!(says(&runtime, words));
    assert!(says(&runtime, "Winter storage of the boats"));
    assert!(says(&runtime, "It is too large."));
    press(&mut runtime, "sessions-done");
    assert!(runtime.find("welcome").is_none());
}

/// What a server answers when the project was made.
fn the_harbour() -> Value {
    let now = "2026-12-20T08:00:00.000Z";
    json!({"id": "harbour", "title": "harbour", "workspaceRoot": "/home/keeper/harbour",
        "defaultModelSelection": null, "scripts": [], "createdAt": now, "updatedAt": now,
        "deletedAt": null})
}

/// The server goes away in the middle: that is said, and the rest stays ticked.
#[test]
fn an_import_that_was_cut_off_can_be_gone_on_with() {
    let mut runtime = scene("import-sessions");
    press(&mut runtime, "start");
    let number = asked(&runtime, "projects.mutate")[0];
    let refusal = || talia_native_client::Refusal {
        tag: talia_native_client::NOT_REACHED.into(),
        text: "The server is not connected.".into(),
    };
    let answer = Ok(the_harbour());
    hear(&mut runtime, Event::Answered { number, answer });
    let (number, _) = imports(&runtime)[0];
    let news = News::Ended(Some(refusal()));
    hear(&mut runtime, Event::Streamed { number, news });
    assert!(says(&runtime, "0 threads imported, 4 not imported"));
    assert!(says(&runtime, "The server went away"));
    assert_eq!(
        imports(&runtime).len(),
        1,
        "the other folder is not asked for"
    );
    press(&mut runtime, "sessions-again");
    assert!(says(&runtime, "4 of 8 selected"));
}

/// A version that is known not to work is brought on from the providers' page.
#[test]
fn a_broken_agent_leads_to_its_update() {
    let mut runtime = scene("welcome");
    let broken = json!({"compatibilityAdvisory": {"status": "broken"}});
    agents(&mut runtime, json!([provider("codex", "Codex", broken)]));
    press(&mut runtime, "Update");
    assert_eq!(main_of(&runtime).settings_page(), Some(Page::Providers));
    assert!(runtime.find("welcome").is_none(), "the page is seen");
}

#[test]
fn set_up_all_turns_on_what_is_off() {
    let mut runtime = scene("welcome");
    let off = || json!({"enabled": false, "status": "disabled"});
    agents(
        &mut runtime,
        json!([
            provider("claudeAgent", "Claude", off()),
            provider("codex", "Codex", off())
        ]),
    );
    press(&mut runtime, "set-up-all");
    assert_eq!(asked(&runtime, "server.updateSettings").len(), 2);
}

/// The server says that this session may manage providers.
fn may_manage(runtime: &mut Runtime<App>) {
    // Others ask the same question: the one that is meant need not be the last.
    let asked: Vec<u64> = actions(runtime)
        .iter()
        .filter_map(|action| match action {
            Action::Fetch {
                number,
                source: Source::Own(path),
                ..
            } if path == SESSION => Some(*number),
            _ => None,
        })
        .collect();
    assert!(!asked.is_empty(), "the question about the session");
    for number in asked {
        let session = json!({"authenticated": true, "permissions": ["providers:manage"]});
        let file = Ok(File {
            bytes: session.to_string().into_bytes().into(),
            decoded: None,
        });
        hear(runtime, Event::Fetched { number, file });
    }
}

fn hear(runtime: &mut Runtime<App>, event: Event) {
    runtime.update(|app, _| app.main_mut().expect("main").heard(event));
    settle(runtime);
}

/// What the server says of this agent's installation.
fn installation(runtime: &mut Runtime<App>, instance: &str, phase: &str) {
    let number = actions(runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Follow { number, follow }
                if follow.method == install::SUBSCRIBE
                    && follow.payload == install::payload(instance) =>
            {
                Some(*number)
            }
            _ => None,
        });
    let number = number.expect("its installation is followed");
    let message = (phase == "failed").then_some("There is no network.");
    let state = json!({"driver": instance, "operationId": "install-1", "phase": phase,
        "downloadedBytes": 0, "message": message});
    let news = News::Values(vec![state]);
    hear(runtime, Event::Streamed { number, news });
}

/// Claude is not there and the server can install it; Codex is signed out.
fn missing_and_signed_out(runtime: &mut Runtime<App>) {
    let can = json!({"canAuthenticate": true, "canInstall": true});
    let missing = json!({"installed": false, "status": "error",
        "auth": {"status": "unknown"}, "setup": can});
    let signed_out = json!({"status": "error", "auth": {"status": "unauthenticated"},
        "setup": {"canAuthenticate": true}});
    agents(
        runtime,
        json!([
            provider("claudeAgent", "Claude", missing),
            provider("codex", "Codex", signed_out)
        ]),
    );
    may_manage(runtime);
}

fn signing_in(runtime: &Runtime<App>) -> Option<&str> {
    let dialog = main_of(runtime).sign_in_dialog();
    dialog.map(|dialog| dialog.instance.as_str())
}

#[test]
fn an_agent_that_is_not_there_is_installed_from_the_welcome() {
    let mut runtime = scene("welcome");
    missing_and_signed_out(&mut runtime);
    assert!(!says(&runtime, "Copy command"), "the server installs it");
    assert_eq!(asked(&runtime, install::START), [] as [u64; 0]);
    press(&mut runtime, "install-start");
    assert_eq!(asked(&runtime, install::START).len(), 1);

    // One the server cannot install has the command to copy.
    let missing = json!({"installed": false, "status": "error", "auth": {"status": "unknown"}});
    agents(
        &mut runtime,
        json!([provider("claudeAgent", "Claude", missing)]),
    );
    assert!(runtime.find("install-start").is_none());
    assert!(says(&runtime, "Copy command"));
}

#[test]
fn set_up_all_installs_and_then_signs_in() {
    let mut runtime = scene("welcome");
    missing_and_signed_out(&mut runtime);
    press(&mut runtime, "set-up-all");
    let started = asked(&runtime, install::START);
    assert_eq!(started.len(), 1);
    assert_eq!(signing_in(&runtime), None, "the first one is installing");
    let answer = Ok(json!({"driver": "claudeAgent", "operationId": "install-1",
        "phase": "downloading", "downloadedBytes": 0}));
    hear(
        &mut runtime,
        Event::Answered {
            number: started[0],
            answer,
        },
    );
    let looked = asked(&runtime, "server.refreshProviders").len();
    installation(&mut runtime, "claudeAgent", "succeeded");
    assert_eq!(asked(&runtime, "server.refreshProviders").len(), looked + 1);
    assert_eq!(
        signing_in(&runtime),
        None,
        "it is still to be seen as there"
    );

    let there = json!({"status": "error", "auth": {"status": "unauthenticated"},
        "setup": {"canAuthenticate": true, "canInstall": true}});
    let signed_out = json!({"status": "error", "auth": {"status": "unauthenticated"},
        "setup": {"canAuthenticate": true}});
    agents(
        &mut runtime,
        json!([
            provider("claudeAgent", "Claude", there),
            provider("codex", "Codex", signed_out)
        ]),
    );
    assert_eq!(signing_in(&runtime), Some("claudeAgent"));
    assert_eq!(asked(&runtime, install::START).len(), 1);
}

#[test]
fn set_up_all_goes_on_where_an_installation_does_not_work() {
    let mut runtime = scene("welcome");
    missing_and_signed_out(&mut runtime);
    press(&mut runtime, "set-up-all");
    let answer = Ok(json!({"driver": "claudeAgent", "operationId": "install-1",
        "phase": "downloading", "downloadedBytes": 0}));
    let number = asked(&runtime, install::START)[0];
    hear(&mut runtime, Event::Answered { number, answer });
    assert_eq!(signing_in(&runtime), None);
    installation(&mut runtime, "claudeAgent", "failed");
    assert_eq!(signing_in(&runtime), Some("codex"));
    assert!(says(&runtime, "There is no network."));
    assert_eq!(asked(&runtime, install::START).len(), 1);
}
