//! Made-up data for pictures of a browser page or a device screen being recorded.

use crate::app::App;
use crate::{browser_scenes, devices_scenes};

/// The panel's page with a recording running. Its file is in the temporary folder, and goes when
/// no picture has reached it.
pub fn running(app: &mut App, dark: bool) {
    browser_scenes::page(app, dark);
    into_temporary(app);
    app.toggle_page_recording("tab-1");
}

/// The same for a device's screen.
pub fn device(app: &mut App, dark: bool) {
    devices_scenes::screen(app, dark);
    into_temporary(app);
    app.toggle_device_recording();
}

fn into_temporary(app: &mut App) {
    app.downloads = Some(std::env::temp_dir().join("talia-native-scene-recording"));
}
