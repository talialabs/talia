//! The open thread: its rows, and under them the message field.

use rune::{El, GrowthSpec, ScrollSpec, col, el, memo, row, text};
use talia_native_client::thread::Kind;
use talia_native_client::timeline::Row;

use crate::app::{App, Main};
use crate::look::{COLUMN, COLUMN_PAD, Look, SMALL, SMALL_MEDIUM};
use crate::rows::{self, Shown};
use crate::{composer, find_view, navigate_view, setup_card, sidebar, subagent};

/// The key of the scrolled rows.
pub const SCROLL: &str = "timeline";

/// `details`: the details card is beside it.
pub fn view(app: &App, main: &Main, dark: bool, details: bool) -> El {
    let look = app.look(dark);
    let tab = main.thread_row().map(|thread| {
        row()
            .key("tab")
            .role("heading")
            .h(36.0)
            .max_w(320.0)
            .px(10.0)
            .gap(7.0)
            .items_center()
            .corners([9.0, 9.0, 0.0, 0.0])
            .fill(look.panel)
            .child(sidebar::badge(look, &thread.project))
            .child(
                text(thread.title.as_str())
                    .font(SMALL_MEDIUM)
                    .color(look.text)
                    .truncate(),
            )
    });
    col()
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .pr(8.0)
        .pb(8.0)
        .child(row().h(44.0).items_end().window_drag().children(tab))
        .child(
            col()
                .key("panel")
                .role("main")
                .grow(1.0)
                .min_h(0.0)
                .corners([
                    if main.thread_row().is_some() {
                        0.0
                    } else {
                        12.0
                    },
                    12.0,
                    12.0,
                    12.0,
                ])
                .fill(look.panel)
                .clip_rounded(12.0)
                .child(conversation(app, main, dark))
                .children(navigate_view::overlays(app, main, dark))
                .children(
                    { main.thread_row() }
                        .and_then(|row| row.asking.as_ref())
                        .map(|asking| subagent::asks(app.look(dark), asking)),
                )
                .child(under(app, main, dark, details)),
        )
}

/// What stands under the conversation: the message field, or for a subagent that takes no messages
/// the line that says so.
fn under(app: &App, main: &Main, dark: bool, details: bool) -> El {
    let alone = main
        .thread_row()
        .and_then(|row| Some((row, row.runs_under.as_deref()?)));
    let Some((row, parent)) = alone else {
        return composer::view(app, main, dark, details);
    };
    let listed = main.catalog().model(&row.selection);
    let model = listed.map_or(row.model.as_str(), |model| model.short.as_str());
    subagent::bar(app.look(dark), model, &row.provider, parent)
}

