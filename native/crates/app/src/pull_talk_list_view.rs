//! The list of a pull request's conversation around its cards: the heading with its counts, the
//! filter and the order, what is pinned on top, the ten newest, and the folded end.

use rune::{Align, El, Side, Tx, col, el, icon, row, text};
use talia_native_client::commits::pulls::Detail;
use talia_native_client::issues::ago;
use talia_native_client::pull_talk::Talk;
use talia_native_client::pull_talk_order::{self as order, Arranged, Filter, PAGE, Pinned};
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::menu::{self, Row};
use talia_native_parts::popover::At;

use crate::app::commits::pulls::Page;
use crate::app::{App, Main};
use crate::git_actions::pull::{card, heading, quiet, waiting};
use crate::left::{Left as _, Opener};
use crate::look::{Look, TINY, TINY_MEDIUM};
use crate::opened::menu_opened;
use crate::{icons, pane_view, pull_talk_view};

const FILTER: &str = "pull-talk-filter";
const BOTS: &str = "pull-talk-bots";

fn act(app: &mut App, change: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        change(main);
    }
}

/// A button that does something to the page it was drawn for.
fn press(
    look: &Look,
    key: &str,
    words: String,
    variant: Variant,
    page: &str,
    run: fn(&mut Main, &str),
) -> El {
    let page = page.to_owned();
    Button::new(words)
        .variant(variant)
        .size(Size::Xs)
        .build(look.paint())
        .on_press(move |app: &mut App| act(app, |main| run(main, &page)))
        .key(key.to_owned())
}

/// Which end of a list comes first, as one quiet button that turns it round. `what` is in the list.
pub(crate) fn order(look: &Look, newest: bool, key: &str, what: &str) -> El {
    let (words, other) = if newest {
        ("Newest first", "oldest")
    } else {
        ("Oldest first", "newest")
    };
    Button::new(words)
        .variant(Variant::GhostMuted)
        .size(Size::Xs)
        .build(look.paint())
        .key(key.to_owned())
        .label(format!("Show {other} {what} first"))
}

pub(crate) fn conversation(
    app_now: i64,
    look: &Look,
    main: &Main,
    page: &Page,
    detail: &Detail,
) -> El {
    let of = main.pull_key().unwrap_or_default();
    // A read that failed leaves what was read before, with why above it.
    let failed = page.said_error.clone().map(|error| {
        row()
            .key("pull-said-failed")
            .gap(8.0)
            .items_center()
            .flex_wrap()
            .child(
                quiet(look, error)
                    .color(look.failed)
                    .key("pull-said-error")
                    .min_w(0.0),
            )
            .child(
                Button::new("Retry")
                    .variant(Variant::Secondary)
                    .size(Size::Xs)
                    .build(look.paint())
                    .on_press(|app: &mut App| act(app, Main::refresh_pull))
                    .key("pull-talk-retry"),
            )
    });
    let arranged = page.talk.as_ref().map(|talk| main.pull_talk_arranged(talk));
    let body = match (&page.talk, &arranged) {
        (Some(talk), Some(arranged)) => {
            said(app_now, look, main, page, detail, talk, arranged, &of)
        }
        _ if failed.is_some() => col(),
        _ => col().child(waiting(look, "Loading comments…")),
    };
    // Counts of a read that failed or is not there say nothing.
    let counted = arranged.as_ref().filter(|_| failed.is_none());
    let filtered_out = arranged.as_ref().map_or(0, |one| one.filtered_out);
    card(look)
        .key("pull-conversation")
        .child(head(look, main, counted, filtered_out, &of))
        .children(failed)
        .child(body.key("pull-said"))
        .children(menu(look, main))
}

