//! The headings: of a section (`SidebarSectionHeader`) and of a group (`SidebarThreadGroup`).

use std::sync::Arc;

use rune::{El, TextStyle, Tx, col, el, icon, row, text};
use talia_native_client::glance::{self, Mark as Word};
use talia_native_client::group_icon;
use talia_native_client::shell::inbox::{self, Kind, Mark};
use talia_native_client::thread_groups::Part;
use talia_native_client::threads::snooze::wake_label;

use super::values::{
    ASKS_INK, CHEVRON, CLOSED_INK, COUNT_GAP, COUNT_INK, EMOJI, GROUP, GROUP_GAP, GROUP_ICON,
    GROUP_IN, GROUP_MENU, HEADING, HEADING_IN, HEADING_LINE, HEADING_OUT, HEADING_SIZE, LETTERS,
    MARK, PINNED_GROUP_GAP, PINNED_GROUP_ICON, PINNED_GROUP_INK, SETTLED_INK, SMALL_SIZE,
    TITLE_LINE, TITLE_SIZE, WAKE_GAP, WAKE_ICON,
};
use super::{CORNER, icons, mark};
use crate::app::App;
use crate::app::one_list::Listed;
use crate::app::thread_groups::Head;
use crate::look::Look;
use crate::sidebar::{draggable, line_counts};
use crate::{group_icon_view, thread_groups_view};

pub(super) const SLOT_WORD: TextStyle = TextStyle::new(HEADING_SIZE, 400.0).lh(HEADING_LINE);
const WORD: TextStyle = TextStyle::new(HEADING_SIZE, 500.0).lh(HEADING_LINE);
/// A number beside a word.
pub(super) const COUNT: TextStyle = TextStyle::new(SMALL_SIZE, 400.0)
    .lh(HEADING_LINE)
    .features("'tnum' 1");
const NAME: TextStyle = TextStyle::new(TITLE_SIZE, 500.0).lh(TITLE_LINE);
const PINNED_COUNT: TextStyle = TextStyle::new(HEADING_SIZE, 400.0)
    .lh(HEADING_LINE)
    .features("'tnum' 1");

pub(super) fn word(kind: Kind) -> &'static str {
    match kind {
        Kind::Pinned => "Pinned",
        Kind::NeedsYou => "Needs you",
        Kind::Idle => "Idle",
        Kind::Drafts => "Drafts",
        Kind::Working => "Working",
        Kind::Snoozed => "Snoozed",
        Kind::Settled => "Settled",
        Kind::Group | Kind::Folders => "",
    }
}

pub(super) fn key(kind: Kind) -> String {
    format!("section-{}", word(kind))
}

/// `settles`, while a row is dragged: it goes to the settled ones.
pub(super) fn section(
    look: &Look,
    kind: Kind,
    count: usize,
    open: bool,
    fixed: bool,
    settles: Option<bool>,
) -> El {
    let ink = match settles {
        Some(true) => look.kit.c.text_accent,
        Some(false) => look.title.alpha(SETTLED_INK),
        None if open => look.section,
        None => look.section.alpha(CLOSED_INK),
    };
    let heading = row()
        .key(key(kind))
        .h(HEADING)
        .px(HEADING_IN)
        .gap(COUNT_GAP)
        .items_center()
        .radius(CORNER)
        .role("button")
        .label(format!("{} {count}", word(kind)))
        .expanded(open)
        .focusable(true)
        .press_on_return()
        .keyboard_focus_only()
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if !fixed && line_counts(app, tx) {
                app.toggle_section(kind);
            }
        })
        .child(text(word(kind)).font(WORD).color(ink).truncate().shrink())
        .child(
            text(count.to_string())
                .font(COUNT)
                .color(ink)
                .opacity(COUNT_INK),
        );
    col().px(HEADING_OUT).child(heading)
}

/// The mark of a closed group: that of its most urgent thread.
fn said(app: &App, head: &Head, threads: &[Listed]) -> Option<(Word, Mark)> {
    let before = app.short_kept().unread_before();
    let found = { head.rows.iter() }.filter_map(|&at| {
        let it = threads.get(at)?;
        let link = app.server_screen(&it.server)?.link();
        let word = glance::shown(&it.row, link).mark?;
        let rank = thread_groups_view::rank(word)?;
        let mark = inbox::mark(&it.row, link, before, app.now)?;
        Some((rank, word, mark))
    });
    found
        .min_by_key(|(rank, ..)| *rank)
        .map(|(_, word, mark)| (word, mark))
}

/// A group's own sign; an emoji and letters in the size they have in this list.
fn sign(look: &Look, value: &serde_json::Value, size: f32) -> Option<El> {
    let font = |share: f32, weight: f32| TextStyle::new(size * share, weight).lh(size);
    let square = el().size(size, size).center();
    match group_icon::Icon::of(value)? {
        group_icon::Icon::Emoji(emoji) => Some(
            square.child(
                text(emoji.to_owned())
                    .font(font(EMOJI, 500.0))
                    .color(look.text),
            ),
        ),
        group_icon::Icon::Monogram {
            text: letters,
            color,
        } => {
            let ink = look.project(group_icon::color_index(color));
            let letters = text(letters.to_owned())
                .font(font(LETTERS, 700.0).mono())
                .color(ink);
            let square = square.radius(size / 4.0).fill(ink.alpha(0.14));
            Some(square.child(letters))
        }
        group_icon::Icon::Lucide { .. } => group_icon_view::glyph(look, value, size),
    }
}

