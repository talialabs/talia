//! The SnapShots page over a desktop that is stood in: for its pictures.

use std::sync::Arc;

use rune::privacy::{self, Permission, PermissionStatus};
use serde_json::json;
use talia_native_client::snapshot::{Ask, Desktop, Failure, Taken};

use crate::app::App;
use crate::app::settings::Page;
use crate::app::snapshot_settings::{Bound, ENABLED, Step};
use crate::scenes::{self, Scene};

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("snapshot-settings", |app| on(app, false, false)),
    ("snapshot-settings-dark", |app| on(app, true, false)),
    ("snapshot-settings-recording", |app| {
        on(app, false, false);
        app.snap.recorder.begin();
    }),
    ("snapshot-settings-no-leave", |app| on(app, false, true)),
    ("snapshot-settings-set-up", |app| {
        on(app, false, true);
        app.open_snapshot_setup(Step::Access, false);
    }),
    ("snapshot-tile", tile),
];

/// A snapshot in the draft, with its app's text.
fn tile(app: &mut App) {
    scenes::tools(app, false);
    let Some(main) = app.main_mut() else { return };
    let Some(thread) = main.thread_id().map(str::to_owned) else {
        return;
    };
    let rgba = vec![180; 160 * 100 * 4];
    let Ok(png) = rune::image::encode_png_rgba8(160, 100, &rgba) else {
        return;
    };
    let source = json!({
        "kind": "snap-shot", "capturedAt": "2026-01-02T03:04:05.006Z",
        "appName": "Notes", "windowTitle": "Shopping", "accessibleText": "Shopping\noat milk",
    });
    main.take_picture(&thread, "window.png", png, Some(Arc::new(source)));
}

#[derive(Debug)]
struct Stood {
    asks_leave: bool,
}

impl Desktop for Stood {
    fn take(&self, _: &Ask) -> Result<Taken, Failure> {
        Err(Failure::NoWindow)
    }

    fn needs_screen_recording(&self) -> bool {
        self.asks_leave
    }

    fn can_flash(&self) -> bool {
        true
    }

    fn can_read_text(&self) -> bool {
        true
    }
}

fn on(app: &mut App, dark: bool, asks_leave: bool) {
    scenes::tools(app, dark);
    if !asks_leave {
        privacy::set_headless_status(Permission::Accessibility, PermissionStatus::Granted);
    }
    app.snapshots = Some(Arc::new(Stood { asks_leave }));
    let Some(main) = app.main_mut() else { return };
    main.keep_preference(ENABLED, json!(true));
    main.open_settings(Page::SnapShots);
    app.sync_snapshot_shortcut();
    if !asks_leave {
        app.snap.bound = Bound::On;
    }
}
