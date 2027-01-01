//! The list of threads as the web app draws it: a search field, a card for each thread that needs
//! the user or rests, and under them the shelves "Working" and "Settled". The web app's folder and
//! new-thread buttons and its row of pages at the bottom are not here: this app has not got those.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;

use rune::tok::TextStyle;
use rune::{
    Drag, El, GrowthSpec, Icon, Key, KeyEvent, PayloadHover, Phase, PointerEvent, PointerPress,
    ScrollSpec, TextEdit, Tx, col, el, icon, memo, row, text,
};
use rune_kit::TextInput;
use serde_json::Value;
use talia_native_client::glance::{self, Mark, Shown};
use talia_native_client::row_layout::{Item, Layout};
use talia_native_client::settings::Machine;
use talia_native_client::shell::short_drag::Verb;
use talia_native_client::shell::{Section, ThreadRow, ThreadState};
use talia_native_client::thread_groups::Part;
use talia_native_client::thread_groups::drag::Marker;
use talia_native_client::threads::actions::RowAction;
use talia_native_client::threads::snooze::wake_label;
use talia_native_client::tidy;
use talia_native_client::time::{Millis, age, working};
use talia_native_parts::button::{Button, IconButton, Square, Variant};
use talia_native_parts::fold;
use talia_native_parts::list::{self, Moves, Pointed, Rows};
use talia_native_parts::values::{USUAL, even};

use crate::agent_sign;
use crate::app::drag::DISTANCE;
use crate::app::folders as app_folders;
use crate::app::glance::Marks;
use crate::app::glance::card::Part as CardPart;
use crate::app::list_motion;
use crate::app::news::Place;
use crate::app::one_list::{Listed, RowHints};
use crate::app::short_list as short_rules;
use crate::app::thread_groups::Entry;
use crate::app::tidy as app_tidy;
use crate::app::{App, Main, Screen};
use crate::broadcast_view;
use crate::composer;
use crate::drafts_view;
use crate::environments;
use crate::find_view;
use crate::folders_view;
use crate::glance_card_view;
use crate::glance_view;
use crate::group_icon_view;
use crate::icons;
use crate::keyboard_view;
use crate::logo;
use crate::look::{BODY, Look, SMALL, TINY, TINY_MEDIUM, TITLE};
use crate::pages_view;
use crate::palette_view::{keycap, keys_of};
use crate::project_setup_view::icon;
use crate::prose::Prose as _;
use crate::row_layout_view::{self, Pieces};
use crate::short_list;
use crate::sight;
use crate::thread_groups_view;
use crate::tidy_view;
use crate::title_light;
use crate::updates_view;
use crate::{low_limits_view, pressure_view, release_view};

/// The key of the field that renames a thread.
/// The head of the list, to go back to.
pub(crate) const LIST_TOP: &str = "thread-list-top";
pub const RENAME: &str = "rename";
/// What is left of a hidden sidebar: room for the window's buttons, and the one that brings it back.
pub const RAIL: f32 = 80.0;
/// What is left of it in a narrow window: the same margin as at the right of the panes.
pub(crate) const LOW_EDGE: f32 = 8.0;
/// The button there, and how high the row of tabs is that it stands in.
const LOW_TOOL: f32 = 28.0;
const LOW_BAR: f32 = 44.0;
pub(crate) const CARD: f32 = 78.0;
/// A card and the space around it.
pub(crate) const PITCH: f32 = 83.0;
/// The part of that space above the card.
pub(crate) const CARD_TOP: f32 = 4.0;
/// Beside the cards.
const INSET: f32 = 8.0;
/// A settled thread is one line.
const SLIM: f32 = 36.0;
const SLIM_PITCH: f32 = 40.0;

type Threads = Arc<[Listed]>;
/// The lines of a block that has group headings.
type Lines = Option<Arc<[Entry]>>;

/// The list is hidden and the window too narrow to leave it a column: the button that brings it back
/// stands in the row of tabs, as in the web app.
pub(crate) fn is_low(main: &Main, window: f32) -> bool {
    main.sidebar_hidden && window < tidy::GIVES_WAY_UNDER
}

/// Where that button begins, after the window's own.
fn low_start(main: &Main) -> f32 {
    if main.window_controls_hidden() {
        LOW_EDGE
    } else {
        WINDOW_BUTTONS
    }
}

/// How far that button and what is before it reach from the window's left edge.
pub(crate) fn low_end(main: &Main) -> f32 {
    low_start(main) + LOW_TOOL + LOW_EDGE
}

/// What it takes of the width of a window this wide.
#[must_use]
pub fn width(main: &Main, window: f32) -> f32 {
    if is_low(main, window) {
        LOW_EDGE
    } else if main.sidebar_hidden {
        RAIL
    } else {
        tidy::list_width(main.list_wanted(), window)
    }
}

