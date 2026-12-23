//! Made-up data for pictures of the browser floating over a chat.

use crate::app::App;
use crate::browser_scenes;

/// The panel's page, floated over the conversation.
pub fn floating(app: &mut App, dark: bool) {
    browser_scenes::page(app, dark);
    if let Some(main) = app.main_mut() {
        main.float_browser("tab-1");
    }
}
