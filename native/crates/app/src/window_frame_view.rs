//! The window itself: what is drawn, which is what a quit that is not confirmed yet says
//! (`QuitHoldOverlay`). The state is in `app/window_frame.rs`.

use rune::{El, col, el, text};
use talia_native_client::window_frame::Hint;

use crate::app::App;
use crate::look::SMALL_MEDIUM;

/// Over the middle of the window; it takes no presses.
pub fn quit_hint(app: &App, dark: bool) -> Option<El> {
    let words = match app.window_frame.quit_hint()? {
        Hint::Hold => "Hold ⌘Q to quit",
        Hint::Release => "Release ⌘Q to quit",
        Hint::Again => "Press ⌘Q again to quit",
    };
    let look = app.look(dark);
    let pill = el()
        .key("pill")
        .px(20.0)
        .py(12.0)
        .radius(12.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .child(text(words).font(SMALL_MEDIUM).color(look.text));
    Some(
        col()
            .key("quit-hint")
            .role("status")
            .label(words)
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .center()
            .raise()
            .modal_exempt(true)
            .child(pill),
    )
}
