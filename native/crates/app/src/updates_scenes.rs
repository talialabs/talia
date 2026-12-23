//! Updating a server and the agents' programs: made-up data for its pictures.

use serde_json::{Value, json};
use talia_native_client::attached::{File, Source};
use talia_native_client::{Action, Event, News, Refusal};

use crate::app::settings::Page;
use crate::app::{App, Main, Server};
use crate::scenes::{self, Scene};
use crate::settings_scenes;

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
    let Server::Scripted(actions) = &main.server else {
        return;
    };
    let asked = actions.iter().rev().find_map(|action| match action {
        Action::Fetch {
            number,
            source: Source::Own(_),
            ..
        } => Some(*number),
        _ => None,
    });
    if let Some(number) = asked {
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
