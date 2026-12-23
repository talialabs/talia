//! The tab of a thread on a linked machine this app is not connected to (`LinkedThreadPane`): its
//! conversation and, where a message field would be, that it is only read.

use rune::{El, GrowthSpec, ScrollSpec, col, el, icon, memo, row, text};
use talia_native_client::linked::{self, Failure};
use talia_native_client::thread::Older;
use talia_native_client::timeline::Row;

use crate::app::linked::Read;
use crate::app::right::Surface;
use crate::app::{App, Main};
use crate::broadcast_view;
use crate::look::{COLUMN_PAD, Look, SMALL, SMALL_MEDIUM, TINY};
use crate::{icons, pane_view, thread};

mod rows;

/// How far the words keep from the panel's sides, as in a side chat.
const INSET: f32 = 2.0 * COLUMN_PAD;

pub fn pane(app: &App, main: &Main, dark: bool, machine: &str, thread: &str) -> El {
    let look = app.look(dark);
    let frame = col()
        .key(format!("linked-pane-{}", linked::prefix(machine, thread)))
        .role("group")
        .label("Linked thread")
        .grow(1.0)
        .min_h(0.0);
    let Some(read) = main.linked(machine, thread) else {
        return frame;
    };
    let via = main.machine_name().to_owned();
    let working = read.view().is_some_and(linked::working);
    let body = match read.view() {
        Some(_) => conversation(
            dark,
            read,
            machine,
            thread,
            look.versioned(broadcast_view::of_main(main, main.linked_revision())),
        ),
        None => waiting(look, read, machine, thread),
    };
    let warning = read.view().and(read.failure()).map(|failure| {
        let detail = format!("{} Showing what was read before.", failure.detail);
        let failure = Failure {
            detail,
            ..failure.clone()
        };
        alert(look, &failure, look.waiting, machine, thread).key("linked-warning")
    });
    frame
        .child(header(look, main, read))
        .child(body)
        .children(warning)
        .child(footer(look, read.label(), &via, working))
}

/// Its title, the way back to the subagents where it was opened from them, and where it is.
fn header(look: &Look, main: &Main, read: &Read) -> El {
    let back = main.has_subagents().then(|| {
        let name = "Back to subagents";
        el().key("linked-back")
            .role("button")
            .focusable(true)
            .label(name)
            .help(name)
            .size(28.0, 28.0)
            .center()
            .radius(8.0)
            .hover_fill(look.hover)
            .child(icon(&icons::BACK, 14.0).color(look.muted))
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.open_surface(Surface::Subagents);
                }
            })
    });
    let line = row()
        .key("linked-header")
        .h(36.0)
        .pl(COLUMN_PAD)
        .pr(12.0)
        .gap(8.0)
        .items_center()
        .children(back)
        .child(
            text(read.title())
                .font(SMALL_MEDIUM)
                .color(look.text)
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        )
        .child(
            text(format!("on {}", read.label()))
                .font(TINY)
                .color(look.muted),
        );
    col().child(line).child(el().h(1.0).fill(look.line))
}

/// Until there is something to read: that it is being read, or why it cannot be.
fn waiting(look: &Look, read: &Read, machine: &str, thread: &str) -> El {
    let said = match read.failure() {
        Some(failure) => alert(look, failure, look.failed, machine, thread),
        None => row().px(INSET).py(12.0).gap(8.0).role("status").child(
            text(format!("Reading from {}…", read.label()))
                .font(SMALL)
                .color(look.muted),
        ),
    };
    col().key("linked-waiting").grow(1.0).min_h(0.0).child(said)
}

fn alert(look: &Look, failure: &Failure, ink: rune::Color, machine: &str, thread: &str) -> El {
    let (machine, thread) = (machine.to_owned(), thread.to_owned());
    let again = failure.retryable.then(|| {
        row().justify_end().child(
            row()
                .key("linked-retry")
                .role("button")
                .focusable(true)
                .label("Try again")
                .h(28.0)
                .px(10.0)
                .radius(8.0)
                .items_center()
                .border(1.0, look.line)
                .hover_fill(look.hover)
                .child(text("Try again").font(SMALL_MEDIUM).color(look.text))
                .on_press(move |app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.retry_linked(&machine, &thread);
                    }
                }),
        )
    });
    let detail = (!failure.detail.is_empty()).then(|| {
        text(failure.detail.as_str())
            .font(SMALL)
            .color(look.text)
            .wrap()
    });
    let card = col()
        .role("alert")
        .label(failure.title.clone())
        .padding(12.0)
        .gap(6.0)
        .radius(10.0)
        .border(1.0, ink.alpha(0.5))
        .child(
            text(failure.title.as_str())
                .font(SMALL_MEDIUM)
                .color(ink)
                .wrap(),
        )
        .children(detail)
        .children(again);
    col().px(INSET).py(8.0).child(card)
}