fn head(look: &Look, main: &Main, counted: Option<&Arranged>, hidden: usize, page: &str) -> El {
    let count = counted
        .map(|one| one.primary)
        .filter(|&count| count > 0)
        .map(|count| {
            text(count.to_string())
                .key("pull-talk-count")
                .font(TINY)
                .color(look.muted)
        });
    let facts = counted.map(|one| {
        let requests = (!one.pinned.is_empty()).then(|| {
            let count = one.pinned.len();
            let word = if count == 1 { "request" } else { "requests" };
            format!("{count} change {word}")
        });
        let unresolved = (one.unresolved > 0).then(|| format!("{} unresolved", one.unresolved));
        col().key("pull-talk-facts").items_end().children(
            [requests, unresolved]
                .into_iter()
                .flatten()
                .map(|fact| text(fact).font(TINY).color(look.muted)),
        )
    });
    let words = if hidden > 0 {
        format!("{hidden} hidden")
    } else {
        "Filter".to_owned()
    };
    let filter = Button::new(words)
        .variant(Variant::Ghost)
        .size(Size::Xs)
        .build(look.paint())
        .key(FILTER)
        .label("Filter comments")
        .opens_menu(
            main.pull_talk_menu(),
            "pull-talk-menu",
            |app, tx| {
                act(app, |main| {
                    main.toggle_pull_talk_menu();
                    if main.pull_talk_menu() {
                        menu_opened(tx, "pull-talk-menu", false);
                    }
                });
            },
            |app| act(app, Main::close_pull_talk_menu),
        );
    let newest = main.pull_talk_newest_first();
    let of = page.to_owned();
    let order =
        order(look, newest, "pull-talk-order", "comments").on_press(move |app: &mut App| {
            act(app, |main| main.toggle_pull_talk_order(&of));
        });
    row()
        .key("pull-talk-head")
        .gap(6.0)
        .items_center()
        .flex_wrap()
        .child(heading(look, "Conversation"))
        .children(count)
        .child(el().grow(1.0))
        .children(facts)
        .child(pane_view::opens(main, FILTER, filter))
        .child(order)
}

/// The filter's list, and what closes it on a press beside it.
fn menu(look: &Look, main: &Main) -> Vec<El> {
    if !main.pull_talk_menu() || !main.is_front() {
        return Vec::new();
    }
    let filter = main.pull_talk_filter();
    let choice = |key: &str, words: &str, on: bool, set: Filter| {
        Row::check(words, on)
            .build(look.paint())
            .key(key.to_owned())
            .on_press(move |app: &mut App| act(app, |main| main.set_pull_talk_filter(set)))
    };
    let bots = choice(
        BOTS,
        "Bot comments",
        filter.bots,
        Filter {
            bots: !filter.bots,
            ..filter
        },
    );
    let resolved = choice(
        "pull-talk-resolved",
        "Resolved or dismissed",
        filter.resolved,
        Filter {
            resolved: !filter.resolved,
            ..filter
        },
    );
    let scrim = crate::floats::scrim(
        "pull-talk-scrim",
        pane_view::way_back(main, FILTER),
        |app: &mut App| act(app, Main::close_pull_talk_menu),
    );
    let at = At {
        anchor: pane_view::way_back(main, FILTER).into(),
        side: Side::Bottom,
        align: Align::End,
    };
    let rows = [menu::heading(look.paint(), "Show"), bots, resolved];
    let list = menu::menu::<App>(look.paint(), at, 200.0, rows)
        .key("pull-talk-menu")
        .label("Filter comments")
        .w(220.0)
        .closes_to(
            |app: &mut App| act(app, Main::close_pull_talk_menu),
            Opener::pane(FILTER),
        );
    vec![scrim, list]
}

