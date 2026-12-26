//! A picture of the notification settings, as with notifications chosen.

use talia_native_client::alerts::{Mode, Preferences};

use crate::app::App;
use crate::app::settings::Page;
use crate::settings_scenes;

pub fn settings(app: &mut App, dark: bool) {
    settings_scenes::page(app, dark, Page::General);
    app.notices.preferences = Some(Preferences {
        mode: Mode::Notifications,
        only_when_needed: true,
        in_app: true,
        join_requests: true,
    });
}
