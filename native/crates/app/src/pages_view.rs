//! The pages, each in the pane of its tab, and their entries at the bottom of the sidebar
//! (`SidebarUtilityMenu`): after the settings' gear, one for each page that works, and on a page
//! only the way back. A person can hide them (`navigation_entries_view.rs`).

use rune::{El, Icon, Tx, col, icon, row, text};
use talia_native_parts::button::{IconButton, Square};

use crate::app::pages::Page;
use crate::app::{App, Main};
use crate::icons;
use crate::issues_view::tool;
use crate::look::{Look, SMALL_MEDIUM};
use crate::{
    drag_view, issues_view, notices_view, pulls_view, settings_page, tabs_view, usage_view,
    workflows_view,
};

mod panel;

pub(crate) use panel::menu as panel_menu;

/// The pages that have an entry, in the web app's order.
const ENTRIES: &[Page] = &[Page::Pulls, Page::Issues, Page::Workflows, Page::Usage];

/// The page that the pane shows, if it shows one. The pane is `wide` points across.
pub fn view(app: &App, main: &Main, dark: bool, window: f32, wide: f32) -> Option<El> {
    match main.tab_page()? {
        Page::Issues => Some(issues_view::view(app, main, dark, window, wide)),
        Page::Pulls => Some(pulls_view::view(app, main, dark, window, wide)),
        Page::Workflows => Some(workflows_view::page(app, main, dark)),
        Page::NewTab | Page::Usage => None,
    }
}

/// The page in the place of the panes, if one is open, and what it opens over the window.
pub fn in_their_place(app: &App, main: &Main, dark: bool, window: (f32, f32)) -> Option<[El; 2]> {
    match main.page()? {
        Page::Issues | Page::Pulls | Page::Workflows | Page::NewTab => None,
        Page::Usage => Some(usage_view::view(app, main, dark, window)),
    }
}

/// The signs of the pages.
pub fn sign(page: Page) -> &'static Icon {
    match page {
        Page::Issues => &icons::CIRCLE_DOT,
        Page::Pulls => &icons::PULL_REQUEST,
        Page::Workflows => &workflows_view::WORKFLOW,
        Page::Usage => &icons::CHART,
        Page::NewTab => &icons::PLUS,
    }
}

/// In a narrower pane what is chosen stands in the list's place.
const SPLIT: f32 = 720.0;
/// The least of what is beside the list, and of the list next to it.
const LEAST: f32 = 360.0;

/// How wide what is beside the list of a page is drawn: 43% of the window, as the web app's panel
/// starts (`PullRequestsPage`), as long as the list keeps its least.
pub fn beside_width(window: f32, wide: f32) -> f32 {
    if wide < SPLIT {
        wide
    } else {
        (window * 0.43).floor().min(wide - LEAST).max(LEAST)
    }
}

/// What is chosen in the list of a page.
pub struct Beside {
    pub key: &'static str,
    /// What its tab says.
    pub title: String,
    /// The key of the button that closes it, and its names in the list's place and beside it.
    pub close: (&'static str, &'static str, &'static str),
    /// Takes it away from beside the list.
    pub on_close: fn(&mut Main),
    pub shown: El,
}

/// How high the row over a pane is.
pub fn bar(main: &Main) -> f32 {
    if main.is_at_top() { 44.0 } else { 36.0 }
}

/// A page with a list under the pane's tabs, and what is chosen in it beside that. The keys are
/// those of the page and of the list's column.
pub fn with_beside(
    app: &App,
    main: &Main,
    dark: bool,
    (window, wide): (f32, f32),
    (key, column, page): (&'static str, &'static str, Page),
    listed: impl Iterator<Item = El>,
    beside: Option<Beside>,
) -> El {
    let look = app.look(dark);
    let narrow = wide < SPLIT;
    let panel = |corners| {
        col()
            .grow(1.0)
            .min_h(0.0)
            .corners(corners)
            .fill(look.panel)
            .clip_rounded(12.0)
    };
    let list = |key: &'static str, shown: Vec<El>| {
        col()
            .key(key)
            .grow(1.0)
            .min_w(0.0)
            .h_full()
            .child(tabs_view::top(app, main, dark))
            .child(
                panel(tabs_view::corners(main))
                    .key("panel")
                    .role("main")
                    .label(page.title())
                    .items_center()
                    .children(shown),
            )
    };
    let drawn = row().key(key).grow(1.0).min_w(0.0).h_full();
    match beside {
        None => drawn.child(list(column, listed.collect())),
        Some(one) if narrow => {
            let (key, back, _) = one.close;
            let on_close = one.on_close;
            let back =
                tool(look, key, &icons::CHEVRON_LEFT, back).on_press(move |app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        on_close(main);
                    }
                });
            let bar = row()
                .h(40.0)
                .px(8.0)
                .gap(6.0)
                .items_center()
                .border_sides([0.0, 0.0, 1.0, 0.0], look.line)
                .child(back)
                .child(panel::tabs(look, main, page, &one.title, None));
            let shown = col().key(one.key).w_full().grow(1.0).min_h(0.0);
            drawn.child(list("page-alone", vec![shown.child(bar).child(one.shown)]))
        }
        // The list has what the other leaves, whatever stands in it.
        Some(one) => (drawn.child(list(column, listed.collect()).flex_basis(0.0))).child(
            col()
                .key(one.key)
                .w(beside_width(window, wide))
                .h_full()
                .pl(8.0)
                .child(
                    row()
                        .h(bar(main))
                        .items_end()
                        .window_drag()
                        .child(panel::tabs(look, main, page, &one.title, Some(one.close))),
                )
                .child(panel([0.0, 12.0, 12.0, 12.0]).child(one.shown)),
        ),
    }
}