/// `alone`: the group is a section of its own; else it stands in one, with a chevron.
pub(super) fn group(
    app: &App,
    look: &Look,
    head: &Arc<Head>,
    alone: bool,
    threads: &[Listed],
) -> El {
    let count = head.rows.len();
    let said = { head.closed }.then(|| said(app, head, threads)).flatten();
    let asks = matches!(said, Some((_, Mark::Needs | Mark::Failed | Mark::Unread)));
    let name = &head.group.name;
    let ink = match (alone, head.closed) {
        (true, false) => look.section,
        (true, true) if asks => look.title.alpha(ASKS_INK),
        (true, true) => look.section.alpha(CLOSED_INK),
        (false, _) if head.open_here => look.title,
        (false, _) => look.title.alpha(PINNED_GROUP_INK),
    };
    let wakes = {
        let mut until = { head.rows.iter() }
            .filter_map(|&at| threads.get(at))
            .map(|it| it.row.snooze.as_ref().map(|snooze| snooze.until));
        let first = until.next().flatten();
        first.filter(|first| head.part == Part::Snoozed && until.all(|one| one == Some(*first)))
    };
    let label = match said {
        Some((word, _)) => format!("{name}, {count}, {}", word.words()),
        None => format!("{name}, {count}"),
    };
    let (part, id, menu) = (head.part, head.group.id.clone(), head.group.clone());
    let turned = Arc::clone(head);
    let (size, gap, font) = if alone {
        (GROUP_ICON, GROUP_GAP, WORD)
    } else {
        (PINNED_GROUP_ICON, PINNED_GROUP_GAP, NAME)
    };
    let number = text(count.to_string());
    let number = if alone {
        number.font(COUNT).color(ink)
    } else {
        number.font(PINNED_COUNT).color(look.muted)
    };
    let end = row()
        .items_center()
        .justify_end()
        .gap(if alone { GROUP_GAP } else { 4.0 })
        .child(number)
        .children(said.map(|(_, sign)| {
            let slot = row().w(MARK).center();
            slot.child(mark::sign(look, sign))
        }));
    let end = if alone {
        end.opacity(COUNT_INK)
    } else {
        // The menu's button takes its place.
        end.min_w(12.0).group_opacity(1.0, 0.0)
    };
    let title = text(name.clone()).font(font).color(ink).truncate().shrink();
    let toggle = row()
        .key(thread_groups_view::key(part, &id))
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .px(GROUP_IN)
        .gap(gap)
        .items_center()
        .radius(CORNER)
        .role("button")
        .focusable(true)
        .press_on_return()
        .keyboard_focus_only()
        .label(label)
        .expanded(!head.closed)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if line_counts(app, tx) {
                app.turn_group(&turned);
            }
        })
        .on_secondary_press(move |app: &mut App, _, _: &mut Tx| {
            app.set_group_menu(Some((part, menu.clone())));
        })
        .children((!alone).then(|| {
            let sign = if head.closed {
                &icons::CHEVRON
            } else {
                &icons::CHEVRON_DOWN
            };
            let slot = row().w(MARK).center();
            slot.child(icon(sign, CHEVRON).color(look.muted))
        }))
        .children({
            let icon = head.group.icon.as_ref();
            icon.and_then(|icon| sign(look, icon, size))
        })
        .child(if alone { title } else { title.grow(1.0) })
        .children(wakes.map(|until| {
            row()
                .gap(WAKE_GAP)
                .items_center()
                .child(icon(&icons::CLOCK, WAKE_ICON).color(look.working))
                .child(
                    text(wake_label(until, app.now))
                        .font(PINNED_COUNT)
                        .color(look.working),
                )
        }))
        .child(end);
    let toggle = if alone {
        toggle
    } else {
        // The line's, so that the count makes way also while the pointer is on the menu's button.
        toggle.group_fill(look.hover)
    };
    let trigger = thread_groups_view::menu(app, look, part, &head.group).build_trigger(&look.kit);
    let button = row()
        .absolute(0.0, 0.0)
        .w_full()
        .h(GROUP)
        .pr(GROUP_MENU)
        .items_center()
        .justify_end()
        .child(trigger);
    let button = if app.group_menu_open(part, &head.group.id) {
        button
    } else {
        button.group_opacity(0.0, 1.0)
    };
    // A pinned group and one that is a section of its own go together with their rows.
    let toggle = if matches!(part, Part::Pinned | Part::Active) {
        let (id, dark) = (head.group.id.clone(), look.kit.dark);
        draggable(toggle, thread_groups_view::carried(head), dark)
            .drag_preview(move |app: &App| super::lifted_group(app, part, &id, dark))
    } else {
        toggle
    };
    let line = row().h(GROUP).hover_group().child(toggle).child(button);
    let line = if alone { line.mx(HEADING_OUT) } else { line };
    match group_tint(app, look, head) {
        Some(tint) => line.fill(tint),
        None => line,
    }
}

fn group_tint(app: &App, look: &Look, head: &Head) -> Option<rune::Color> {
    let on = (app.main()).is_some_and(|main| main.device().on("sidebarThreadGroupTint"));
    let icon = head.group.icon.as_ref().filter(|_| on)?;
    group_icon_view::tint(look, icon)
}
