//! The pages that take the place of the thread, and their entries at the bottom of the sidebar
//! (`SidebarUtilityMenu`): after the settings' gear, one for each page that works, and on a page
//! only the way back.

use rune::{El, icon, row, text};

use crate::app::pages::Page;
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL_MEDIUM};
use crate::settings_page;

/// The pages that have an entry, in the web app's order.
const ENTRIES: &[Page] = &[];

/// The page in the thread's place, if one is open.
pub fn view(_app: &App, main: &Main, _dark: bool) -> Option<El> {
    match main.page()? {}
}

/// The bottom row of the sidebar.
pub fn footer(look: &Look, main: &Main) -> El {
    if main.page().is_some() {
        return back(look);
    }
    settings_page::footer(look).children(ENTRIES.iter().map(|&page| entry(look, page)))
}

fn entry(_look: &Look, page: Page) -> El {
    match page {}
}

fn back(look: &Look) -> El {
    row().h(44.0).px(8.0).pb(4.0).items_center().child(
        row()
            .key("page-back")
            .role("button")
            .focusable(true)
            .label("Back")
            .grow(1.0)
            .h(32.0)
            .px(8.0)
            .gap(8.0)
            .radius(8.0)
            .items_center()
            .hover_fill(look.hover)
            .child(icon(&icons::BACK, 16.0).color(look.muted))
            .child(text("Back").font(SMALL_MEDIUM).color(look.text))
            .on_press(|app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.close_page();
                }
            }),
    )
}
