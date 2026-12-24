//! Updating a server and the agents' programs: made-up data for its pictures.

use serde_json::{Value, json};
use talia_native_client::attached::File;
use talia_native_client::updates::install;
use talia_native_client::{Action, Event, News, Refusal};

use crate::app::everything::{Part, Run, Step};
use crate::app::settings::Page;
use crate::app::{App, Main, Server};
use crate::scenes::{self, Scene};
use crate::settings_scenes;
use crate::usage_scenes;

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("update-server", |app| offered(app, false, "respawn")),
    ("update-server-dark", |app| offered(app, true, "respawn")),
    ("update-copy", |app| offered(app, false, "")),
    ("update-desktop", |app| {
        offered(app, false, "desktop-managed");
        if let Some(main) = app.main_mut() {
            main.update_server();
        }
    }),
    ("updates-window", |app| window(app, false)),
    ("updates-window-dark", |app| window(app, true)),
    ("updates-window-running", |app| {
        window(app, false);
        // The machine that is shown goes through it: a run looks at what its machines do.
        app.update_everything();
    }),
    ("updates-window-failed", |app| {
        window(app, false);
        // Longer than the window is wide, and with the machine on a line of its own.
        let why = "Codex: Active turns or a running server are using this provider. Finish or stop them, then try updating again.\nLighthouse";
        let failed = Part::Failed(why.to_owned());
        app.everything.show(run(&failed, &Part::Done));
    }),
    ("update-running", |app| {
        running(app, false);
    }),
    ("update-failed", |app| {
        running(app, false);
        if let Some(main) = app.main_mut() {
            let refusal = Refusal {
                tag: "ServerSelfUpdateError".to_owned(),
                text: json!({"reason": "The download did not finish."}).to_string(),
            };
            stream(main, News::Ended(Some(refusal)));
        }
    }),
    ("update-about", |app| {
        offered(app, false, "respawn");
        if let Some(main) = app.main_mut() {
            main.open_settings(Page::About);
        }
    }),
    ("update-providers", |app| providers(app, false, None)),
    ("update-providers-dark", |app| providers(app, true, None)),
    ("update-install", |app| installable(app, false, "idle")),
    ("update-install-dark", |app| installable(app, true, "idle")),
    ("update-installing", |app| {
        installable(app, false, "downloading")
    }),
    ("update-install-failed", |app| {
        installable(app, false, "failed")
    }),
    ("update-remove-runtime", |app| {
        installable(app, false, "succeeded");
        if let Some(main) = app.main_mut() {
            main.ask_remove_install("antigravity");
        }
    }),
    ("update-provider-failed", |app| {
        let state = json!({"status": "failed", "startedAt": "2026-12-21T12:00:00.000Z",
            "finishedAt": "2026-12-21T12:00:00.000Z",
            "message": "The update command exited with code 1.",
            "output": "npm error code EACCES\nnpm error syscall rename\nnpm error permission denied"});
        providers(app, false, Some(state));
    }),
];

/// A configuration whose server is a version behind and updates itself in `method`'s way
/// (none when empty), and whose Claude is behind too.
#[must_use]
pub fn config(method: &str) -> Value {
    let mut config = settings_scenes::config(46);
    let mut capabilities = json!({
        "serverSelfUpdateProgress": true, "serverUpdateThreadContinuation": true,
        "desktopAppUpdate": true,
    });
    if method.is_empty() {
        capabilities["serverInstallation"] = json!({"kind": "npx"});
    } else {
        capabilities["serverSelfUpdate"] = json!(method);
    }
    config["environment"] =
        json!({"label": "Lighthouse", "serverVersion": "0.1.16", "capabilities": capabilities});
    let claude = &mut config["providers"][0];
    claude["checkedAt"] = json!("2026-12-21T11:00:00.000Z");
    claude["versionAdvisory"] = json!({"status": "behind_latest", "currentVersion": "2.1.0",
        "latestVersion": "2.2.0", "updateCommand": "npm install -g @anthropic-ai/claude-code",
        "canUpdate": true, "message": null});
    config
}

