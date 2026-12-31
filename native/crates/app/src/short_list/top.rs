//! The short list's first row (`SidebarThreadHeader`): "Hide sidebar" beside the window's
//! buttons, then search, the project filter and a new thread. The search is a button until it is
//! used, and then a field over the rest of the row.

use rune::{El, TextStyle, Tx, el, icon, row};
use rune_kit::{Menu, MenuItem, Placement, TextInput};
use talia_native_parts::button::{IconButton, Square, Variant};

use super::values::{AFTER_WAYS, FIELD, FIELD_GAP, FIELD_ICON, FIELD_SIGN, TOOL};
use super::{CORNER, icons};
use crate::app::{App, Main, Screen};
use crate::logo;
use crate::look::Look;
use crate::sidebar::{WINDOW_BUTTONS, brand, hide, new_thread, tool};
use crate::{find_view, keyboard_view};

/// From the last button to the edge.
const END: f32 = 8.0;
/// What the four buttons take of the row, which every list has.
const BUTTONS: f32 = WINDOW_BUTTONS + 4.0 * TOOL + END;
/// The mark beside "Hide sidebar", with the room around it, and how much more the logo takes in its place.
const MARK: f32 = 30.0;
const NAME: f32 = 66.0;
/// Where "Hide sidebar" leaves the field less than this, it takes its place too. The fork's page leaves
/// it as narrow as it comes.
const FIELD_LEAST: f32 = 140.0;
const WORDS: TextStyle = TextStyle::new(14.0, 500.0);

const MENU: &str = "recent-menu";

pub(crate) fn line(app: &App, look: &Look, main: &Main, wide: f32, working: bool) -> El {
    let first = row()
        .key("first-row")
        .h(52.0)
        .pl(WINDOW_BUTTONS)
        .pr(END)
        .items_center()
        .window_drag();
    if app.search_in_line() || !main.thread_query().is_empty() {
        let after_hide = WINDOW_BUTTONS + TOOL + AFTER_WAYS;
        let beside = wide - after_hide - END >= FIELD_LEAST;
        return first
            .children(beside.then(|| hide(look, main)))
            .children(beside.then(|| el().w(AFTER_WAYS)))
            .child(field(app, look, main));
    }
    let room = wide - BUTTONS;
    let mark = (room >= MARK).then(|| {
        let drawing = if room >= MARK + NAME {
            logo::name(look, 32.0)
        } else {
            logo::mark(look, 17.0, working)
        };
        brand(drawing).ml(AFTER_WAYS)
    });
    first
        .child(hide(look, main))
        .child(row().grow(1.0).children(mark))
        .child(tool(
            look,
            "open-search",
            &crate::icons::SEARCH,
            "Search threads",
            |app, tx| app.open_search(tx),
            "Search".to_owned(),
        ))
        .child(find_view::scope_button(app, look, main))
        .child(new_thread(look, main))
}

fn field(app: &App, look: &Look, main: &Main) -> El {
    let mut field = TextInput::new(&main.search)
        .label("Search threads")
        .placeholder("Search")
        .width(None)
        .height(FIELD)
        .text_style(WORDS)
        .leading(
            // The kit has 6 of the gap.
            row()
                .pr(FIELD_GAP - 6.0)
                .child(icon(&crate::icons::SEARCH, FIELD_ICON).color(look.section)),
        )
        .on_change(find_view::changed)
        .on_edit(|app: &mut App| match &mut app.screen {
            Screen::Main(main) => &mut main.search,
            Screen::Pairing(_) => &mut app.nowhere,
        });
    if !main.thread_query().is_empty() {
        let clear = "Clear thread search";
        let clear = in_field(look, find_view::CLEAR, clear, &icons::CLOSE, false);
        field = field.trailing(clear.on_press(|app: &mut App, tx: &mut Tx| {
            app.clear_search(tx);
            // It may have stood here for its words alone, with the keyboard elsewhere.
            app.open_search(tx);
        }));
    } else if !app.searches.words().is_empty() {
        let open = app.searches.menu_is_open();
        let recent = in_field(
            look,
            &format!("{MENU}-trigger"),
            "Recent searches",
            &crate::icons::HISTORY,
            open,
        );
        let recent = recent.expanded(open);
        field = field.trailing(recent.on_press(|app: &mut App| {
            app.show_search_menu(true);
        }));
    }
    let field = field
        .build(&look.kit)
        .key(find_view::FIELD)
        .on_key_preview(keyboard_view::search_key)
        .fill(look.hover)
        .radius(CORNER - super::values::CORNER_LESS);
    row()
        .key("search-line")
        .grow(1.0)
        .min_w(0.0)
        .on_focus_within_change(|app: &mut App, within: bool, _: &mut Tx| {
            app.search_line_focus(within);
        })
        .child(field)
}

fn in_field(look: &Look, key: &str, words: &str, sign: &'static rune::Icon, on: bool) -> El {
    IconButton::new(sign, words)
        .size(Square::Micro)
        .variant(Variant::GhostMuted)
        .icon_size(FIELD_SIGN)
        .help(words)
        .on(on)
        .build(look.paint())
        .key(key.to_owned())
        .press_on_return()
        .preserve_focus_on_press(true)
}

/// The last searches, under the clock in the field.
pub(crate) fn menu(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    let words = app.searches.words();
    let shown = app.searches.menu_is_open()
        && !words.is_empty()
        && !main.sidebar_hidden
        && main.thread_query().is_empty();
    if !shown {
        return;
    }
    let mut menu = Menu::new(MENU)
        .label("Recent searches")
        .placement(Placement::BottomEnd)
        .open(true)
        .focus_return(find_view::FIELD)
        .on_close(|app: &mut App| app.show_search_menu(false));
    for (at, words) in words.iter().enumerate() {
        let again = words.clone();
        let item = MenuItem::new(words.clone()).key(format!("{MENU}-{at}"));
        menu = menu.item(item.on_select_tx(move |app: &mut App, tx: &mut Tx| {
            app.show_search_menu(false);
            app.search_again(&again, tx);
            tx.focus_when_shown(find_view::FIELD, false);
        }));
    }
    let forget = MenuItem::new("Clear search history").key(format!("{MENU}-clear"));
    menu.separator()
        .item(forget.on_select_tx(|app: &mut App, tx: &mut Tx| {
            app.show_search_menu(false);
            app.forget_searches();
            if let Some(main) = app.main_mut() {
                main.end_search();
            }
            tx.focus_when_shown(find_view::FIELD, false);
        }))
        .build_overlay(&app.look(dark).kit, layer);
}