/// What stands in place of the message field: nothing can be sent from here.
fn footer(look: &Look, label: &str, via: &str, working: bool) -> El {
    let bar = row()
        .key("linked-bar")
        .role("group")
        .label("Read-only")
        .w_full()
        .min_h(44.0)
        .px(12.0)
        .py(8.0)
        .gap(8.0)
        .items_center()
        .radius(12.0)
        .border(1.0, look.line)
        .child(icon(&icons::EYE, 16.0).color(look.muted))
        .child(text("Read-only").font(SMALL_MEDIUM).color(look.text))
        .child(
            text(format!("On {label} via {via}"))
                .font(SMALL)
                .color(look.muted)
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        )
        .children(working.then(|| text("Working").font(SMALL).color(look.muted)));
    col()
        .key("linked-foot")
        .px(COLUMN_PAD)
        .pb(12.0)
        .pt(4.0)
        .child(bar)
}

fn conversation(dark: bool, read: &Read, machine: &str, thread: &str, revision: u64) -> El {
    let at = (machine.to_owned(), thread.to_owned());
    let (of_key, of_row, of_height, of_older) = (at.clone(), at.clone(), at.clone(), at.clone());
    let older = read.view().map_or(Older::None, |view| view.older);
    let count = read.rows.len();
    let drawn = col()
        .key("rows")
        .role("log")
        .label("Conversation of the thread")
        .w_full()
        .px(INSET)
        .pb(16.0)
        .selection_group(true)
        .growth(GrowthSpec::default())
        .virtual_rows(
            count,
            80.0,
            move |app: &App, index| {
                let read = app
                    .main()
                    .and_then(|main| main.linked(&of_key.0, &of_key.1));
                let row = read.and_then(|read| read.rows.get(index));
                row.map_or("", Row::key).into()
            },
            broadcast_view::rows(move |app: &App, index| {
                let Some(main) = app.main() else { return el() };
                let Some(read) = main.linked(&of_row.0, &of_row.1) else {
                    return el();
                };
                let Some(line) = read.rows.get(index) else {
                    return el();
                };
                let tight = read.rows.get(index + 1).is_some_and(|next| match next {
                    Row::Item(item) => crate::rows::is_step(item),
                    Row::Group { .. } | Row::Live { .. } => true,
                    _ => false,
                });
                let aside = main.linked_aside(read, line);
                let now =
                    matches!(line, Row::Working { paused: None, .. }).then_some(app.now / 1_000);
                let deps = (
                    main.linked_revision(),
                    dark,
                    now,
                    main.code_blocks.version(),
                    main.pane(),
                    talia_native_client::time::hour12(),
                    broadcast_view::on(app),
                    app.look(dark).stamp,
                );
                // It is built when it is scrolled to, so the walk over the pane misses it.
                memo(line.key(), deps, || {
                    let look = app.look(dark);
                    let open = main.open.contains(line.key());
                    let row = rows::view(app, main, look, dark, read, line, &aside, open, tight);
                    broadcast_view::shown(app, pane_view::own(main.pane(), row))
                })
            }),
        )
        .virtual_rows_version(revision)
        .virtual_row_estimates(move |app: &App, index| {
            let read = app.main()?.linked(&of_height.0, &of_height.1)?;
            Some(thread::estimate(read.rows.get(index)?))
        })
        .on_visible_rows(move |app: &mut App, visible| {
            let asks = matches!(older, Older::More);
            if visible.start != 0 || !asks {
                return false;
            }
            let Some(main) = app.main_mut() else {
                return false;
            };
            main.load_older_linked(&of_older.0, &of_older.1);
            true
        });
    col()
        .key("linked-timeline")
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: true })
        .scroll_anchor_off_top()
        .child(drawn)
}