/// A page whose feature the server has switched off has no button.
pub fn available(main: &Main, page: Page) -> bool {
    match page {
        Page::Pulls | Page::Issues | Page::Usage | Page::NewTab => true,
        Page::Workflows => main.workflows_on(),
    }
}

/// The pages of this server that can have a button, those that the person has hidden too.
pub(crate) fn entries(main: &Main) -> impl Iterator<Item = Page> {
    let all = ENTRIES.iter().copied();
    all.filter(|&page| available(main, page))
}

/// Whether the foot of the sidebar is only the way back from a page.
pub(crate) fn covered(main: &Main) -> bool {
    // What takes the place of the panes leaves the sidebar as it is, and so does a new tab.
    main.tab_page().is_some()
}

/// The bottom row of the sidebar.
pub fn footer(app: &App, look: &Look, main: &Main) -> El {
    if covered(main) {
        return back(look).children(notices_view::undo(app, look, main));
    }
    let pages = entries(main).filter(|&page| !main.hides_entry(page));
    settings_page::footer(look, main.mcp_failing() > 0)
        .children(pages.map(|page| entry(look, main, page)))
        .children(notices_view::undo(app, look, main))
}

/// What is left in the foot of a sidebar that is so wide, beside its signs. What takes it shares it
/// with the way back from a page, and with an offer to undo.
pub(crate) fn foot_room(app: &App, main: &Main, wide: f32) -> f32 {
    const SIGN: f32 = 32.0;
    const GAP: f32 = 4.0;
    let mut room = wide - 16.0;
    if !app.strained(main).is_empty() {
        room -= SIGN + GAP;
    }
    if covered(main) {
        room /= 2.0;
    } else {
        for _ in ENTRIES.iter().filter(|&&page| available(main, page)) {
            room -= SIGN + GAP;
        }
        // The settings.
        room -= SIGN + GAP;
    }
    if app.newest_undo(main).is_some() {
        room = (room - GAP) / 2.0;
    }
    room
}

fn entry(look: &Look, main: &Main, page: Page) -> El {
    let key = match page {
        Page::Issues => "open-issues",
        Page::Pulls => "open-pulls",
        Page::Workflows => "open-workflows",
        Page::Usage => "open-usage",
        Page::NewTab => "open-new-tab",
    };
    let name = page.title();
    let drawn = IconButton::new(sign(page), name)
        .size(Square::Lg)
        .icon_size(16.0)
        .help(name)
        .build(look.paint())
        .key(key)
        .press_on_return()
        .on_press(move |app: &mut App| {
            let now = app.time();
            app.leave_settings_for();
            if let Some(main) = app.main_mut() {
                match page {
                    Page::Issues | Page::Pulls | Page::Workflows => main.open_page(page),
                    Page::Usage => main.open_usage(now),
                    Page::NewTab => main.new_tab(),
                }
            }
        });
    if page.kind().is_some() {
        drag_view::page(main, page, drawn)
    } else {
        drawn
    }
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
            .on_press(|app: &mut App, tx: &mut Tx| {
                app.leave_settings_for();
                if let Some(main) = app.main_mut() {
                    main.back_from_page();
                    tabs_view::focus(main, tx);
                }
            }),
    )
}