pub fn view(app: &App, main: &Main, dark: bool, window: f32) -> El {
    let look = app.look(dark);
    if is_low(main, window) {
        app.rows.away();
        app.low_limit_room.away();
        // Its button is drawn over the panes: [`low`].
        return col().key("sidebar-edge").w(LOW_EDGE).h_full().window_drag();
    }
    if main.sidebar_hidden {
        app.rows.away();
        app.low_limit_room.away();
        return rail(main, look);
    }
    let all = app.one_list(main);
    let these = |keep: &dyn Fn(&ThreadRow) -> bool| -> Threads {
        all.iter().filter(|it| keep(&it.row)).cloned().collect()
    };
    let searching = !main.thread_query().is_empty();
    let wide = width(main, window);
    // The short list draws its own rows, and has the search in its first one.
    let short_on = short_rules::on(main);
    let recent = app.recent_searches().filter(|_| !short_on);
    // The threads make room for what was found, and for the searches of before.
    let listing = !searching && recent.is_none();
    let shelved = app_tidy::working_shelf(main);
    let listed: Threads = app_tidy::top_rows(&all, shelved).into();
    let folders = app_folders::on(main);
    let hints = app.row_hints();
    // What is written and not sent stands above the threads.
    let drafts: drafts_view::Drafts = app.every_draft(main).into();
    // What gives way to the row on the pointer moves.
    let dragging = if short_on {
        app.drags_in_short()
    } else {
        app.drags_in_cards()
    };
    // How the rows get to where they are now, if any of them has to.
    let may = !searching && {
        let order = app_tidy::placed(app);
        let shape = app_tidy::shape(app, main, &all);
        if !short_on {
            let headings = app_tidy::headings(main, &all, &order);
            main.headings_seen(headings, app.time());
        }
        main.list_seen(order, shape, app.time())
            && (list_motion::may_move(app) || dragging && list_motion::may_glide(app))
    };
    // Nothing runs, waits or is listed, and a settled thread says it only under a filter.
    let none = main.view.shell.loaded
        && drafts.is_empty()
        && all.iter().all(|it| it.row.section == Section::Settled)
        && (all.is_empty() || app.narrowed(main));
    let short =
        (listing && !none && short_on).then(|| short_list::view(app, main, &hints, may, dark));
    // Whether the cards are drawn.
    let cards_listed = listing && short.is_none();
    if !listing {
        app.rows.away();
    }
    let top = if searching {
        Top::Other(find_view::results(app, main, dark).key("found"))
    } else if let Some(words) = recent {
        Top::Other(find_view::recents(app, words, dark))
    } else {
        let tree = folders.then(|| app.folder_tree(main, &all));
        match tree {
            // A folder that is kept without threads is something to see.
            Some(tree) if !(none && tree.folders.is_empty()) => {
                let (rows, lines) = folders_view::lines(app, main, &all, tree);
                Top::Rows(cards(app, rows, Some(lines), 0, 0, &hints, dark))
            }
            _ if none => Top::Other(find_view::no_threads(app, look, main)),
            _ => {
                let lines = app.group_lines(main, &listed, Section::Active);
                Top::Rows(cards(app, listed, lines, 0, 0, &hints, dark))
            }
        }
    };
    let places = if listing {
        app.drop_places(main)
    } else {
        Vec::new()
    };
    let empty = |marker: Marker| {
        { places.contains(&marker) }.then(|| empty_place(look, marker, app.goes_to(marker)))
    };
    // After the last card, and scrolled with it. In a short list they stand at the foot.
    let mut foot = Vec::new();
    for section in [Section::Working, Section::Snoozed, Section::Settled] {
        if !cards_listed || section == Section::Working && !shelved {
            continue;
        }
        let threads = these(&|row| row.section == section);
        // The shelf stays while its last thread is on the pointer, which may bring it back.
        let kept = match section {
            Section::Settled => places.contains(&Marker::SettledHeader),
            _ => threads.is_empty() && app.is_from(main, section),
        };
        foot.extend(shelf(app, main, section, threads, kept, &hints, dark));
    }
    let above = match &top {
        Top::Rows(part) => std::slice::from_ref(part),
        Top::Other(_) => &[],
    };
    // What is written and not sent stands above the threads.
    let written = cards_listed.then(|| drafts_view::rows(&drafts, &hints, dark));
    let drafted = written.iter().map(Stretch::len).sum();
    let first = drafted + above.iter().map(Stretch::len).sum::<usize>();
    let moves = cards_listed && {
        let carried = app.dragged_lines();
        let lines = { written.iter().chain(above).chain(&foot) }.flat_map(Stretch::lines);
        let lines = lines.map(|(name, line)| line.carried(carried.contains(name)));
        // What the person folds or puts away is under their eyes.
        let how = match (may, app.news.places.asked(&Place::Threads)) {
            (false, _) => Moves::Lands,
            _ if dragging => Moves::GivesWay,
            (true, true) => Moves::Near,
            (true, false) => Moves::Far,
        };
        app.rows.place(lines, how)
    };
    // What moves does so whoever caused it; another list lands where it belongs.
    let moved = |part: El| {
        if moves {
            part.animated_changes()
        } else {
            part.instant_changes()
        }
    };
    let list = match top {
        Top::Rows(part) => {
            let list = rows("threads", &app.rows.from(drafted), vec![part]);
            // The rows that the one on the pointer comes past do not light up under it, nor show
            // their buttons. The viewport takes what is let go.
            if app.drags_in_cards() {
                list.inert()
            } else {
                list
            }
        }
        Top::Other(what) => what,
    };
    // It stays without drafts, so that the last one is seen leaving.
    let written = written.map(|part| {
        let some = part.len() > 0;
        let list = rows("drafts", &app.rows, vec![part]);
        if some { list.label("Drafts") } else { list }
    });
    let shelves = (!foot.is_empty()).then(|| {
        let room = app.rows.room().key("above-shelves");
        [room, rows("shelves", &app.rows.from(first), foot)]
    });
    let (first, second) = if short_on {
        let working = agents_work(&all);
        (short_list::top::line(app, look, main, wide, working), None)
    } else {
        // The place to pin lies over the search field: nothing under the pointer moves.
        let search =
            col()
                .child(search(app, look, main))
                .children(empty(Marker::PinnedHeader).map(|place| {
                    let over = col().absolute(8.0, 0.0).w(wide - 16.0);
                    over.fill(look.raised).radius(8.0).child(place)
                }));
        (header(look, main), Some(search))
    };
    col()
        .key("sidebar")
        .on_key(crate::left::into_card)
        .w(wide)
        .h_full()
        .role("navigation")
        .label("Threads")
        .child(first)
        .children(second)
        .child(short.unwrap_or_else(|| {
            let viewport = moved(col().key("thread-list"));
            let viewport = app.rows.viewport(viewport, [INSET, 0.0]);
            app.low_limit_room
                .hears_scrolling(viewport)
                .on_payload_hover(|app: &mut App, hover: &PayloadHover, tx: &mut Tx| {
                    app.carry_over(hover.point().is_some(), tx);
                    app.aim_in_cards();
                })
                .on_payload_drop_as(
                    |app: &mut App, _: &ThreadDrag, at: PointerEvent, _: &mut Tx| {
                        app.drop_in_cards([at.window_x, at.window_y]);
                    },
                )
                .mt(6.0)
                .grow(1.0)
                .min_h(0.0)
                .px(INSET)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .scroll_drag_auto_scroll(short_list::edges())
                .child(el().key(LIST_TOP).h(0.0))
                .children(written)
                .child(list)
                .children(empty(Marker::ActivePlaceholder).filter(|_| app.lacks_active(main)))
                .children(shelves.into_iter().flatten())
        }))
        .children(updates_view::sidebar(look, main))
        .children(low_limits_view::view(app, look, main, wide))
        .children(environments::lost(app, look))
        .child(
            pages_view::footer(app, look, main)
                .key("footer")
                .children(pressure_view::foot(
                    app,
                    main,
                    look,
                    release_view::sign(app, main, look),
                )),
        )
        .on_drop_files(tidy_view::dropped)
        .on_drop_hover(tidy_view::held_over)
        .children(tidy_view::drop_cover(look, main, wide))
        .child(tidy_view::handle(look, main, wide, window))
}

/// A row of the list says "Working".
fn agents_work(all: &[Listed]) -> bool {
    let works = |row: &ThreadRow| {
        matches!(
            row.shown_state(),
            ThreadState::Working | ThreadState::Starting
        )
    };
    all.iter().any(|one| works(&one.row))
}

/// The logo, or the mark where there is no room for it.
pub(crate) fn brand(drawing: El) -> El {
    logo::named(row().key("brand").items_center().child(drawing))
}

/// The room the window's buttons have at the left of the first row (macOS).
pub(crate) const WINDOW_BUTTONS: f32 = 80.0;

/// The row with the window's buttons on the left (macOS). The narrowest list has room for the logo.
fn header(look: &Look, main: &Main) -> El {
    row()
        .h(52.0)
        .pl(WINDOW_BUTTONS)
        .pr(12.0)
        .gap(4.0)
        .items_center()
        .window_drag()
        .child(hide(look, main))
        .child(brand(logo::name(look, 32.0)))
}

pub(crate) fn hide(look: &Look, main: &Main) -> El {
    tool(
        look,
        "hide-sidebar",
        &icons::SIDEBAR,
        "Hide sidebar",
        |app, tx| {
            if let Some(main) = app.main_mut() {
                main.sidebar_hidden = true;
                main.move_panels(tx);
            }
            stays_on(tx, "show-sidebar");
        },
        hint(main, "Toggle main sidebar", "sidebar.toggle"),
    )
}

fn rail(main: &Main, look: &Look) -> El {
    col()
        .key("sidebar")
        .on_key(crate::left::into_card)
        .w(RAIL)
        .h_full()
        // Without the window's buttons there is nothing to stand below.
        .pt(if main.window_controls_hidden() {
            12.0
        } else {
            40.0
        })
        .items_center()
        .window_drag()
        .child(show(main, look))
}

/// The same in a narrow window, over the start of the first row of tabs, which leaves it the room
/// (`Main::under_rail`). The window draws it over the panes, or they would take its presses.
pub(crate) fn low(main: &Main, look: &Look) -> El {
    row()
        .key("sidebar")
        .on_key(crate::left::into_card)
        .absolute(0.0, 0.0)
        .size(low_end(main), LOW_BAR)
        .pl(low_start(main))
        // In one line with the tabs and the buttons of the other corner.
        .pt(8.0)
        .items_center()
        .window_drag()
        .child(show(main, look))
}

fn show(main: &Main, look: &Look) -> El {
    tool(
        look,
        "show-sidebar",
        &icons::SIDEBAR,
        "Show sidebar",
        |app, tx| {
            if let Some(main) = app.main_mut() {
                main.sidebar_hidden = false;
                main.move_panels(tx);
            }
            stays_on(tx, "hide-sidebar");
        },
        hint(main, "Toggle main sidebar", "sidebar.toggle"),
    )
}

/// After a press of the keyboard it goes on from the button that stands in this one's place.
fn stays_on(tx: &mut Tx, key: &str) {
    if tx.press_point().is_none() {
        tx.focus_when_shown(key, true);
    }
}

/// What the pointer is told of a button that is only its icon: `words`, and the keys that do the
/// same, if there are any.
fn hint(main: &Main, words: &str, command: &str) -> String {
    match keys_of(main, command) {
        Some(keys) => format!("{words} ({keys})"),
        None => words.to_owned(),
    }
}

/// A button that is only its icon, with the [`hint`] the pointer is told of it.
pub(crate) fn tool(
    look: &Look,
    key: &str,
    sign: &'static Icon,
    name: &str,
    press: fn(&mut App, &mut Tx),
    help: String,
) -> El {
    IconButton::new(sign, name)
        .variant(Variant::GhostMuted)
        .help(help)
        .build(look.paint())
        .key(key)
        .press_on_return()
        .keyboard_focus_only()
        .on_press(press)
}

