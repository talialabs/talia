//! Scenes of the sign that a newer version is out, and of the About page's row.

use talia_native_client::releases::Newer;
use talia_native_client::updater::states::Update;
use talia_native_client::updater::unpack::Seal;
use talia_native_client::updater::{LINUX, Ready};

use crate::app::App;
use crate::app::settings::Page;
use crate::app::updater::Installed;
use crate::scenes::tools;

const NOTES: &str = "talia 0.2.0 is an early pre-release.\n\n**Works:** threads with Claude and \
     Codex, terminals, diffs.\n\n- Projects are cloned from their address.\n- `talia import` copies \
     threads.\n\nSee [the list](https://github.com/talialabs/talia/releases).";

/// A build that was released. Its list is nowhere: a press never goes to the net.
fn released(app: &mut App, dark: bool) {
    tools(app, dark);
    app.releases.this = Some("0.1.0".to_owned());
    app.releases.download = Some("talia-mac-app-arm64.zip");
    app.releases.list = String::new();
}

fn newer() -> Newer {
    Newer {
        version: "0.2.0".to_owned(),
        page: "https://github.com/talialabs/talia/releases/tag/v0.2.0".to_owned(),
        notes: NOTES.to_owned(),
        folder: None,
    }
}

fn found(app: &mut App) {
    app.releases.found(newer());
}

/// This app in a folder that is not there: a press goes as far as looking for it, and says so.
pub(crate) fn installed(this: &str) -> Installed {
    Installed {
        package: LINUX,
        app: "/no-such-folder/talia-desktop".into(),
        this: this.to_owned(),
    }
}

/// What was fetched of this version. It lies nowhere.
pub(crate) fn ready(version: &str) -> Ready {
    Ready {
        version: version.to_owned(),
        seal: Seal::of_nothing(),
    }
}

/// A copy that the app can replace has fetched the newer version: the sign, and the question that
/// a press of it asks.
pub(crate) fn fetched(app: &mut App, dark: bool, asks: bool) {
    released(app, dark);
    found(app);
    let mut update = Update::new("0.1.0", true, true);
    update.download_done("0.2.0");
    app.updater.show_ready(installed("0.1.0"), ready("0.2.0"));
    app.updater.show(update, Some(newer()));
    if asks {
        app.updater.ask();
    } else if let Some(main) = app.main_mut() {
        main.open_settings(Page::About);
    }
}

/// A newer version is out, and its notice is open.
pub(crate) fn notice(app: &mut App, dark: bool) {
    released(app, dark);
    found(app);
    app.releases.open = true;
}

/// The About page, with or without a newer version.
pub(crate) fn about(app: &mut App, dark: bool, newer: bool) {
    released(app, dark);
    if newer {
        found(app);
    }
    if let Some(main) = app.main_mut() {
        main.open_settings(Page::About);
    }
}
