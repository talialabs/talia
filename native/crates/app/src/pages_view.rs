//! The pages that take the place of the thread, and their entries at the bottom of the sidebar
//! (`SidebarUtilityMenu`): after the settings' gear, one for each page that works, and on a page
//! only the way back.

use rune::{El, el, icon, row, text};

use crate::app::pages::Page;
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL_MEDIUM};
use crate::{issues_view, settings_page, workflows_view};

/// The pages that have an entry, in the web app's order.
const ENTRIES: &[Page] = &[Page::Issues, Page::Workflows];

/// The page in the thread's place, if one is open.
pub fn view(app: &App, main: &Main, dark: bool) -> Option<El> {
    match main.page()? {
        Page::Issues => Some(issues_view::view(app, main, dark)),
        Page::Workflows => Some(workflows_view::page(app, main, dark)),
    }
}

/// A page whose feature the server has switched off has no button.
fn available(main: &Main, page: Page) -> bool {
    match page {
        Page::Issues => true,
        Page::Workflows => main.workflows_on(),
    }
}

/// The bottom row of the sidebar.
pub fn footer(look: &Look, main: &Main) -> El {
    if main.page().is_some() {
        return back(look);
    }
    let pages = ENTRIES.iter().filter(|&&page| available(main, page));
    settings_page::footer(look).children(pages.map(|&page| entry(look, page)))
}

fn entry(look: &Look, page: Page) -> El {
    let (key, sign, words) = match page {
        Page::Issues => ("open-issues", &icons::CIRCLE_DOT, "Issues"),
        Page::Workflows => ("open-workflows", &workflows_view::WORKFLOW, "Workflows"),
    };
    el().key(key)
        .size(32.0, 32.0)
        .radius(8.0)
        .center()
        .role("button")
        .focusable(true)
        .label(words)
        .help(words)
        .hover_fill(look.hover)
        .child(icon(sign, 16.0).color(look.muted))
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.open_page(page);
            }
        })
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