fn search(app: &App, look: &Look, main: &Main) -> El {
    let mut field = TextInput::new(&main.search)
        .label("Search threads")
        .placeholder("Search")
        .width(None)
        .height(28.0)
        .text_style(SMALL)
        .leading_icon(&icons::SEARCH)
        .leading_icon_size(14.0)
        .on_change(find_view::changed)
        .on_edit(|app: &mut App| match &mut app.screen {
            Screen::Main(main) => &mut main.search,
            Screen::Pairing(_) => &mut app.nowhere,
        });
    if !main.thread_query().is_empty() {
        // The kit's own cross is no stop of Tab: this one is, as the web app's button is.
        field = field.trailing(
            IconButton::new(&icons::CLOSE, "Clear thread search")
                .size(Square::Micro)
                .variant(Variant::GhostMuted)
                .icon_size(12.0)
                .build(look.paint())
                .key(find_view::CLEAR)
                .press_on_return()
                .preserve_focus_on_press(true)
                .on_press(|app: &mut App, tx: &mut Tx| app.clear_search(tx)),
        );
    }
    let field = field
        .build(&look.kit)
        .key(find_view::FIELD)
        .on_key_preview(keyboard_view::search_key)
        .fill(look.panel)
        .radius(8.0);
    row()
        .key("search-row")
        // The buttons beside the field keep the recent searches in sight, as the field does.
        .on_focus_within_change(|app: &mut App, within: bool, _: &mut Tx| {
            app.search_field_focus(within);
        })
        .px(8.0)
        .pt(4.0)
        .gap(4.0)
        .items_center()
        .child(col().grow(1.0).min_w(0.0).child(field))
        .child(find_view::scope_button(app, look, main))
        .child(new_thread(look, main))
}

pub(crate) fn new_thread(look: &Look, main: &Main) -> El {
    let new_thread_keys = match keys_of(main, "chat.new") {
        Some(_) => "chat.new",
        None => "chat.newLocal",
    };
    tool(
        look,
        "new-thread",
        &icons::SQUARE_PEN,
        "New thread",
        |app, tx| app.new_thread_asked(tx.mods().shift, tx),
        hint(main, "New thread", new_thread_keys),
    )
}

/// What stands above the shelves.
enum Top {
    Rows(Stretch),
    /// What was found, or why there is nothing.
    Other(El),
}

/// Draws one of them, by its place among them.
pub(crate) type Draw = Box<dyn Fn(&App, usize) -> El>;

/// Some rows of the list that are drawn in one way.
pub(crate) struct Stretch {
    pub(crate) names: Vec<String>,
    pub(crate) heights: Vec<f32>,
    /// Between two of these a row does not slide ([`Line::block`]).
    ///
    /// [`Line::block`]: list::Line::block
    pub(crate) block: u8,
    /// A shelf's heading, which is no row of a list.
    pub(crate) heading: bool,
    pub(crate) draw: Draw,
}

impl Stretch {
    fn len(&self) -> usize {
        self.names.len()
    }

    fn lines(&self) -> impl Iterator<Item = (&String, list::Line<'_>)> {
        { self.names.iter().zip(&self.heights) }.map(|(name, height)| {
            let line = list::Line::new(name, *height).block(self.block);
            // A heading and a row above push low rows by less than two cards.
            (name, line.reach(PITCH))
        })
    }
}

/// An element of the window with all rows of these parts under each other; `placed` has its place
/// in the list already.
fn rows(key: &'static str, placed: &Rows, parts: Vec<Stretch>) -> El {
    let heights: Vec<f32> = { parts.iter() }
        .flat_map(|part| part.heights.iter().copied())
        .collect();
    let len = heights.len();
    // Shelves that are all closed have headings alone: a reader is told of no empty list.
    let list = { parts.iter() }.any(|part| !part.heading && part.len() > 0);
    let (keyed, drawn) = (placed.clone(), placed.clone());
    let build = move |app: &App, index: usize| {
        let mut at = index;
        for part in &parts {
            if at < part.len() {
                return sight::row(app, key, index, || {
                    let line = drawn.row(index, (part.draw)(app, at));
                    passed(app, &drawn.of(index), line)
                });
            }
            at -= part.len();
        }
        el()
    };
    let all = col().key(key);
    let all = if list { all.role("list") } else { all };
    let all = all
        .growth(GrowthSpec::default())
        // As in a browser: a list that stands at its top shows what arrives above its first row.
        .scroll_anchor_off_top()
        .virtual_rows(
            len,
            PITCH,
            move |_: &App, index| keyed.key(index).into(),
            broadcast_view::rows(build),
        )
        .virtual_row_estimates(move |_: &App, index| heights.get(index).copied());
    sight::watched(key, placed.within(len, all))
}