/// Answers the question about the session: it may do both.
fn session(main: &mut Main) {
    for number in usage_scenes::sessions_asked(main) {
        let session = json!({"authenticated": true,
            "permissions": ["environment:maintain", "providers:manage"]});
        let file = Ok(File {
            bytes: session.to_string().into_bytes().into(),
            decoded: None,
        });
        main.heard(Event::Fetched { number, file });
    }
}

/// What the update says while it runs.
fn stream(main: &mut Main, news: News) {
    let Server::Scripted(actions) = &main.server else {
        return;
    };
    let asked = actions.iter().rev().find_map(|action| match action {
        Action::Follow { number, follow } if follow.method == "server.updateServerWithProgress" => {
            Some(*number)
        }
        _ => None,
    });
    if let Some(number) = asked {
        main.heard(Event::Streamed { number, news });
    }
}

fn offered(app: &mut App, dark: bool, method: &str) {
    scenes::tools(app, dark);
    if let Some(main) = app.main_mut() {
        main.set_config(&config(method));
        main.choose_model("claudeAgent", "claude-opus-5-5");
        session(main);
    }
}

/// The window of the arrow, before anything is pressed.
fn window(app: &mut App, dark: bool) {
    offered(app, dark, "respawn");
    app.everything.open = true;
    app.everything.unfolded = true;
}

fn run(programs: &Part, itself: &Part) -> Run {
    let step = |label: &str, programs: &Part, itself: &Part| Step {
        server: label.to_owned(),
        label: label.to_owned(),
        programs: programs.clone(),
        itself: itself.clone(),
        interrupts: false,
        after: None,
    };
    Run {
        steps: vec![
            step("Lighthouse", programs, itself),
            step("Harbour", &Part::Done, &Part::Done),
        ],
        app: Some("0.2.0".to_owned()),
        interrupts: false,
    }
}

fn running(app: &mut App, dark: bool) {
    offered(app, dark, "respawn");
    if let Some(main) = app.main_mut() {
        main.update_server();
        let installing = json!({"type": "progress", "stage": "installing"});
        stream(main, News::Values(vec![installing]));
    }
}

fn providers(app: &mut App, dark: bool, state: Option<Value>) {
    offered(app, dark, "respawn");
    if let Some(main) = app.main_mut() {
        if let Some(state) = state {
            let mut config = config("respawn");
            config["providers"][0]["updateState"] = state;
            main.set_config(&config);
        }
        main.open_settings(Page::Providers);
        main.show_provider("claudeAgent");
    }
}

/// An installation's state as the server says it: of a program that is missing, or, once it has
/// succeeded, of a downloaded runtime that can be removed.
#[must_use]
pub fn installation(phase: &str) -> Value {
    let done = phase == "succeeded";
    let version = done.then_some("1.4.0");
    json!({"driver": "antigravity", "operationId": (phase != "idle").then_some("install-1"),
        "phase": phase, "downloadedBytes": 18_400_000, "totalBytes": 46_100_000,
        "version": version, "installedVersion": version, "canRemove": done,
        "message": (phase == "failed").then_some("There is not enough space on the disk.")})
}

/// The settings' page of an Antigravity whose runtime is in this phase.
fn installable(app: &mut App, dark: bool, phase: &str) {
    offered(app, dark, "respawn");
    let Some(main) = app.main_mut() else { return };
    let mut config = config("respawn");
    let done = phase == "succeeded";
    let program = json!({"instanceId": "antigravity", "driver": "antigravity", "enabled": true,
        "installed": done, "status": if done { "ready" } else { "error" },
        "auth": {"status": "unknown"}, "models": [], "checkedAt": "2026-12-21T11:00:00.000Z",
        "setup": {"canAuthenticate": true, "canInstall": true}});
    if let Some(providers) = config["providers"].as_array_mut() {
        providers.push(program);
    }
    main.set_config(&config);
    main.open_settings(Page::Providers);
    main.show_provider("antigravity");
    let Server::Scripted(actions) = &main.server else {
        return;
    };
    let asked = actions.iter().rev().find_map(|action| match action {
        Action::Follow { number, follow } if follow.method == install::SUBSCRIBE => Some(*number),
        _ => None,
    });
    if let Some(number) = asked {
        let news = News::Values(vec![installation(phase)]);
        main.heard(Event::Streamed { number, news });
    }
}