#[allow(clippy::too_many_arguments)]
fn said(
    now: i64,
    look: &Look,
    main: &Main,
    page: &Page,
    detail: &Detail,
    talk: &Talk,
    arranged: &Arranged,
    of: &str,
) -> El {
    let linked = main.pull_talk_linked();
    let anchor = linked
        .as_ref()
        .map(|one| order::resolve_anchor(talk, &one.anchor));
    let one = |index: usize| {
        let item = &talk.items[index];
        let drawn = pull_talk_view::item(look, main, detail, item, index);
        let named = anchor.as_deref().is_some_and(|anchor| {
            order::comments(item)
                .iter()
                .any(|one| order::anchor_matches(anchor, one.url.as_deref()))
        });
        let id = order::id(item);
        let id = if id.is_empty() {
            index.to_string()
        } else {
            id.to_owned()
        };
        match linked.as_ref().filter(|_| named) {
            Some(linked) => outlined(look, main, drawn, &id, linked.count),
            None => col().child(drawn),
        }
        // By what it is of, so that a change of order or filter moves it, fields and all.
        .key(format!("talk:{id}"))
    };
    let mut list = col().gap(10.0);
    if talk.truncated {
        list = list.child(
            col()
                .key("pull-talk-partial")
                .radius(8.0)
                .border(1.0, look.waiting)
                .px(8.0)
                .py(6.0)
                .child(quiet(look, order::partial_words(arranged.loaded))),
        );
    }
    let missing = anchor
        .as_deref()
        .is_some_and(|anchor| !order::has_anchor(talk, anchor));
    if missing && !page.reading {
        list = list.child(
            quiet(
                look,
                "The linked item is not in the loaded activity.".to_owned(),
            )
            .role("status")
            .key("pull-talk-missing"),
        );
    }
    if talk.items.is_empty() {
        return list.child(quiet(look, "No comments yet.".to_owned()).key("pull-talk-none"));
    }
    for pinned in &arranged.pinned {
        let id = order::id(&talk.items[pinned.item]);
        list = list.child(
            col()
                .key(format!("talk-pinned:{id}"))
                .gap(4.0)
                .child(one(pinned.item))
                .children(below(now, look, pinned)),
        );
    }
    list = list.children(arranged.open.iter().map(|&index| one(index)));
    if arranged.nothing_left {
        let words = order::nothing_left_words(arranged.filtered_out);
        list = list.child(quiet(look, words).key("pull-talk-all-hidden"));
    }
    let newest = main.pull_talk_newest_first();
    let more = (arranged.hidden > 0).then(|| {
        press(
            look,
            "pull-talk-more",
            order::more_words(arranged.hidden),
            Variant::Secondary,
            of,
            Main::more_pull_talk,
        )
        .w_full()
    });
    let (before, after) = if newest { (None, more) } else { (more, None) };
    list = list
        .children(before)
        .children(arranged.recent.iter().map(|&index| one(index)))
        .children(after);
    if main.pull_talk_extended() {
        list = list.child(
            press(
                look,
                "pull-talk-fewer",
                format!("Show only {PAGE} recent conversations"),
                Variant::Ghost,
                of,
                Main::fewer_pull_talk,
            )
            .w_full(),
        );
    }
    if let Some(fold) = &arranged.fold {
        let open = main.pull_talk_fold_open();
        let spoke = fold.spoke();
        let named = if spoke.is_empty() {
            fold.label.clone()
        } else {
            format!("{}, {spoke}", fold.label)
        };
        let page = of.to_owned();
        let trigger = row()
            .key("pull-talk-fold")
            .role("button")
            .focusable(true)
            .label(named)
            .expanded(open)
            .gap(8.0)
            .items_center()
            .min_h(28.0)
            .px(12.0)
            .radius(8.0)
            .hover_fill(look.hover)
            .on_press(move |app: &mut App| act(app, |main| main.set_pull_talk_fold(&page, !open)))
            .child(text(fold.label.clone()).font(TINY_MEDIUM).color(look.muted))
            .child(
                text(spoke)
                    .font(TINY)
                    .color(look.faint)
                    .truncate()
                    .min_w(0.0)
                    .grow(1.0),
            )
            .child(
                icon(
                    if open {
                        &icons::CHEVRON_DOWN
                    } else {
                        &icons::CHEVRON
                    },
                    14.0,
                )
                .color(look.faint),
            );
        list = list.child(trigger);
        if open {
            let mut inside = col()
                .key("pull-talk-folded")
                .gap(6.0)
                .px(8.0)
                .children(fold.shown.iter().map(|&index| one(index)));
            if fold.hidden > 0 {
                inside = inside.child(
                    press(
                        look,
                        "pull-talk-folded-more",
                        order::more_folded_words(fold.hidden),
                        Variant::Secondary,
                        of,
                        Main::more_pull_folded,
                    )
                    .w_full(),
                );
            }
            list = list.child(inside);
        }
    }
    list
}

/// Under a pinned request for changes: what follows it, and whether the reviewer was asked again.
fn below(now: i64, look: &Look, pinned: &Pinned) -> Option<El> {
    let threads = (pinned.below > 0).then(|| {
        let word = if pinned.below == 1 {
            "thread"
        } else {
            "threads"
        };
        text(format!("↳ {} {word} below", pinned.below))
            .font(TINY)
            .color(look.muted)
    });
    let again = pinned.asked_again.as_deref().map(|when| {
        let when = ago(when, now);
        text(format!("Re-requested {when}"))
            .font(TINY)
            .color(look.muted)
    });
    (threads.is_some() || again.is_some()).then(|| {
        row()
            .key("pull-talk-below")
            .px(12.0)
            .gap(8.0)
            .children(threads)
            .child(el().grow(1.0))
            .children(again)
    })
}

/// The comment a followed link points at: outlined, scrolled to, and given the keyboard unless
/// something is being written.
fn outlined(look: &Look, main: &Main, drawn: El, id: &str, count: u64) -> El {
    let key = format!("pull-linked:{id}:{}", main.pane_key());
    let writing = main.pull_replying().is_some() || main.pull_rewriting().is_some();
    let to = key.clone();
    let reveal = el().key(format!("pull-reveal:{count}")).h(0.0).on_mount(
        move |app: &mut App, tx: &mut Tx| {
            tx.scroll_into_view(to.clone());
            if let Some(main) = app.main().filter(|_| !writing) {
                pane_view::focus(main, tx, &to);
            }
        },
    );
    col().child(
        col()
            .key(key)
            .focusable(true)
            .label("Linked comment")
            .radius(10.0)
            .border(1.0, look.link)
            .child(drawn)
            .child(reveal),
    )
}
