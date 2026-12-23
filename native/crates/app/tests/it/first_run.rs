//! The first start: a server on this computer, with the real program in a temporary home.

use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::time::Duration;

use rune::{Env, Runtime};
use talia_native::app::App;
use talia_native::{SIZE, host_with, scenes};
use talia_native_client::connection::State as Connection;
use talia_native_client::first_run::{Local, record, welcome};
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
    until(&mut runtime, "the folders", |runtime| {
        says(runtime, "Review all 1")
    });
    // Asked for with the folders: the server may read what Claude may still use.
    until(&mut runtime, "the leave", |runtime| {
        runtime.state.main().is_some_and(|main| {
            let config = main.server_config().value();
            config["settings"]["providerInstances"]["claudeAgent"]["usageAccess"] == "allowed"
        })
    });
    // One thread is too few to be picked by itself.
    assert!(says(&runtime, "Import projects and their threads"));
    runtime.click("review");
    assert!(says(&runtime, &folder.display().to_string()));
    runtime.click("import-all");
    assert!(says(&runtime, "Import 1 project and start"));
    runtime.click("start");

    until(&mut runtime, "the project and its thread", |runtime| {
        runtime.state.main().is_some_and(|main| {
            let shell = &main.view.shell;
            main.first_run.welcome.is_none()
                && shell.projects.len() == 1
                && !shell.threads.is_empty()
                && main.new_draft().is_some()
        })
    });
    assert!(says(&runtime, "Imported 1 thread"));
    let main = runtime.state.main().expect("the main screen");
    assert_eq!(
        main.view.shell.projects[0].workspace_root,
        folder.display().to_string()
    );

    // Gone through once: not again, and not for a server that has projects.
    drop(runtime);
    let flag = home.path().join("home/.local/share/talia-desktop/welcomed");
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

/// The pictures of the welcome show it: a scene that did not would pass the walk unseen.
#[test]
fn the_welcomes_scenes_show_it() {
    for (name, words) in [
        ("welcome", "1 agent ready"),
        ("welcome-projects", "harbour-review"),
    ] {
        let store = Store::new(std::env::temp_dir().join("talia-native-no-session-here"));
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