/// `hidden`: how many the list leaves out, which a last row offers to show.
fn cards(
    app: &App,
    threads: Threads,
    lines: Lines,
    hidden: usize,
    block: u8,
    hints: &RowHints,
    dark: bool,
) -> Stretch {
    let hints = hints.clone();
    // The shelves of those that rest have a line for each.
    let one_line = threads
        .iter()
        .all(|it| matches!(it.row.section, Section::Snoozed | Section::Settled));
    let pitch = if one_line { SLIM_PITCH } else { PITCH };
    // The icon of each grouped row's group, by the row's place, for the colour behind it.
    let behind: HashMap<usize, Value> = { lines.iter() }
        .flat_map(|lines| lines.iter())
        .filter_map(|line| match line {
            Entry::Head(head) => head.group.icon.as_ref().map(|icon| (head, icon)),
            Entry::Row(_) | Entry::Folder(_) | Entry::Folded(_) | Entry::More(_) => None,
        })
        .flat_map(|(head, icon)| head.rows.iter().map(|&at| (at, icon.clone())))
        .collect();
    let count = lines.as_ref().map_or(threads.len(), |lines| lines.len());
    let mut heights = heights(app, &threads, lines.as_ref(), pitch, one_line);
    let mut names: Vec<String> = (0..count)
        .map(|index| row_name(&threads, lines.as_ref(), index).into_owned())
        .collect();
    if hidden > 0 {
        names.push("settled-more".to_owned());
        heights.push(SLIM_PITCH);
    }
    let line_of = move |app: &App, index: usize| {
        let entry = lines.as_ref().map(|lines| lines.get(index));
        // Under headings, where a group's thread has a short row.
        let headed = entry.is_some();
        let folded = matches!(entry, Some(Some(Entry::Folded(_))));
        let index = match entry {
            Some(Some(Entry::Head(head))) => {
                return thread_groups_view::heading(app, head, &threads, dark);
            }
            Some(Some(Entry::Folder(folder))) => {
                return folders_view::heading(app, folder, dark);
            }
            Some(Some(Entry::More(folder))) => {
                return folders_view::more(app.look(dark), folder);
            }
            Some(Some(Entry::Row(at) | Entry::Folded(at))) => *at,
            // The last row, which shows more.
            Some(None) => usize::MAX,
            None => index,
        };
        let Some(it) = threads.get(index) else {
            let more = tidy_view::show_more(app.look(dark), hidden);
            return more.unwrap_or_else(el);
        };
        let Some(main) = app.server_screen(&it.server) else {
            return el();
        };
        let (thread, server) = (&it.row, &it.server);
        let look = app.look(dark);
        let chosen = !it.there && main.thread_id() == Some(&thread.id);
        let mut shown = glance::shown(thread, main.link());
        shown.recedes &= !main.is_picked(server, &thread.id);
        // How long the word of the row has been so.
        let counted = shown.since.map(|since| working(app.now - since));
        let when = if main.is_deleting(&thread.id) {
            DELETING.to_owned()
        } else {
            when(thread, app.now)
        };
        let snoozable = thread.can_snooze(app.now);
        let marks = main.row_marks(thread);
        app.sees_issues_of(main, thread);
        let layout = app.main().map(Main::row_layout).unwrap_or_default();
        // While the times are open from the row's clock, its buttons stay.
        let held = { main.row_menu() }
            .is_some_and(|(row, _, menu)| menu.only_times && row.id == thread.id);
        let draft = main.unsent_mark(&thread.id, !it.there);
        let settled = thread.section == Section::Settled;
        // The place in the list of one that is on the pointer.
        let lifted = app.dragged(it);
        // With its whole group: the line beside the rows is on the pointer too.
        let (lifted, taken) = if app.drags_group() {
            (None, lifted)
        } else {
            (lifted, None)
        };
        // While rows are pulled over no keys are shown: they would take the button's place.
        let hint = hints.of(server, &thread.id).filter(|_| !app.is_sweeping());
        let swept = app.swept(server, &thread.id);
        let tinted = (app.main()).is_some_and(|main| main.device().on("sidebarThreadGroupTint"));
        let lit = title_light::runs(thread, app.now);
        let starting = main.starting_row(&thread.id).is_some();
        let two = folded && (app.main()).is_some_and(app_folders::multiline);
        let version = (
            (
                &thread.title,
                &thread.project,
                (
                    &thread.provider,
                    agent_sign::row_version(look, main, thread),
                ),
                &when,
                &counted,
                (&main.environment, main.drawn_config().machine()),
                (&marks, thread.glance.subagents, &hint),
                icon::version(main, &thread.project_id),
            ),
            (
                (shown.mark.map(|mark| mark as u8), shown.recedes),
                thread.section as u8,
                (thread.pinned, thread.pending),
                (thread.settled, lit, snoozable, held, glance::woke(thread)),
                it.server.as_ref(),
                (one_line, draft, starting),
                (
                    main.is_picked(&it.server, &thread.id),
                    main.files_over_row() == Some(&thread.id),
                    swept.map(|verb| verb as u8),
                ),
                chosen,
                dark,
            ),
            (lifted.or(taken).map(|seen| seen > 0.0), taken.is_some()),
            (
                it.group.is_some(),
                behind.get(&index).map(Value::to_string),
                tinted,
                &layout,
            ),
            (folded, two, headed),
        );
        let member = it.group.is_some();
        // A card that is dragged away goes without its group's colour.
        let tint = {
            behind
                .get(&index)
                .filter(|_| tinted && lifted.or(taken).is_none())
        }
        .and_then(|icon| group_icon_view::tint(look, icon));
        // A title that is being written is drawn anew with each letter.
        let renaming = { main.renaming() }.filter(|rename| rename.thread == thread.id);
        let title = match renaming {
            Some(rename) => title_field(look, server, &rename.text),
            None => el(),
        };
        let place = |title: Option<El>| {
            let sign = icon::of(look, main, &thread.project_id, 16.0);
            let marked = |row| tidy_view::marked(look, row, main, (server, &thread.id), swept);
            if folded {
                let row = Row {
                    thread,
                    server,
                    shown,
                    chosen,
                    hint: hint.as_deref(),
                    draft,
                    swept,
                    lit,
                    starting,
                };
                let line = folders_view::Folded {
                    layout: &layout,
                    icon: None,
                    when: &when,
                    marks: &marks,
                    now: app.now,
                    title,
                    snoozable,
                    held,
                    carried: false,
                    second: two.then(|| {
                        folder_lines(look, &layout, main, (server, thread), &marks, false)
                    }),
                };
                let body = marked(folders_view::thread(look, row, line));
                let height = if two {
                    folders_view::TWO
                } else {
                    folders_view::ROW
                };
                col().h(height).pb(1.0).child(body)
            } else if member && headed {
                let row = Row {
                    thread,
                    server,
                    shown,
                    chosen,
                    hint: hint.as_deref(),
                    draft,
                    swept,
                    lit,
                    starting,
                };
                let short = folders_view::Folded {
                    layout: &layout,
                    icon: Some(sign),
                    when: &when,
                    marks: &marks,
                    now: app.now,
                    title,
                    snoozable,
                    held,
                    carried: false,
                    second: Some(folder_lines(
                        look,
                        &layout,
                        main,
                        (server, thread),
                        &marks,
                        true,
                    )),
                };
                let body = marked(folders_view::thread(look, row, short));
                let body = faint(body, lifted);
                let height = folders_view::OUTLINE;
                let place = col().h(height).pb(1.0).child(body);
                let place = thread_groups_view::member(look, place, member, tint);
                let place = faint(place, taken);
                if settled {
                    takes_place(place, Marker::SettledHeader)
                } else {
                    place
                }
            } else if one_line {
                let row = Row {
                    thread,
                    server,
                    shown,
                    chosen,
                    hint: hint.as_deref(),
                    draft,
                    swept,
                    lit,
                    starting,
                };
                let slim = slim(look, sign, row, &when, &marks, title, &layout);
                let slim = marked(slim);
                let slim = faint(slim, lifted);
                let line = col().h(SLIM_PITCH).py(2.0).child(slim);
                let line = thread_groups_view::member(look, line, member, tint);
                if settled {
                    takes_place(line, Marker::SettledHeader)
                } else {
                    line
                }
            } else {
                let row = Row {
                    thread,
                    server,
                    shown,
                    chosen,
                    hint: hint.as_deref(),
                    draft,
                    swept,
                    lit,
                    starting,
                };
                let card = card(
                    look,
                    (&main.environment, main.drawn_config().machine()),
                    (sign, agent_sign::row_signs(look, main, thread)),
                    row,
                    &when,
                    &marks,
                    app.now,
                    title,
                    &layout,
                    Buttons {
                        snoozable,
                        held,
                        carried: false,
                    },
                );
                let card = marked(card);
                let place = col()
                    .pb(PITCH - CARD - CARD_TOP)
                    .pt(CARD_TOP)
                    .child(faint(card, lifted));
                faint(thread_groups_view::member(look, place, member, tint), taken)
            }
        };
        match renaming {
            // By the name it has as a memo, or all in it would be new when the field comes and goes.
            Some(_) => place(Some(title)).key(it.key.clone()),
            None => memo(
                &it.key,
                (
                    version,
                    broadcast_view::on(app),
                    look.stamp,
                    (look.away.get(), look.still.get()),
                ),
                || broadcast_view::shown(app, place(None)),
            ),
        }
    };
    Stretch {
        names,
        heights,
        block,
        heading: false,
        draw: Box::new(line_of),
    }
}

/// What a row of the list is known by.
fn row_name<'a>(threads: &'a [Listed], lines: Option<&Arc<[Entry]>>, index: usize) -> Cow<'a, str> {
    let at = match lines.map(|lines| lines.get(index)) {
        Some(Some(Entry::Head(head))) => {
            return thread_groups_view::key(head.part, &head.group.id).into();
        }
        Some(Some(Entry::Folder(folder))) => return format!("folder:{}", folder.key).into(),
        Some(Some(Entry::More(folder))) => return format!("more:{}", folder.key).into(),
        Some(Some(Entry::Row(at) | Entry::Folded(at))) => *at,
        Some(None) => usize::MAX,
        None => index,
    };
    { threads.get(at) }.map_or(Cow::Borrowed(""), |it| Cow::Borrowed(it.key.as_str()))
}

/// How tall each row of the list is.
fn heights(
    app: &App,
    threads: &[Listed],
    lines: Option<&Arc<[Entry]>>,
    pitch: f32,
    one_line: bool,
) -> Vec<f32> {
    let own = app.own_row_layout();
    let card = |at: usize| {
        let it = threads.get(at).filter(|_| !one_line);
        it.map_or(pitch, |it| {
            app.card_pitch(own.as_ref(), &it.server, &it.row)
        })
    };
    let Some(lines) = lines else {
        return (0..threads.len()).map(card).collect();
    };
    let two = app.main().is_some_and(app_folders::multiline);
    { lines.iter() }
        .map(|line| match line {
            Entry::Head(_) => thread_groups_view::HEADING,
            Entry::Row(at) if threads.get(*at).is_some_and(|it| it.group.is_some()) => {
                folders_view::OUTLINE
            }
            Entry::Row(at) => card(*at),
            other => folders_view::height(other, two).unwrap_or(pitch),
        })
        .collect()
}

/// A line of the list while rows are pulled over ([`crate::app::sweep`]).
pub(crate) fn passed(app: &App, key: &str, line: El) -> El {
    if app.passes_over(key) {
        line.inert()
    } else {
        line
    }
}

/// A row in its place in the list, which is on the pointer.
pub(crate) fn faint(row: El, lifted: Option<f32>) -> El {
    match lifted {
        Some(seen) => row.opacity(seen),
        None => row,
    }
}

/// A place with no thread of its own where what is dragged can be let go.
pub(crate) fn takes_place(place: El, marker: Marker) -> El {
    place
        .on_payload_hover(move |app: &mut App, hover: &PayloadHover, tx: &mut Tx| {
            let over = hover.point().is_some();
            app.carry_over(over, tx);
            app.aim_at_place(over.then_some(marker));
        })
        .on_payload_drop_as(
            move |app: &mut App, _: &ThreadDrag, at: PointerEvent, _: &mut Tx| {
                app.drop_at_place(marker, [at.window_x, at.window_y]);
            },
        )
}

