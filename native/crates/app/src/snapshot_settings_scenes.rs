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
];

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
