//! Updating a server and the agents' programs: made-up data for its pictures.

use std::sync::Arc;

use serde_json::{Value, json};
use talia_native_client::access::{Ask, Reply};
use talia_native_client::attached::File;
use talia_native_client::command_link;
use talia_native_client::connection::{State as Connection, WayOut};
use talia_native_client::failure::{Cause, Failure, Hop, Stop};
use talia_native_client::shell::ThreadState;
use talia_native_client::updater::states::Update;
use talia_native_client::updates::{self as update, install};
use talia_native_client::{Action, Event, News, Refusal};

use crate::app::about::Computer;
use crate::app::everything::{Own, OwnStep, Part, Run, Step};
use crate::app::settings::Page;
use crate::app::updater::versions::Stands;
use crate::app::{App, Main, Server};
use crate::beside_scenes;
use crate::dictation_scenes;
use crate::palette_scenes;
use crate::release_scenes;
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
        app.everything.listed = true;
    }),
    ("updates-window-failed", |app| {
        window(app, false);
        // Longer than the window is wide, and with the machine on a line of its own.
        let why = "Codex: Active turns or a running server are using this provider. Finish or stop them, then try updating again.\nLighthouse";
        let failed = Part::Failed(why.to_owned());
        app.everything.show(run(&failed, &Part::Done));
        app.everything.listed = true;
    }),
    ("updates-machines", |app| machines(app, false, OLD)),
    ("updates-machines-dark", |app| machines(app, true, OLD)),
    ("updates-machines-running", |app| machines_run(app, OLD)),
    ("updates-machines-failed", machines_end),
    ("updates-machines-restarted", |app| {
        // The same after this app has restarted, while one of them still does.
        machines_end(app);
        let kept = app.kept_run();
        machines(app, false, NEW);
        if let Some(main) = app.main_mut() {
            main.set_config(&talia("Lighthouse", &updates_to_newest(NEW)));
        }
        if let Some(kept) = kept {
            app.go_on_with_run(kept);
        }
        app.everything.listed = true;
    }),
    ("updates-machines-done", |app| {
        // This app is new already.
        machines_run(app, NEW);
        for id in ["lighthouse", "harbour", "attic"] {
            back(app, id);
        }
    }),
    ("updates-machines-published", |app| {
        machines_run(app, OLD);
        let stage = json!({"type": "progress", "stage": "downloading", "updateId": "lighthouse",
            "note": "Its files are being published…"});
        if let Some(main) = app.server_mut("lighthouse") {
            let news = News::Values(vec![stage]);
            stream(main, update::UPDATE_SERVER_PROGRESS, news);
        }
    }),
    // Every server is done, and this app is about to restart, as the foot of the sidebar says.
    ("updates-machines-later", all_back),
    ("updates-machines-later-list", |app| {
        all_back(app);
        app.everything.listed = true;
    }),
    ("updates-restart", |app| restarts(app, false, true)),
    ("updates-restart-dark", |app| restarts(app, true, true)),
    ("updates-restart-foot", |app| restarts(app, false, false)),
    ("updates-restart-foot-dark", |app| {
        restarts(app, true, false)
    }),
    ("updates-restart-narrow", |app| {
        restarts(app, false, false);
        sidebar(app, NARROW);
    }),
    ("updates-restart-narrow-dark", |app| {
        restarts(app, true, false);
        sidebar(app, NARROW);
    }),
    ("updates-restart-wide", |app| {
        restarts(app, false, false);
        sidebar(app, WIDE);
    }),
    ("updates-restart-wide-dark", |app| {
        restarts(app, true, false);
        sidebar(app, WIDE);
    }),
    // Without the sidebar a message says it.
    ("updates-restart-message", |app| {
        restarts(app, false, false);
        sidebar(app, 0.0);
    }),
    ("updates-restart-agents", |app| {
        restarts(app, false, true);
        two_work(app);
    }),
    ("updates-restart-agents-foot", |app| {
        restarts(app, false, false);
        two_work(app);
    }),
    ("updates-restart-agents-wide", |app| {
        restarts(app, false, false);
        two_work(app);
        sidebar(app, WIDE);
    }),
    ("updates-restart-agents-message", |app| {
        restarts(app, false, false);
        two_work(app);
        sidebar(app, 0.0);
    }),
    ("updates-restarting", |app| {
        restarts(app, false, false);
        app.show_restarting();
    }),
    ("updates-restarting-wide", |app| {
        restarts(app, false, false);
        app.show_restarting();
        sidebar(app, WIDE);
    }),
    ("updates-downloading", |app| downloads(app, WIDE)),
    ("updates-downloading-narrow", |app| downloads(app, NARROW)),
    ("updates-slow", |app| slow(app, false)),
    ("updates-slow-dark", |app| slow(app, true)),
    ("updates-slow-narrow", |app| {
        slow(app, false);
        app.everything.listed = false;
        sidebar(app, NARROW);
    }),
    ("updates-failed", |app| failed(app, false)),
    ("updates-failed-dark", |app| failed(app, true)),
    ("updates-failed-narrow", |app| {
        failed(app, false);
        app.everything.listed = false;
        sidebar(app, NARROW);
    }),
    ("updates-waits", |app| {
        machines(app, false, OLD);
        work(app, 2);
        app.update_everything_when_done();
        app.everything.listed = true;
    }),
    ("updates-restart-written", |app| {
        restarts(app, false, false);
        if let Some(main) = app.main_mut() {
            main.open_settings(Page::Scheduled);
            main.new_task();
        }
    }),
    ("updates-restart-dictating", |app| {
        restarts(app, false, false);
        if let Some(main) = app.main_mut() {
            dictation_scenes::able(main, dictation_scenes::microphone());
            main.press_dictation();
            main.hear_microphone();
        }
    }),
    ("updates-restart-field", |app| {
        restarts(app, false, false);
        if let Some(main) = app.main_mut()
            && let Some(thread) = main.thread_id().map(str::to_owned)
        {
            main.start_title_rename(&thread);
        }
        // A scene has no keyboard: this is what a look at the window finds with it in that field.
        app.window_looked(Some(Stands::Field));
        app.updater.versions.takes_a_look();
    }),
    ("updates-restart-open", |app| {
        restarts(app, false, false);
        let now = app.time();
        if let Some(main) = app.main_mut() {
            main.open_palette(now);
        }
        // The clock of a scene stands, so the window is looked at once, before the palette is drawn.
        app.window_looked(Some(Stands::Open));
        app.updater.versions.takes_a_look();
    }),
    ("updates-restart-away", |app| {
        restarts(app, false, true);
        app.presence.idle = || Some(std::time::Duration::from_secs(60));
    }),
    ("updates-machines-app-failed", |app| {
        machines_run(app, OLD);
        let mut update = Update::new(OLD, true, true);
        update.found(NEW);
        update.download_failed("The connection to GitHub was lost.");
        app.updater.show(update, None);
        // "Retry" begins to download again.
        app.updater.show_installed(release_scenes::installed(OLD));
        for id in ["lighthouse", "harbour", "attic"] {
            back(app, id);
        }
        app.everything.listed = true;
    }),
    ("updates-machines-offline", |app| {
        offered_talia(app, false, (NEW, NEW), &[]);
        app.updater.show(Update::new(NEW, true, true), None);
        app.everything.open = true;
        app.everything.unfolded = Some(true);
    }),
    ("updates-ssh", over_ssh),
    ("updates-ssh-running", over_ssh_run),
    ("updates-ssh-failed", |app| {
        over_ssh_run(app);
        back(app, "lighthouse");
        let why = "talia 1a2b3c4, release 0.1.0-rehearsal.40 does not start:\nThe port is taken.\n\
                   The version before runs again.";
        if let Some(main) = app.server_mut("harbour")
            && let Some(number) = main.updates.run().map(|run| run.number())
        {
            main.failed_over_ssh(number, why.to_owned());
        }
    }),
    ("updates-ssh-done", |app| {
        over_ssh_run(app);
        back(app, "lighthouse");
        back(app, "harbour");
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
            stream(
                main,
                update::UPDATE_SERVER_PROGRESS,
                News::Ended(Some(refusal)),
            );
        }
    }),
    ("update-about", |app| {
        offered(app, false, "respawn");
        if let Some(main) = app.main_mut() {
            main.open_settings(Page::About);
        }
    }),
    ("machines-behind", |app| in_rows(app, false)),
    ("machines-behind-dark", |app| in_rows(app, true)),
    ("machines-behind-running", |app| in_rows_running(app, false)),
    ("machines-apart", |app| apart(app, false)),
    ("machines-apart-dark", |app| apart(app, true)),
    ("machines-behind-running-dark", |app| {
        in_rows_running(app, true);
    }),
    ("machines-behind-desktop", |app| {
        in_rows(app, false);
        if let Some(main) = app.server_mut("harbour") {
            let mut config = config("desktop-managed");
            config["environment"]["label"] = json!("Harbour");
            main.set_config(&config);
            main.update_server();
        }
    }),
    ("machine-menu", |app| row_menu(app, false)),
    ("machine-menu-dark", |app| row_menu(app, true)),
    ("machine-permissions", |app| permissions(app, false)),
    ("machine-permissions-dark", |app| permissions(app, true)),
    ("access-behind", |app| {
        offered(app, false, "respawn");
        if let Some(main) = app.main_mut() {
            main.open_settings(Page::Access);
        }
    }),
    ("about-command", |app| {
        command(app, false, command_link::State::Missing);
    }),
    ("about-command-installed", |app| {
        command(app, false, command_link::State::Installed);
    }),
    ("about-command-installed-dark", |app| {
        command(app, true, command_link::State::Installed);
    }),
    ("about-command-other-shell", |app| {
        command(app, false, command_link::State::Installed);
        app.about.computer = Some(mac("/opt/homebrew/bin/nu"));
    }),
    ("palette-command", |app| {
        palette_scenes::open(app, false, "talia command");
        app.about.computer = Some(mac("/bin/zsh"));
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
pub fn session(main: &mut Main) {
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

/// What this app and its machines are of, and what a press brings them to.
pub const OLD: &str = "0.1.0-rehearsal.34";
pub const NEW: &str = "0.1.0-rehearsal.40";

/// The configuration of a talia that says this of how it was installed.
#[must_use]
pub fn talia(label: &str, installation: &Value) -> Value {
    let mut config = config("");
    config["environment"] = json!({"label": label, "serverVersion": update::APP_VERSION,
        "capabilities": {"serverInstallation": installation}});
    config["providers"][0]["versionAdvisory"] = Value::Null;
    config
}

/// What a talia says that updates itself.
#[must_use]
pub fn updates_to_newest(release: &str) -> Value {
    json!({"kind": "talia", "release": release, "updatesTo": "newest"})
}

/// "Lighthouse" on the window, which is of release `own`, `others` aside, and "Cellar", which cannot
/// be reached. The app is of release `this`.
fn offered_talia(app: &mut App, dark: bool, (this, own): (&str, &str), others: &[(&str, Value)]) {
    let mut aside = Vec::new();
    for (name, installation) in others {
        scenes::tools(app, dark);
        let mut main = beside_scenes::taken(app);
        main.environment = (*name).to_owned();
        main.set_config(&talia(name, installation));
        aside.push((name.to_lowercase(), main));
    }
    scenes::tools(app, dark);
    if let Some(main) = app.main_mut() {
        main.environment = "Lighthouse".to_owned();
        main.set_config(&talia("Lighthouse", &updates_to_newest(own)));
    }
    let names = others.iter().map(|(name, _)| *name);
    app.machines.known = { ["Lighthouse"].into_iter().chain(names).chain(["Cellar"]) }
        .map(|name| beside_scenes::known(&name.to_lowercase(), name))
        .collect();
    app.machines.current = Some("lighthouse".to_owned());
    for (id, main) in aside {
        app.machines.hold_screen(&id, main);
    }
    app.releases.this = Some(this.to_owned());
    // Nothing is asked of a network.
    app.releases.download = None;
}

/// Four machines are behind, and so is this app where it is of the old release. One of them cannot
/// update itself.
fn machines(app: &mut App, dark: bool, this: &str) {
    let others = [
        ("Harbour", updates_to_newest(OLD)),
        ("Attic", updates_to_newest("0.1.0-rehearsal.30")),
        ("Workshop", by_hand()),
    ];
    offered_talia(app, dark, (this, OLD), &others);
    let mut ready = Update::new(this, true, true);
    if this != NEW {
        ready.download_done(NEW);
    }
    app.updater.show(ready, None);
    app.aim_servers();
    for id in ["lighthouse", "harbour", "attic", "workshop"] {
        if let Some(main) = app.server_mut(id) {
            session(main);
        }
    }
    app.everything.open = true;
    app.everything.unfolded = Some(true);
}

/// The same machines in the settings, each with a sign of its own.
fn in_rows(app: &mut App, dark: bool) {
    machines(app, dark, OLD);
    // "Install" on the About page has something to install.
    let ready = release_scenes::ready(NEW);
    app.updater
        .show_ready(release_scenes::installed(OLD), ready);
    app.everything.open = false;
    app.machines.map.as_list = true;
    let signs = [
        ("lighthouse", updates_to_newest(OLD), "laptop"),
        ("harbour", updates_to_newest(OLD), "mac-mini"),
        ("attic", updates_to_newest("0.1.0-rehearsal.30"), "linux"),
        ("workshop", by_hand(), "desktop"),
    ];
    for (id, installation, sign) in signs {
        if let Some(main) = app.server_mut(id) {
            let mut config = talia(&main.environment, &installation);
            config["environment"]["platform"] = json!({"machine": sign});
            main.set_config(&config);
        }
    }
    if let Some(main) = app.main_mut() {
        main.open_settings(Page::Environments);
    }
}

/// This app cannot talk to three of them: it has started the server of "Harbour" over SSH, that of
/// "Attic" somebody else, and "Workshop" is newer than the app.
fn apart(app: &mut App, dark: bool) {
    in_rows(app, dark);
    app.ssh.assume_ours("harbour");
    app.aim_servers();
    for (id, cause) in [
        ("harbour", Cause::Outdated),
        ("attic", Cause::Outdated),
        ("workshop", Cause::Newer),
    ] {
        if let Some(main) = app.server_mut(id) {
            let stop = Stop::at(Hop::Machine).cause(cause);
            main.view.connection = Connection::Blocked {
                reason: Failure::new("This server speaks another version.", stop),
                way_out: WayOut::None,
            };
        }
    }
}

/// The menu of "Harbour", with its signs.
fn row_menu(app: &mut App, dark: bool) {
    in_rows(app, dark);
    app.toggle_machine_menu("harbour");
    may(app, "harbour", &["orchestration:read", "settings:write"]);
    app.show_machine_signs(true);
}

/// What this app may do at "Harbour".
fn permissions(app: &mut App, dark: bool) {
    in_rows(app, dark);
    app.toggle_machine_permissions("harbour");
    let some = [
        "orchestration:read",
        "orchestration:operate",
        "preview:operate",
    ];
    may(app, "harbour", &some);
}

/// The machine says what the session may do there.
pub fn may(app: &mut App, id: &str, scopes: &[&str]) {
    let Some(main) = app.server_mut(id) else {
        return;
    };
    let Server::Scripted(actions) = &main.server else {
        return;
    };
    let asked = actions.iter().rev().find_map(|action| match action {
        Action::Access {
            number,
            ask: Ask::Session,
        } => Some(*number),
        _ => None,
    });
    if let Some(number) = asked {
        let scopes = scopes.iter().map(|one| (*one).to_owned()).collect();
        let answer = Ok(Reply::Session {
            scopes,
            policy: None,
        });
        main.heard(Event::Access { number, answer });
    }
}

/// "Update" was pressed in three rows: one server downloads, one restarts and is away, and one did
/// not get it.
fn in_rows_running(app: &mut App, dark: bool) {
    in_rows(app, dark);
    for id in ["lighthouse", "harbour", "attic"] {
        if let Some(main) = app.server_mut(id) {
            main.update_server();
            let stage = json!({"type": "progress", "stage": "downloading", "updateId": id});
            let news = News::Values(vec![stage]);
            stream(main, update::UPDATE_SERVER_PROGRESS, news);
        }
    }
    accepts(app, "attic");
    if let Some(main) = app.server_mut("attic") {
        main.view.connection = Connection::Waiting {
            failures: 1,
            reason: "Connection refused (os error 111)".into(),
        };
    }
    if let Some(main) = app.server_mut("harbour") {
        let refusal = Refusal {
            tag: "ServerSelfUpdateError".to_owned(),
            text: json!({"reason": "The download did not finish."}).to_string(),
        };
        let news = News::Ended(Some(refusal));
        stream(main, update::UPDATE_SERVER_PROGRESS, news);
    }
}

/// What a server says of itself that is of the old release and that somebody has started.
fn by_hand() -> Value {
    json!({"kind": "talia", "release": OLD, "cannotUpdate": "talia was started by hand there, not \
        as its background service. Stop it, run `talia update` on that machine, and start it \
        again."})
}

/// Two were started by hand. "Harbour" was by this app, over SSH, which is new already.
fn over_ssh(app: &mut App) {
    let others = [("Harbour", by_hand()), ("Workshop", by_hand())];
    offered_talia(app, false, (NEW, OLD), &others);
    app.updater.show(Update::new(NEW, true, true), None);
    app.ssh.assume_ours("harbour");
    app.aim_servers();
    for id in ["lighthouse", "harbour", "workshop"] {
        if let Some(main) = app.server_mut(id) {
            session(main);
        }
    }
    app.everything.open = true;
    app.everything.unfolded = Some(true);
}

/// "Update" was pressed: one restarts, and the machine of the other fetches the new version.
fn over_ssh_run(app: &mut App) {
    over_ssh(app);
    app.update_everything();
    app.everything.listed = true;
    accepts(app, "lighthouse");
    if let Some(main) = app.server_mut("harbour")
        && let Some(number) = main.updates.run().map(|run| run.number())
    {
        main.taken_over_ssh(number, "harbour".to_owned());
    }
}

/// "Update" was pressed: one still downloads, one installs, and one restarts.
fn machines_run(app: &mut App, this: &str) {
    machines_run_in(app, false, this);
}

fn machines_run_in(app: &mut App, dark: bool, this: &str) {
    machines(app, dark, this);
    app.update_everything();
    app.everything.listed = true;
    for (id, stages) in [
        ("lighthouse", &["downloading"][..]),
        ("harbour", &["downloading", "installing"]),
        ("attic", &["downloading", "installing"]),
    ] {
        let Some(main) = app.server_mut(id) else {
            continue;
        };
        for stage in stages {
            let stage = json!({"type": "progress", "stage": stage, "updateId": id,
                "targetVersion": update::APP_VERSION});
            stream(
                main,
                update::UPDATE_SERVER_PROGRESS,
                News::Values(vec![stage]),
            );
        }
    }
    accepts(app, "attic");
}

/// The server has the update and restarts.
fn accepts(app: &mut App, id: &str) {
    let complete = json!({"type": "complete", "result": {"targetVersion": update::APP_VERSION,
        "method": "boot-service", "updateId": id}});
    if let Some(main) = app.server_mut(id) {
        stream(
            main,
            update::UPDATE_SERVER_PROGRESS,
            News::Values(vec![complete]),
        );
    }
}

/// The server is back with the new release.
fn back(app: &mut App, id: &str) {
    accepts(app, id);
    let Some(main) = app.server_mut(id) else {
        return;
    };
    let config = talia(&main.environment, &updates_to_newest(NEW));
    let ready = json!({"type": "ready", "payload": {"at": "later",
        "environment": {"serverVersion": update::APP_VERSION}, "updateOutcome": {"id": id, "status": "committed",
        "fromVersion": update::APP_VERSION, "targetVersion": update::APP_VERSION}}});
    stream(main, update::LIFECYCLE, News::Values(vec![ready]));
    main.set_config(&config);
}

fn all_back(app: &mut App) {
    machines_run(app, OLD);
    for id in ["lighthouse", "harbour", "attic"] {
        back(app, id);
    }
    app.everything.listed = false;
    app.everything_tick(app.time());
}

/// How wide the sidebar can be: the least, and one with room for every word.
const NARROW: f32 = 208.0;
const WIDE: f32 = 320.0;

/// The sidebar is so wide. Without a width it is hidden.
fn sidebar(app: &mut App, wide: f32) {
    if let Some(main) = app.main_mut() {
        main.resize_list(wide, crate::SIZE.0);
    }
}

/// Only this app is behind, and its new version is fetched.
fn downloads(app: &mut App, wide: f32) {
    offered_talia(app, false, (OLD, NEW), &[]);
    let mut update = Update::new(OLD, true, true);
    update.found(NEW);
    update.received(40.0);
    app.updater.show(update, None);
    app.everything.show(Run {
        app: Some(OwnStep {
            to: NEW.to_owned(),
            stands: Own::Waits,
        }),
        ..Run::default()
    });
    sidebar(app, wide);
}

/// One machine is at it for a long time.
fn slow(app: &mut App, dark: bool) {
    machines_run_in(app, dark, OLD);
    let mut run = app.everything.run().cloned().unwrap_or_default();
    for (step, minutes) in run.steps.iter_mut().zip([1, 4, 2]) {
        step.started -= minutes * 60_000;
    }
    app.everything.show(run);
    sidebar(app, WIDE);
}

/// One failed, and all others are done.
fn failed(app: &mut App, dark: bool) {
    machines_end_in(app, dark);
    back(app, "attic");
    app.everything_tick(app.time());
    sidebar(app, WIDE);
}

/// Only this app was behind, and it is about to restart. `open`: the list over the foot is.
fn restarts(app: &mut App, dark: bool, open: bool) {
    offered_talia(app, dark, (OLD, NEW), &[]);
    app.show_as_own();
    work(app, 0);
    app.updater
        .show_ready(release_scenes::installed(OLD), release_scenes::ready(NEW));
    app.update_everything();
    app.everything.listed = open;
}

/// Two agents began since.
fn two_work(app: &mut App) {
    work(app, 2);
}

/// So many of the threads work.
fn work(app: &mut App, many: usize) {
    let Some(main) = app.main_mut() else { return };
    let mut view = main.view.clone();
    for (at, thread) in { Arc::make_mut(&mut view.shell).threads.iter_mut() }.enumerate() {
        let thread = Arc::make_mut(thread);
        thread.turn_over = at >= many;
        thread.state = if at < many {
            ThreadState::Working
        } else {
            ThreadState::Idle
        };
    }
    main.show_at_once(view);
}

/// One is done, one is not, and one still restarts: the person says when this app does.
fn machines_end(app: &mut App) {
    machines_end_in(app, false);
}

fn machines_end_in(app: &mut App, dark: bool) {
    machines_run_in(app, dark, OLD);
    back(app, "lighthouse");
    let why = "talia 0.1.0-rehearsal.40 was not installed: there are 212 MB free, and 640 MB are \
               needed. Nothing was changed.";
    if let Some(main) = app.server_mut("harbour") {
        let refusal = Refusal {
            tag: "ServerSelfUpdateError".to_owned(),
            text: json!({"reason": why}).to_string(),
        };
        stream(
            main,
            update::UPDATE_SERVER_PROGRESS,
            News::Ended(Some(refusal)),
        );
    }
    app.everything_tick(app.time());
}

/// What this stream says next.
fn stream(main: &mut Main, method: &str, news: News) {
    let Server::Scripted(actions) = &main.server else {
        return;
    };
    let asked = actions.iter().rev().find_map(|action| match action {
        Action::Follow { number, follow } if follow.method == method => Some(*number),
        _ => None,
    });
    if let Some(number) = asked {
        main.heard(Event::Streamed { number, news });
    }
}

/// A Mac that nobody has, with this shell.
fn mac(shell: &str) -> Computer {
    Computer {
        home: "/Users/keeper/".into(),
        program: "/Applications/talia.app/Contents/MacOS/talia".into(),
        path: None,
        shell: Some(shell.to_owned()),
    }
}

/// Its About page: how the command stands is said, never read.
fn command(app: &mut App, dark: bool, state: command_link::State) {
    offered(app, dark, "respawn");
    let computer = mac("/bin/zsh");
    app.about.command = Some(command_link::Status {
        link: command_link::link_of(&computer.home),
        state,
        shadowed_by: None,
        on_path: false,
        temporary: false,
    });
    app.about.computer = Some(computer);
    if let Some(main) = app.main_mut() {
        main.open_settings(Page::About);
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
    app.everything.unfolded = Some(true);
}

fn run(programs: &Part, itself: &Part) -> Run {
    let step = |label: &str, programs: &Part, itself: &Part| Step {
        programs: programs.clone(),
        itself: itself.clone(),
        ..Step::of(label, label)
    };
    Run {
        steps: vec![
            step("Lighthouse", programs, itself),
            step("Harbour", &Part::Done, &Part::Done),
        ],
        app: Some(OwnStep {
            to: "0.2.0".to_owned(),
            stands: Own::Asks,
        }),
        ..Run::default()
    }
}

/// A run in which a machine failed that is not there any more, without this app.
#[must_use]
pub fn failed_machine() -> Run {
    let failed = Part::Failed("There is no room.".to_owned());
    Run {
        app: None,
        ..run(&Part::No, &failed)
    }
}

fn running(app: &mut App, dark: bool) {
    offered(app, dark, "respawn");
    if let Some(main) = app.main_mut() {
        main.update_server();
        let installing = json!({"type": "progress", "stage": "installing"});
        stream(
            main,
            update::UPDATE_SERVER_PROGRESS,
            News::Values(vec![installing]),
        );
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
