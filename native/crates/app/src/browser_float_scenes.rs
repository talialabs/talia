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

/// For a test: a floating preview that still connects, of a device or else of the browser's page,
/// over commands that wait to be let through.
pub fn connecting(app: &mut App, device: bool) {
    if device {
        crate::devices_scenes::floating(app, false);
    } else {
        floating(app, false);
    }
    let Some(main) = app.main_mut() else { return };
    if device {
        main.device.live = None;
    } else {
        main.page.live = None;
    }
    let mut view = main.view.clone();
    let mut thread = crate::navigate_scenes::waiting_thread();
    if let Some(shown) = &view.thread {
        thread.id.clone_from(&shown.id);
    }
    view.thread = Some(std::sync::Arc::new(thread));
    main.show_at_once(view);
}
