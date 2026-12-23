//! The SnapShots page over a desktop that is stood in: for its pictures.

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::json;
use talia_native_client::snapshot::linux::config::Preview;
use talia_native_client::snapshot::linux::edit::Operation;
use talia_native_client::snapshot::linux::setup::{
    Extension, ExtensionStatus, Helper, HelperStatus, Mode, Shortcut, State,
};
use talia_native_client::snapshot::linux::{Backend, Compositor, Env};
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
    ("snapshot-settings-linux", |app| linux(app, kde())),
    ("snapshot-settings-linux-gnome", |app| {
        linux(app, gnome());
        app.open_snapshot_setup(Step::Access, false);
    }),
    ("snapshot-settings-linux-niri", |app| {
        linux(app, niri());
        app.open_snapshot_setup(Step::Shortcut, false);
        app.snap.bound = Bound::On;
        app.snap.linux.preview = Some(Ok(preview()));
    }),
];

#[derive(Debug)]
struct Stood {
    asks_leave: bool,
    linux: Option<Env>,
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

    fn linux(&self) -> Option<&Env> {
        self.linux.as_ref()
    }
}

fn on(app: &mut App, dark: bool, asks_leave: bool) {
    scenes::tools(app, dark);
    app.snapshots = Some(Arc::new(Stood {
        asks_leave,
        linux: None,
    }));
    let Some(main) = app.main_mut() else { return };
    main.keep_preference(ENABLED, json!(true));
    main.open_settings(Page::SnapShots);
    app.sync_snapshot_shortcut();
    if !asks_leave {
        app.snap.bound = Bound::On;
    }
}

/// A Linux desktop as the page would be told of it. Nothing of the machine is asked.
fn linux(app: &mut App, state: State) {
    on(app, false, false);
    let env = Env {
        current_desktop: String::new(),
        sandboxed: false,
        session_type: None,
        wayland_display: None,
        runtime_dir: None,
        niri_socket: None,
        niri_config: None,
        home: PathBuf::from("/home/ada"),
        config_home: None,
        data_home: None,
        bus: None,
        tools: None,
    };
    app.snapshots = Some(Arc::new(Stood {
        asks_leave: false,
        linux: Some(env),
    }));
    app.snap.linux.desktop = Some(state);
}

fn kde() -> State {
    State {
        mode: Mode::Portal,
        desktop: Some(Compositor::Kde),
        backend: Some(Backend::Kde),
        kde: Some(Helper {
            status: HelperStatus::NotInstalled,
            message: "Install the helper to capture windows on KDE.".to_owned(),
        }),
        shortcut: Shortcut {
            registered: true,
            label: Some("Ctrl+Shift+2".to_owned()),
            ..Shortcut::default()
        },
        ..State::default()
    }
}

fn gnome() -> State {
    State {
        mode: Mode::Portal,
        desktop: Some(Compositor::Gnome),
        backend: Some(Backend::Picker),
        gnome: Some(Extension {
            status: ExtensionStatus::NotInstalled,
            message: String::new(),
        }),
        ..State::default()
    }
}

fn niri() -> State {
    State {
        mode: Mode::Portal,
        desktop: Some(Compositor::Niri),
        backend: Some(Backend::Niri),
        shortcut: Shortcut {
            action_registered: Some(true),
            ..Shortcut::default()
        },
        shortcut_binding: Some(
            "Ctrl+Shift+2 { spawn \"talia-native\" \"--capture\"; }".to_owned(),
        ),
        shortcut_config_path: Some(PathBuf::from("/home/ada/.config/niri/config.kdl")),
        ..State::default()
    }
}

fn preview() -> Preview {
    let before = "binds {\n    Mod+T { spawn \"alacritty\"; }\n}\n";
    let after = "binds {\n    Mod+T { spawn \"alacritty\"; }\n    \
                 Ctrl+Shift+2 { spawn \"talia-native\" \"--capture\"; }\n}\n";
    let path = PathBuf::from("/home/ada/.config/niri/config.kdl");
    Preview {
        id: "scene".to_owned(),
        resolved_path: path.clone(),
        path,
        before: before.to_owned(),
        after: after.to_owned(),
        shortcut: "Ctrl+Shift+2".to_owned(),
        operation: Operation::Install,
    }
}