/// How tall [`empty_place`] is.
pub(crate) const EMPTY_PLACE: f32 = SLIM_PITCH;

/// The room the list makes for a row in a block that has none.
fn empty_place(look: &Look, marker: Marker, aimed: bool) -> El {
    let words = if marker == Marker::PinnedHeader {
        "Drop to pin"
    } else {
        "Drop here"
    };
    let ink = if aimed { look.text } else { look.muted };
    let place = row()
        .key(words)
        .h(EMPTY_PLACE)
        .items_center()
        .justify_center()
        .radius(8.0)
        .role("listitem")
        .label(words)
        .child(text(words).font(TINY_MEDIUM).color(ink));
    let place = if aimed { place.fill(look.hover) } else { place };
    // The list itself takes what goes among its rows.
    if marker == Marker::PinnedHeader {
        takes_place(place, marker)
    } else {
        place
    }
}

/// What a row says while its thread is being deleted.
pub(crate) const DELETING: &str = "Deleting…";

/// How long a snoozed thread sleeps, or how old the newest thing of a row is, which stands in the
/// corner where no word does.
pub(crate) fn when(thread: &ThreadRow, now: Millis) -> String {
    match &thread.snooze {
        Some(snooze) => wake_label(snooze.until, now),
        None => age(thread.at, now),
    }
}

/// The heading of a section with the number of its threads, and them when it is open. It is open as
/// the user left it; a closed one shows the open thread alone.
fn shelf(
    app: &App,
    main: &Main,
    section: Section,
    threads: Threads,
    // Whether the shelf shows with none.
    kept: bool,
    hints: &RowHints,
    dark: bool,
) -> Vec<Stretch> {
    if threads.is_empty() && !kept {
        return Vec::new();
    }
    // What starts or finishes fades (`crossesWorking`).
    let (name, block) = match section {
        Section::Working => ("Working", 1),
        Section::Snoozed => ("Snoozed", 2),
        _ => ("Settled", 2),
    };
    let count = threads.len();
    let (open, threads) = app_tidy::shelf(main, section, threads.to_vec());
    // A closed one says with its number how many there are.
    let hidden = if open { count - threads.len() } else { 0 };
    let threads: Threads = threads.into();
    let lines = { open.then(|| app.group_lines(main, &threads, section)) }.flatten();
    let heading = Stretch {
        // The heading itself goes by the section's name.
        names: vec![format!("{name}-line")],
        heights: vec![SHELF_HEAD],
        block,
        heading: true,
        draw: Box::new(move |app, _| {
            let heading = shelf_heading(app.look(dark), section, name, count, open);
            // Where a row is dragged to settle it.
            if section != Section::Settled {
                return heading;
            }
            let heading = if app.goes_to(Marker::SettledHeader) {
                heading.fill(app.look(dark).hover)
            } else {
                heading
            };
            takes_place(heading, Marker::SettledHeader)
        }),
    };
    // A closed one shows the open thread, as the web app does.
    if threads.is_empty() {
        vec![heading]
    } else {
        let rows = cards(app, threads, lines, hidden, block, hints, dark);
        vec![heading, rows]
    }
}

const SHELF_HEAD: f32 = 33.0;

fn shelf_heading(
    look: &Look,
    section: Section,
    name: &'static str,
    count: usize,
    open: bool,
) -> El {
    let press = move |app: &mut App, tx: &mut Tx| {
        let takes = |main: &Main| main.heading_takes_press(section, app.time());
        if app.shift_guard && tx.press_point().is_some() && !app.main().is_none_or(takes) {
            return;
        }
        if let Some(main) = app.main_mut() {
            main.turn_shelf(section, !open);
        }
        if !open {
            app.show_shelf(section, name, tx);
        }
    };
    row()
        .key(name)
        .h(SHELF_HEAD)
        .px(10.0)
        .gap(8.0)
        .items_center()
        .radius(8.0)
        .role("button")
        .label(format!("{name}, {count}"))
        .expanded(open)
        .focusable(true)
        .press_on_return()
        .keyboard_focus_only()
        .hover_fill(look.hover)
        .on_press(press)
        .child(text(name).font(TINY_MEDIUM).color(look.section).grow(1.0))
        .child(
            text(count.to_string())
                .font(TINY_MEDIUM)
                .color(look.section),
        )
        .child(fold::chevron(&icons::CHEVRON, 12.0, look.section, open))
}

/// A thread as its row shows it.
#[derive(Clone, Copy)]
pub(crate) struct Row<'a> {
    pub(crate) thread: &'a ThreadRow,
    /// Its server, on whose screen everything done to the row is done.
    pub(crate) server: &'a Arc<str>,
    pub(crate) shown: Shown,
    pub(crate) chosen: bool,
    /// The keys that open it, while they are shown.
    pub(crate) hint: Option<&'a str>,
    /// Something of it is written and not sent.
    pub(crate) draft: bool,
    /// The button of a row is pulled over it: what letting go does to it.
    pub(crate) swept: Option<Verb>,
    /// A light runs over its title (`title_light::runs`).
    pub(crate) lit: bool,
    /// The server does not have it yet (`Main::starting_row`): nothing can be done to it.
    pub(crate) starting: bool,
}

/// `said`: what stands at the end of its first line, for one who hears the list. It is drawn where
/// the buttons come, and what is drawn there is not read out.
pub(crate) fn surface(look: &Look, row: El, it: Row, said: &str) -> El {
    let Row {
        thread,
        server,
        shown,
        chosen,
        draft,
        starting,
        ..
    } = it;
    let (fill, hover) = if chosen {
        // The open row's face is laid over below; under the pointer it stays as it is.
        let face = look.finishes.as_ref().map(|all| all.open.middle());
        let face = face.unwrap_or(look.card);
        (face, face)
    } else if draft {
        // Something of it is written and not sent.
        (look.waiting.alpha(0.04), look.hover)
    } else {
        (look.card.alpha(0.0), look.hover)
    };
    let row = row
        .key("card")
        .role("listitem")
        .label(format!(
            "{}, {}{}{}",
            thread.title,
            shown.mark.map_or("idle", Mark::spoken),
            if said.is_empty() { "" } else { ", " },
            said,
        ))
        .focus_selected(chosen)
        // A stop of Tab before its buttons: Return and Space open it, the Menu key and Shift+F10
        // give its menu. A press of the pointer does not focus it.
        .focusable(true)
        .press_on_return()
        .keyboard_focus_only()
        .focus_ring(2.0, -2.0, look.kit.c.border_focus)
        .hover_group()
        .radius(8.0)
        .fill(fill)
        .hover_fill(hover);
    let row = presses(look, row, server, &thread.id, starting);
    let row = glance_card_view::pointed(row, server, &thread.id, CardPart::Row);
    if chosen { look.open_face(row) } else { row }
}

/// What a row that is dragged carries: the thread it stands for, and its server.
#[derive(Clone)]
pub(crate) struct ThreadDrag {
    pub(crate) server: Arc<str>,
    pub(crate) thread: String,
    /// A group's heading is carried instead, with the whole group.
    pub(crate) heading: Option<(Part, String)>,
}

/// Whether a press on a row counts. One of the keyboard always does, one of the pointer not on a
/// row that the list has just moved (the web app's shift guard).
pub(crate) fn counts(app: &App, server: &Arc<str>, thread: &str, tx: &Tx) -> bool {
    tx.press_point().is_none() || pointer_counts(app, server, thread)
}

/// The same for a line of the list that is no thread of a server: a heading, a draft.
pub(crate) fn line_counts(app: &App, tx: &Tx) -> bool {
    let stands = |main: &Main| main.list_stands(app.time());
    !app.shift_guard || tx.press_point().is_none() || app.main().is_none_or(stands)
}

/// The same for what is known to come from the pointer: Rune does not say where a drag began.
fn pointer_counts(app: &App, server: &Arc<str>, thread: &str) -> bool {
    let takes = |main: &Main| main.row_takes_press(server, thread, app.time());
    !app.shift_guard || app.main().is_none_or(takes)
}

/// A press on a row is a press beside the card that floats over the window.
fn close_details_card(app: &mut App) {
    if let Some(main) = app.main_mut()
        && main.card_floats()
    {
        main.close_floating_card();
    }
}

