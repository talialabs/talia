//! Made-up data for pictures of a browser page being recorded.

use crate::app::App;
use crate::browser_scenes;

/// The panel's page with a recording running. Its file is in the temporary folder, and goes when
/// no picture has reached it.
pub fn running(app: &mut App, dark: bool) {
    browser_scenes::page(app, dark);
    app.downloads = Some(std::env::temp_dir().join("talia-native-scene-recording"));
    app.toggle_page_recording("tab-1");
}
