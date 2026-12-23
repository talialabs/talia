//! The pages that take the place of the thread, and their entries at the bottom of the sidebar
//! (`SidebarUtilityMenu`): after the settings' gear, one for each page that works, and on a page
//! only the way back.

use rune::{El, Icon, el, icon, row, text};

use crate::app::pages::Page;
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL_MEDIUM};
use crate::{issues_view, notices_view, pulls_view, settings_page, usage_view, workflows_view};

/// The pages that have an entry, in the web app's order.
const ENTRIES: &[Page] = &[Page::Pulls, Page::Issues, Page::Workflows, Page::Usage];

/// The page in the thread's place, if one is open.
pub fn view(app: &App, main: &Main, dark: bool, window: f32) -> Option<El> {
    match main.page()? {
        Page::Issues => Some(issues_view::view(app, main, dark, window)),
        Page::Pulls => Some(pulls_view::view(app, main, dark, window)),
        Page::Workflows => Some(workflows_view::page(app, main, dark)),
        // A new tab is drawn in its pane.
        Page::NewTab | Page::Usage => None,
    }
}

/// The page that lies over everything, if one is open.
pub fn overlay(app: &App, main: &Main, dark: bool, window: (f32, f32)) -> Option<El> {
    match main.page()? {
        Page::Issues | Page::Pulls | Page::Workflows | Page::NewTab => None,
        Page::Usage => Some(usage_view::overlay(app, main, dark, window)),
    }
}

/// A page whose feature the server has switched off has no button.
fn available(main: &Main, page: Page) -> bool {
    match page {
        Page::Pulls | Page::Issues | Page::Usage | Page::NewTab => true,
        Page::Workflows => main.workflows_on(),
    }
}

/// Whether the foot of the sidebar is only the way back from a page.
pub(crate) fn covered(main: &Main) -> bool {
    // A page that covers the whole window leaves the sidebar as it is, and so does a new tab.
    let stays = |page| matches!(page, Page::Usage | Page::NewTab);
    main.page().is_some_and(|page| !stays(page))
}

/// The bottom row of the sidebar.
pub fn footer(app: &App, look: &Look, main: &Main) -> El {
    if covered(main) {
        return back(look).children(notices_view::undo(app, look, main));
    }
    let pages = ENTRIES.iter().filter(|&&page| available(main, page));
    settings_page::footer(look, main.mcp_failing() > 0)
        .children(pages.map(|&page| entry(look, page)))
        .children(notices_view::undo(app, look, main))
}

fn entry(look: &Look, page: Page) -> El {
    let (key, sign, name): (&str, &'static Icon, &str) = match page {
        Page::Issues => ("open-issues", &icons::CIRCLE_DOT, "Issues"),
        Page::Pulls => ("open-pulls", &icons::PULL_REQUEST, "Pull requests"),
        Page::Workflows => ("open-workflows", &workflows_view::WORKFLOW, "Workflows"),
        Page::Usage => ("open-usage", &icons::CHART, "Usage"),
        Page::NewTab => ("open-new-tab", &icons::PLUS, "New tab"),
    };
    el().key(key)
        .size(32.0, 32.0)
        .radius(8.0)
        .center()
        .role("button")
        .focusable(true)
        .label(name)
        .help(name)
        .hover_fill(look.hover)
        .child(icon(sign, 16.0).color(look.muted))
        .on_press(move |app: &mut App| {
            let now = app.time();
            if let Some(main) = app.main_mut() {
                match page {
                    Page::Issues | Page::Pulls | Page::Workflows => main.open_page(page),
                    Page::Usage => main.open_usage(now),
                    Page::NewTab => main.new_tab(),
                }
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