/// What a press does on a row, on the screen of its server. One that is `starting` is not picked
/// up: it has no place yet that can be changed, and no message can name it.
pub(crate) fn presses(look: &Look, row: El, server: &Arc<str>, thread: &str, starting: bool) -> El {
    let one = || (Arc::clone(server), thread.to_owned());
    let (of, id) = one();
    let row = row.on_secondary_press(move |app: &mut App, at: PointerPress, tx: &mut Tx| {
        app.close_thread_card();
        close_details_card(app);
        if !counts(app, &of, &id, tx) {
            return;
        }
        app.row_menu_on(&of, |main, now| main.open_row_menu(&id, at, now));
    });
    let (of, id) = one();
    let row = row.on_middle_press(move |app: &mut App, tx: &mut Tx| {
        if !counts(app, &of, &id, tx) {
            return;
        }
        app.open_row_aside(&of, &id, tx);
    });
    // One drag for all: over the list the row moves, over a message field it is added there, and
    // elsewhere it goes into the panes (`drag_view::takes_rows`).
    let carried = ThreadDrag {
        server: Arc::clone(server),
        thread: thread.to_owned(),
        heading: None,
    };
    let (of, id) = one();
    let dark = look.kit.dark;
    let row = if starting {
        row
    } else {
        draggable(row, carried, dark).drag_preview(move |app: &App| lifted(app, &of, &id, dark))
    };
    let (of, id) = one();
    let row = row.on_press(move |app: &mut App, tx: &mut Tx| {
        app.close_thread_card();
        close_details_card(app);
        if !counts(app, &of, &id, tx) {
            return;
        }
        if tidy_view::pressed(app, &of, &id, tx.mods()) {
            return;
        }
        // A press on the row of the thread that is open already.
        let again = tx.press_point().is_some()
            && *of == *app.shown_server()
            && app.main().is_some_and(|main| {
                main.reads_thread(&id) && main.renaming().is_none_or(|it| it.thread != id)
            });
        app.open_there(&of, tx, |main| main.open_row(&id));
        composer::focus_shown(app, tx);
        app.rename_next = again.then(|| (Arc::clone(&of), id.clone()));
    });
    // Runs after the second press has done what a press does.
    let (of, id) = one();
    let row = row.on_double_press(move |app: &mut App, tx: &mut Tx| {
        let mods = tx.mods();
        if !(mods.shift || mods.cmd || mods.ctrl || mods.alt || mods.logo)
            && counts(app, &of, &id, tx)
        {
            app.rename_row(&of, &id, tx);
        }
    });
    let (of, id) = one();
    row.on_key(move |app: &mut App, event: &KeyEvent, tx: &mut Tx| {
        let renames = event.key == Key::Function(2);
        if renames {
            app.rename_row(&of, &id, tx);
        }
        renames
    })
}

/// The row that hangs on the pointer (`ThreadContextDragGhost`): on a ground of its own, so that it
/// is read over a conversation, and askew once it has left the list.
fn lifted(app: &App, server: &Arc<str>, thread: &str, dark: bool) -> El {
    if app.main().is_some_and(short_rules::on) {
        return short_list::lifted(app, server, thread, dark);
    }
    let look = app.look(dark);
    let out = app.any_on_window(Main::has_thread_out);
    // What letting go does stands over its corner.
    let verb = app.drop_verb().map(|verb| {
        row()
            .key("drop-verb")
            .pin(None, Some(8.0), Some(8.0), None)
            .h(20.0)
            // It covers what the card says of its state.
            .min_w(88.0)
            .justify_end()
            .items_center()
            .fill(look.raised)
            .label(verb.words())
            .child(short_list::verb_badge(look, Some(verb)))
    });
    carried_row(app, server, thread, dark).map_or_else(el, |drawn| {
        drawn
            .key("lifted")
            .w_full()
            .fill(look.raised)
            .border(1.0, look.line)
            .box_shadow(look.raised_shadow)
            .rotate(if out { (-2.0_f32).to_radians() } else { 0.0 })
            .children(verb)
    })
}

/// A row of the cards as it is drawn in the list, without what a pointer does to it.
pub(crate) fn carried_row(app: &App, server: &Arc<str>, thread: &str, dark: bool) -> Option<El> {
    let main = app.server_screen(server)?;
    let thread = main.view.shell.thread(thread)?;
    let look = app.look(dark);
    let row = Row {
        thread,
        server,
        shown: glance::shown(thread, main.link()),
        chosen: **server == *app.shown_server() && main.thread_id() == Some(thread.id.as_str()),
        hint: None,
        draft: false,
        swept: None,
        lit: title_light::runs(thread, app.now),
        starting: false,
    };
    let sign = icon::of(look, main, &thread.project_id, 16.0);
    let (when, marks) = (when(thread, app.now), main.row_marks(thread));
    // As it is drawn in the list.
    let layout = app.main().map(Main::row_layout).unwrap_or_default();
    let grouped = thread.group.is_some() && main.draws_groups();
    let drawn = if grouped {
        let short = folders_view::Folded {
            layout: &layout,
            icon: Some(sign),
            when: &when,
            marks: &marks,
            now: app.now,
            title: None,
            snoozable: false,
            held: false,
            carried: true,
            second: Some(folder_lines(
                look,
                &layout,
                main,
                (server, thread),
                &marks,
                true,
            )),
        };
        folders_view::thread(look, row, short)
    } else if matches!(thread.section, Section::Snoozed | Section::Settled) {
        slim(look, sign, row, &when, &marks, None, &layout)
    } else {
        let agent = agent_sign::row_signs(look, main, thread);
        let machine = (&*main.environment, main.drawn_config().machine());
        let buttons = Buttons {
            snoozable: false,
            held: false,
            carried: true,
        };
        card(
            look,
            machine,
            (sign, agent),
            row,
            &when,
            &marks,
            app.now,
            None,
            &layout,
            buttons,
        )
    };
    Some(drawn)
}

/// A row or a heading that can be taken to another place.
pub(crate) fn draggable(row: El, carried: ThreadDrag, dark: bool) -> El {
    row.drag_payload(carried)
        .drag_threshold(DISTANCE)
        .click_slop(DISTANCE)
        .on_payload_drag_start(move |app: &mut App, payload, tx: &mut Tx| {
            app.close_thread_card();
            if let Some(row) = payload.downcast_ref::<ThreadDrag>() {
                app.lift_row(row, dark, tx);
            }
        })
        .on_payload_drag_end(|app: &mut App, _, _: &mut Tx| app.end_drag())
}

/// Project and status, title, and where it runs with which agent.
/// The title as a field, while the thread is being renamed: Return and leaving it keep the words,
/// Escape drops them.
pub(crate) fn title_field(look: &Look, server: &Arc<str>, title: &TextEdit) -> El {
    let (edited, sent, dropped, left) = (
        Arc::clone(server),
        Arc::clone(server),
        Arc::clone(server),
        Arc::clone(server),
    );
    TextInput::new(title)
        .label("Thread title")
        .width(None)
        .height(22.0)
        .text_style(SMALL)
        .select_all_on_focus(true)
        .on_edit(move |app: &mut App| app.text_on(&edited, Main::renaming_text))
        .on_submit(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.server_mut(&sent) {
                main.commit_rename();
                composer::focus_shown(app, tx);
            }
        })
        .on_key_preview(move |app: &mut App, event: &KeyEvent, tx: &mut Tx| {
            let escape = event.key == Key::Escape;
            if escape && let Some(main) = app.server_mut(&dropped) {
                main.cancel_rename();
                composer::focus_shown(app, tx);
            }
            escape
        })
        // The field's own handler: one on the box around it never hears.
        .on_blur(move |app: &mut App, _: &mut Tx| {
            if let Some(main) = app.server_mut(&left) {
                main.commit_rename();
            }
        })
        .build(&look.kit)
        .prose()
        .key(RENAME)
        .fill(look.panel)
        .radius(6.0)
        .grow(1.0)
}

/// What the buttons of a row depend on.
#[derive(Clone, Copy)]
struct Buttons {
    snoozable: bool,
    /// They stay without the pointer.
    held: bool,
    /// The row is on the pointer, and has none.
    carried: bool,
}