fn conversation(app: &App, main: &Main, dark: bool) -> El {
    let look = app.look(dark);
    let Some(thread) = main.thread() else {
        // Nothing for the moment in which a thread loads: a spinner would only flash.
        let words = match main.thread_id() {
            None if main.view.shell.loaded => "Choose a thread.",
            _ => "",
        };
        return hint(look, words);
    };
    if let Some(problem) = &thread.problem {
        return hint(look, problem);
    }
    if main.rows.is_empty() {
        return hint(look, "Nothing here yet. Write the first message.");
    }
    // The setup of its worktree stands under the message that started the thread.
    let first_sent = main.rows.iter().position(
        |entry| matches!(&entry.row, Row::Item(item) if matches!(item.kind, Kind::User { .. })),
    );
    let rows = col()
        .key("rows")
        .role("log")
        .label("Conversation")
        .w_full()
        .max_w(COLUMN + 2.0 * COLUMN_PAD)
        .px(COLUMN_PAD)
        .pb(16.0)
        // One selection across messages, as on a page.
        .selection_group(true)
        .on_selection_change(crate::quotes_view::selected)
        .growth(GrowthSpec::default())
        .virtual_rows(
            main.rows.len(),
            80.0,
            |app: &App, index| {
                let entry = app.main().and_then(|main| main.rows.get(index));
                entry.map_or("", |entry| entry.row.key()).into()
            },
            move |app: &App, index| {
                let Some(main) = app.main() else { return el() };
                let Some(entry) = main.rows.get(index) else {
                    return el();
                };
                let next = main.rows.get(index + 1).map(|next| &next.row);
                let tight = next.is_some_and(|next| match next {
                    // An approval's card brings its own room.
                    Row::Item(item) => {
                        rows::is_step(item) || matches!(item.kind, Kind::Approval(_))
                    }
                    Row::Group { .. } | Row::Live { .. } => true,
                    _ => false,
                });
                let shown = Shown {
                    look: app.look(dark),
                    open: main.open.contains(entry.row.key()),
                    now: app.now,
                    aside: &entry.aside,
                    root: main.thread_row().map(|row| &*row.root),
                    tight,
                    pictures: main.sent_pictures(),
                    code: &main.code_blocks,
                };
                // The row of a running turn counts seconds.
                let now = (matches!(entry.row, Row::Working { paused: None, .. })
                    || entry.counts_seconds())
                .then_some(app.now / 1_000);
                let drawn = (main.pictures_arrived(), main.code_blocks.version());
                let deps = (entry.version, dark, now, tight, drawn);
                let card = (first_sent == Some(index))
                    .then(|| main.setup_card())
                    .flatten();
                // Versions count by themselves in each server's thread.
                let found = main.found_row() == Some(entry.row.key());
                // The find in the thread marks its words, and the hit it is at.
                let find = main.navigate.find.as_ref();
                let words = find.and_then(|find| find.marked());
                let at = find
                    .filter(|find| find.row.as_deref() == Some(entry.row.key()))
                    .and_then(|find| find.hit.as_ref().map(|hit| hit.occurrence));
                let deps = (
                    app.place(),
                    deps,
                    card.map(|(_, watch)| (watch.revision, app.now / 1_000)),
                    found,
                    words.map(str::to_owned),
                    at,
                );
                memo(entry.row.key(), deps, || {
                    let row = rows::view(&entry.row, &shown);
                    let row = if found {
                        find_view::mark(shown.look, row)
                    } else {
                        row
                    };
                    let row = match words {
                        Some(words) => navigate_view::mark(shown.look, row, words, at),
                        None => row,
                    };
                    let card = card.map(|(setup, watch)| {
                        setup_card::view(shown.look, setup, &watch.open, app.now)
                    });
                    // With and without the card: its coming must not move the message's buttons.
                    col().child(row).children(card)
                })
            },
        )
        .virtual_rows_version(main.revision)
        .virtual_row_estimates(|app: &App, index| {
            let entry = app.main()?.rows.get(index)?;
            Some(estimate(&entry.row))
        })
        .on_visible_rows(|app: &mut App, visible| {
            visible.start == 0 && app.main_mut().is_some_and(Main::load_older)
        })
        .visible_rows_inset(navigate_view::INSET, 0.0)
        .on_visible_rows_detail(navigate_view::seen);
    col()
        .key(SCROLL)
        .grow(1.0)
        .min_h(0.0)
        .items_center()
        .scroll(ScrollSpec { stick_bottom: true })
        .scroll_anchor_off_top()
        .on_layout(navigate_view::laid_out)
        .on_at_bottom_if(navigate_view::at_end)
        .child(rows)
}

/// The height of a row that was never drawn, so that the scroll bar does not jump much.
pub(crate) fn estimate(row: &Row) -> f32 {
    let lines = |text: &str, wide: usize| {
        let lines: usize = text.lines().map(|line| line.len() / wide + 1).sum();
        f32::from(u16::try_from(lines).unwrap_or(u16::MAX))
    };
    match row {
        Row::Member(_) => 28.0,
        Row::Group { .. } => 32.0,
        Row::Item(item) => match &item.kind {
            Kind::User {
                text, attachments, ..
            } => {
                let media = if attachments.is_empty() { 0.0 } else { 200.0 };
                lines(text, 75) * 22.0 + 68.0 + media
            }
            Kind::Assistant { text, .. } | Kind::Plan { text, .. } => lines(text, 95) * 26.0 + 12.0,
            _ => 32.0,
        },
        Row::Answer(item) => match &item.kind {
            Kind::Assistant { text, .. } => lines(text, 95) * 26.0 + 50.0,
            _ => 44.0,
        },
        _ => 44.0,
    }
}

fn hint(look: &Look, words: &str) -> El {
    col()
        .key("hint")
        .grow(1.0)
        .center()
        .px(COLUMN_PAD)
        .child(text(words).font(SMALL).color(look.muted).wrap())
}