#[expect(clippy::too_many_arguments, reason = "one card, drawn in one place")]
fn card(
    look: &Look,
    (environment, machine): (&str, Machine),
    (sign, agent): (El, El),
    it: Row,
    when: &str,
    marks: &Marks,
    now: Millis,
    field: Option<El>,
    layout: &Layout,
    Buttons {
        snoozable,
        held,
        carried,
    }: Buttons,
) -> El {
    let Row {
        thread,
        server,
        shown,
        chosen,
        hint,
        draft,
        swept,
        lit,
        ..
    } = it;
    let renames = field.is_some();
    let whole = chosen || carried || renames;
    // A title the user need not look at now is lighter (`shouldRecedeThreadListRow`).
    let receded = !chosen && shown.recedes;
    let (font, ink) = if receded {
        (BODY, look.title.alpha(0.75))
    } else {
        (TITLE, look.title)
    };
    let title = match field {
        Some(field) => field,
        None if lit => retitled(look, thread, font),
        None => {
            let title = text(thread.title.as_str()).font(font).color(ink);
            let title = list::at_once(title.group_color(look.title)).key(TITLED);
            if layout.title_wraps() {
                title.wrap().max_lines(2)
            } else {
                title.truncate()
            }
        }
    };
    // Over how the thread is doing: it is on its way out, or it waits to be sent.
    let corner = if swept.is_some() {
        short_list::verb_badge(look, swept)
    } else if thread.pending {
        waits_to_sync(look)
    } else {
        let corner = glance_view::corner(
            look,
            if when == DELETING {
                Shown {
                    mark: None,
                    ..shown
                }
            } else {
                shown
            },
            // A hidden time leaves only the status.
            if layout.hides(Item::Time) { "" } else { when },
            now,
        );
        let ends = layout.time_in_corner() || layout.hides(Item::Time);
        match hint {
            Some(keys) if ends => jump_hint(look, corner, keys),
            _ => corner,
        }
    };
    // At the end of the first line under the pointer and while the keyboard is in the row, which a
    // press of the pointer alone does not count as. A title that is being written has none.
    let offered = when != DELETING && !carried && !renames;
    let buttons = offered.then(|| actions(look, &it, snoozable)).flatten();
    let pointed = buttons.map(|buttons| {
        let when = if hint.is_some() || swept.is_some() {
            Pointed::Never
        } else if held {
            Pointed::Always
        } else {
            Pointed::Pointer
        };
        (buttons, when)
    });
    let signs = glance_view::marks(look, (server, &thread.id), marks, thread.glance.subagents);
    let ends = layout.time_in_corner() || layout.hides(Item::Time);
    // A word such as "Working", which the row's name has, stands in place of the age.
    let aged = shown.mark.is_none() && !layout.hides(Item::Time);
    let when = if aged { when } else { "" };
    let said = said_at_end(thread, when, ends && pointed.is_some());
    let pieces = Pieces {
        thread,
        environment,
        machine: glance_view::machine(look, machine),
        project_icon: sign,
        title,
        pen: draft.then(|| unsent(look)),
        pin: thread.pinned.then(|| unpin(look, server, &thread.id)),
        status: corner,
        terminal: signs.terminal,
        subagents: signs.subagents,
        pull: signs.pull,
        issues: signs.issues,
        agent,
        buttons: None,
        pointed,
    };
    let (lines, height) = row_layout_view::thread_card(look, layout, marks, pieces);
    let lines = at_work(lines, whole, shown);
    let body = col().min_h(height).px(10.0).py(8.0).child(lines);
    surface(look, body, it, said)
}

/// What a row shows. While its agent works it is 70 % there, and whole under the pointer: there is
/// nothing to look at yet. `whole`: the open one, one on the pointer and one that is being renamed are.
pub(crate) fn at_work(lines: El, whole: bool, shown: Shown) -> El {
    let works = matches!(
        shown.mark,
        Some(Mark::SettingUp | Mark::Goal | Mark::Working)
    );
    if works && shown.recedes && !whole {
        list::over(lines).group_opacity(0.7, 1.0)
    } else {
        lines
    }
}

/// The icon of a project in a row that is put away: faint, and as it is under the pointer
/// (`DIMMED_PROJECT_ICON_CLASS_NAME`). In the light it is grey besides, a picture or emoji
/// excepted: Rune does not grey those.
pub(crate) fn dimmed(look: &Look, icon: El) -> El {
    let motion = even(USUAL);
    if look.is_dark() {
        return icon.group_opacity(0.4, 1.0).group_motion(motion, motion);
    }
    let faint = icon.clone().grayscale(1.0).group_opacity(0.55, 0.0);
    let whole = list::over(el().absolute(0.0, 0.0).child(icon)).a11y_hidden();
    el().child(faint.group_motion(motion, motion)).child(whole)
}

/// The two lines of a row in a project folder, as the row layout has them.
pub(crate) fn folder_lines(
    look: &Look,
    layout: &Layout,
    main: &Main,
    (server, thread): (&Arc<str>, &ThreadRow),
    marks: &Marks,
    outline: bool,
) -> (Vec<El>, Vec<El>) {
    let signs = glance_view::marks(look, (server, &thread.id), marks, thread.glance.subagents);
    let pieces = Pieces {
        thread,
        environment: &main.environment,
        machine: glance_view::machine(look, main.drawn_config().machine()),
        project_icon: el(),
        title: el(),
        pen: None,
        pin: None,
        status: el(),
        terminal: signs.terminal,
        subagents: signs.subagents,
        pull: signs.pull,
        issues: signs.issues,
        agent: agent_sign::row_signs(look, main, thread),
        buttons: None,
        pointed: None,
    };
    row_layout_view::folder_lines(look, layout, marks, outline, pieces)
}

/// The words of a row's corner beside its state, which the row says itself where its buttons are
/// `offered` in the corner's place. Elsewhere the corner is read out as it is drawn.
pub(crate) fn said_at_end<'a>(thread: &ThreadRow, when: &'a str, offered: bool) -> &'a str {
    if !offered {
        ""
    } else if thread.pending {
        SYNCS
    } else {
        when
    }
}

const SYNCS: &str = "Waiting to sync with its environment";

/// What a row says while a change of it waits for its server (`PendingSyncLabel`).
pub(crate) fn waits_to_sync(look: &Look) -> El {
    text("Pending")
        .font(TINY_MEDIUM)
        .color(look.muted)
        .label(SYNCS)
}

/// The title in a thread's row. By key: the pencil before it comes and goes, and would take its
/// place, so that the title stood there twice while one of them faded.
pub(crate) const TITLED: &str = "titled";

/// The pen of a thread that something is written in.
pub(crate) fn unsent(look: &Look) -> El {
    el().key("unsent")
        .role("img")
        .label("Unsent draft")
        .child(icon(&icons::PENCIL, 12.0).color(look.waiting))
}

/// "Discard draft" on a thread's row.
fn discard(look: &Look, server: &Arc<str>, thread: &str) -> El {
    let (server, id) = (Arc::clone(server), thread.to_owned());
    small(look, "row-discard", "Discard draft")
        .w(20.0)
        .child(icon(&icons::CLOSE, 12.0).color(look.muted))
        .on_press(move |app: &mut App| {
            if let Some(main) = app.server_mut(&server) {
                main.discard_draft(&id);
            }
        })
}

/// "Snooze thread" and "Settle" on a card (`SidebarThreadRow`). None where there is nothing to do
/// to it: what stands in their place at rest stays under the pointer then.
pub(crate) fn actions(look: &Look, it: &Row, snoozable: bool) -> Option<El> {
    let Row {
        thread,
        server,
        draft,
        starting,
        ..
    } = *it;
    if starting && !draft {
        return None;
    }
    let (id, of) = (thread.id.clone(), Arc::clone(server));
    let snooze = (snoozable && !starting).then(|| {
        // While it says that it woke, the clock is the alarm, and its menu puts that away.
        let (words, sign, color) = if glance::woke(thread) {
            ("Woke from snooze", &icons::ALARM, look.working)
        } else {
            ("Snooze thread", &icons::CLOCK, look.muted)
        };
        small(look, "row-snooze", words)
            .w(20.0)
            .child(icon(sign, 12.0).color(color))
            .on_press(move |app: &mut App, tx: &mut Tx| {
                if !counts(app, &of, &id, tx) {
                    return;
                }
                // From the keyboard there is no point to open at: beside the list's head.
                let at = tx
                    .press_point()
                    .map_or((24.0, 120.0), |point| (point.window_x, point.window_y));
                app.row_menu_on(&of, |main, now| main.open_snooze_menu(&id, at, now));
            })
    });
    let settle = (!thread.settled && !starting).then(|| {
        let button = small(look, "row-settle", "Settle thread")
            .gap(4.0)
            .px(6.0)
            .child(icon(&icons::CHECK, 12.0).color(look.muted))
            .child(text("Settle").font(TINY).color(look.muted))
            .on_press(row_entry(server, &thread.id, RowAction::Settle));
        sweeps(button, server, &thread.id, RowAction::Settle)
    });
    let buttons = row()
        .gap(2.0)
        .radius(6.0)
        .fill(look.raised)
        .children(draft.then(|| discard(look, server, &thread.id)))
        .children(snooze)
        .children(settle);
    Some(buttons)
}

/// "Un-settle thread" or "Wake thread now", where a line says how old or how long asleep.
pub(crate) fn slim_action(look: &Look, server: &Arc<str>, thread: &ThreadRow) -> Option<El> {
    let (words, sign, action) = match thread.section {
        Section::Snoozed => ("Wake thread now", &icons::ALARM_OFF, RowAction::Wake),
        Section::Settled => ("Un-settle thread", &icons::UNDO, RowAction::Unsettle),
        _ => return None,
    };
    let button = small(look, "row-back", words)
        .w(20.0)
        .fill(look.raised)
        .child(icon(sign, 14.0).color(look.muted))
        .on_press(row_entry(server, &thread.id, action));
    Some(sweeps(button, server, &thread.id, action))
}

pub(crate) fn small(look: &Look, key: &str, words: &str) -> El {
    row()
        .key(key.to_owned())
        .role("button")
        .focusable(true)
        .press_on_return()
        .label(words)
        .help(words)
        .center()
        .h(20.0)
        .radius(4.0)
        .hover_fill(look.hover)
}

pub(crate) fn row_entry(
    server: &Arc<str>,
    thread: &str,
    action: RowAction,
) -> impl Fn(&mut App, &mut Tx) + 'static {
    let (server, id) = (Arc::clone(server), thread.to_owned());
    move |app: &mut App, tx: &mut Tx| {
        if !counts(app, &server, &id, tx) {
            return;
        }
        if let Some(main) = app.server_mut(&server) {
            main.row_action(&id, action);
        }
    }
}

/// Pressed and pulled over other rows, the button does the same to those ([`crate::app::sweep`]).
/// A press that stays where it is does what it did before.
pub(crate) fn sweeps(button: El, server: &Arc<str>, thread: &str, action: RowAction) -> El {
    // What the drag keeps: a press that does not count, one that has not gone far, a pull.
    const NOTHING: f32 = 0.0;
    const PRESSED: f32 = 1.0;
    const PULLED: f32 = 2.0;
    let (server, id) = (Arc::clone(server), thread.to_owned());
    button
        .click_slop(DISTANCE)
        .on_drag(
            move |app: &mut App, drag: &mut Drag, tx: &mut Tx| match drag.phase {
                Phase::Down => {
                    let takes = pointer_counts(app, &server, &id);
                    drag.data = if takes { PRESSED } else { NOTHING };
                }
                Phase::Move => {
                    let far = drag.dx.abs() > DISTANCE || drag.dy.abs() > DISTANCE;
                    let begins = drag.data == PRESSED && far;
                    if begins {
                        drag.data = PULLED;
                        app.begin_sweep(&server, &id, action);
                    }
                    let marks = drag.data == PULLED && app.sweep_to(drag.window_point());
                    if !begins && !marks {
                        tx.live_only();
                    }
                }
                Phase::Up if drag.cancelled() => app.give_up_sweep(),
                Phase::Up if drag.data == PULLED => app.end_sweep(drag.window_point()),
                Phase::Up => {}
            },
        )
}

/// The mark of a pinned thread, which takes it off again (`SidebarThreadRow`).
pub(crate) fn unpin(look: &Look, server: &Arc<str>, thread: &str) -> El {
    let entry = row_entry(server, thread, RowAction::Unpin);
    row()
        .key("unpin")
        .role("button")
        .focusable(true)
        .press_on_return()
        .label("Unpin thread")
        .help("Unpin thread")
        .center()
        .w(16.0)
        .h(16.0)
        .hover_group()
        .child(list::at_once(list::under(
            icon(&icons::PIN, 12.0).color(look.muted),
        )))
        .child(list::at_once(list::over(
            row()
                .absolute(0.0, 0.0)
                .size(16.0, 16.0)
                .center()
                .child(icon(&icons::PIN_OFF, 12.0).color(look.text)),
        )))
        .on_press(entry)
}

/// The corner of one that rests: when it wakes, with an alarm clock, or how old it is.
fn rests(look: &Look, thread: &ThreadRow, when: &str) -> El {
    if thread.pending {
        waits_to_sync(look)
    } else if thread.section == Section::Snoozed && when != DELETING {
        wakes(look, when)
    } else {
        text(when).font(TINY).color(look.faint)
    }
}

/// When a snoozed thread wakes, which is no age: a clock says so.
pub(crate) fn wakes(look: &Look, when: &str) -> El {
    row()
        .gap(4.0)
        .items_center()
        .role("img")
        .label(format!("Snoozed until {when}"))
        .child(icon(&icons::ALARM, 12.0).color(look.working))
        .child(text(when).font(TINY).color(look.working))
}

/// The title while the server writes another.
pub(crate) fn retitled(look: &Look, thread: &ThreadRow, font: TextStyle) -> El {
    let title = text(thread.title.as_str()).font(font).color(look.muted);
    title_light::over(look, title.truncate()).key(TITLED)
}

fn slim(
    look: &Look,
    sign: El,
    it: Row,
    when: &str,
    marks: &Marks,
    field: Option<El>,
    layout: &Layout,
) -> El {
    let Row {
        thread,
        server,
        shown,
        chosen,
        hint,
        draft,
        swept,
        lit,
        ..
    } = it;
    // One that asks for an answer keeps its title bright, also where a subagent asks.
    let asks = matches!(
        shown.mark,
        Some(Mark::Input | Mark::NeedsYou | Mark::Request)
    );
    let (font, ink) = if chosen {
        (TITLE, look.title)
    } else if asks {
        (BODY, look.title)
    } else {
        (BODY, look.muted)
    };
    let sign = if chosen && thread.section != Section::Settled {
        sign
    } else {
        dimmed(look, sign)
    };
    // What the layout may hide is in one box, so that the corner keeps its place.
    let left = row()
        .gap(10.0)
        .items_center()
        .grow(1.0)
        .min_w(0.0)
        .children((!layout.hides(Item::ProjectIcon)).then_some(sign))
        .children(draft.then(|| unsent(look)))
        .child(match field {
            Some(field) => field,
            None if lit => retitled(look, thread, font).grow(1.0),
            None => list::at_once(text(thread.title.as_str()).font(font).color(ink))
                .key(TITLED)
                .group_color(look.title)
                .grow(1.0)
                .truncate(),
        })
        .children(glance_view::marks(look, (server, &thread.id), marks, 0).shown(layout));
    let line = row()
        .h(SLIM)
        .px(10.0)
        .gap(10.0)
        .items_center()
        .child(left)
        .child(
            match slim_action(look, server, thread).filter(|_| when != DELETING && hint.is_none()) {
                Some(button) => el()
                    .min_w(20.0)
                    .child(if swept.is_some() {
                        let line = row().h(20.0).items_center().justify_end();
                        line.child(short_list::verb_badge(look, swept))
                    } else {
                        list::under(row().h(20.0).items_center().justify_end())
                            .child(rests(look, thread, when))
                    })
                    .child({
                        let over = row().absolute(0.0, 0.0).w_full().justify_end();
                        let over = if swept.is_some() {
                            over.opacity(0.0)
                        } else {
                            list::over(over)
                        };
                        over.children(
                            draft.then(|| discard(look, server, &thread.id).fill(look.raised)),
                        )
                        .child(button)
                    }),
                None => {
                    let words = rests(look, thread, when);
                    match hint {
                        Some(keys) => jump_hint(look, words, keys),
                        None => words,
                    }
                }
            },
        );
    surface(look, line, it, "")
}

/// The keys that open the row, over what the slot holds, which keeps its width
/// (`JumpHintBadge`).
pub(crate) fn jump_hint(look: &Look, slot: El, keys: &str) -> El {
    el().min_w(20.0).child(slot.opacity(0.0)).child(
        row()
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .items_center()
            .justify_end()
            .child(keycap(look, keys).key("jump-hint")),
    )
}

/// A plain button of this app, seen on every ground: a page, a card, the pill over the message
/// field. Tab reaches it, and Return and Space press it.
pub fn button(
    look: &Look,
    key: &str,
    words: &str,
    press: impl Fn(&mut App, &mut Tx) + 'static,
) -> El {
    Button::new(words)
        .variant(Variant::Secondary)
        .build(look.paint())
        .key(key)
        .press_on_return()
        .keyboard_focus_only()
        .self_start()
        .on_press(press)
}
