//! An EPUB book in the File tab (`EpubViewer.tsx`): a chapter of it, the way to the others, and
//! the size of its text.

use rune::{El, ScrollPos, ScrollSpec, Tx, col, el, row, text};
use rune_kit::{Menu, MenuItem};
use talia_native_client::attached::bytes;
use talia_native_client::file_tools::epub::Line;
use talia_native_client::html::Page;
use talia_native_parts::button::{Button, IconButton, Size, Square, Variant};

use super::again;
use crate::app::file_tools::Key;
use crate::app::file_tools::book::{Open, Shown};
use crate::app::html::{Place, Spot};
use crate::app::{App, Main};
use crate::look::{Look, SMALL, TINY};
use crate::own_page_view::{Fit, frame};
use crate::pressed_words;
use crate::{html_view, icons, pane_view};

/// How tall a chapter stands before it is laid out.
const ROOM: f32 = 400.0;
/// Lines of the table of contents stand no further in than this many steps.
const DEEPEST: usize = 5;

/// The book of `key`: a folder and a path in it, or `("", id)` for a file of a message.
pub(super) fn view(look: &Look, main: &Main, key: &Key, dark: bool) -> El {
    match main.book_shown(key) {
        Shown::Loading => said(look, "Loading...".to_owned()),
        Shown::Guests => {
            let words =
                "A book can hide what is in it. It opens once you have let the message through.";
            said(look, words.to_owned())
        }
        Shown::Failed(told) => {
            let (of, still) = (key.clone(), key.clone());
            let press = move |main: &mut Main| main.book_again(&of);
            let offers = move |main: &Main| matches!(main.book_shown(&still), Shown::Failed(_));
            let again = again(look, &told, ("book-again", "book"), press, offers);
            said(look, told.words).children(again)
        }
        Shown::Refused { why, anyway } => {
            let refused = said(look, why.to_string());
            if !anyway {
                return refused;
            }
            let load = button(look, "book-anyway", "Load anyway", key, Main::book_anyway);
            refused.child(row().pt(8.0).child(load))
        }
        Shown::Open(open) => opened(look, main, key, &open, dark),
    }
}

fn said(look: &Look, words: String) -> El {
    col()
        .key("book-said")
        .grow(1.0)
        .center()
        .px(16.0)
        .child(text(words).font(SMALL).color(look.muted).wrap())
}

fn button(
    look: &Look,
    id: &'static str,
    words: &'static str,
    key: &Key,
    does: fn(&mut Main, &Key),
) -> El {
    let key = key.clone();
    pressed_words::act(words)
        .build(look.paint())
        .key(id)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                does(main, &key);
            }
        })
}

/// A button of the bar that does nothing while it is not `on`.
fn sign(
    look: &Look,
    (id, name, sign): (&'static str, &'static str, &'static rune::Icon),
    on: bool,
    key: &Key,
    does: impl Fn(&mut Main, &Key) + 'static,
) -> El {
    let key = key.clone();
    IconButton::new(sign, name)
        .size(Square::Xs)
        .unavailable(!on)
        .build(look.paint())
        .key(id)
        .on_press(move |app: &mut App| {
            if on && let Some(main) = app.main_mut() {
                does(main, &key);
            }
        })
}

fn opened(look: &Look, main: &Main, key: &Key, open: &Open<'_>, dark: bool) -> El {
    // The first line of the chapter in the table of contents: each has one.
    let mut lines = open.book.contents.iter();
    let line = lines.position(|line| line.chapter == open.chapter);
    let name = line.and_then(|line| open.book.contents.get(line));
    let name = name.map_or_else(String::new, |line| line.name.clone());
    // Where the table of contents is drawn when it is open.
    let mut layer = Vec::new();
    let head = head(look, main, key, open, line, &name, &mut layer);
    let count = format!(
        "Chapter {} of {} \u{b7} {}",
        open.chapter + 1,
        open.book.chapters.len(),
        bytes(open.bytes)
    );
    col()
        .key("book")
        .grow(1.0)
        .min_h(0.0)
        .child(head)
        .child(el().key("book-head-line").h(1.0).fill(look.line))
        .child(
            col()
                .key("book-count")
                .role("status")
                .px(12.0)
                .py(6.0)
                .child(text(count).font(TINY).color(look.muted).wrap()),
        )
        .child(el().key("book-line").h(1.0).fill(look.line))
        .child(chapter(look, main, key, open, name, dark))
        .children(layer)
}

/// The way to the other chapters, and the size of the text.
fn head(
    look: &Look,
    main: &Main,
    key: &Key,
    open: &Open<'_>,
    line: Option<usize>,
    name: &str,
    layer: &mut Vec<El>,
) -> El {
    let (at, last) = (open.chapter, open.book.chapters.len() - 1);
    let mut bar = row()
        .key("book-head")
        .role("toolbar")
        .label("Book")
        .h(36.0)
        .px(8.0)
        .gap(4.0)
        .items_center();
    if last > 0 {
        let before = ("book-before", "Previous chapter", &icons::CHEVRON_LEFT);
        let after = ("book-after", "Next chapter", &icons::CHEVRON);
        bar = bar
            .child(sign(look, before, at > 0, key, move |main, key| {
                main.turn_book(key, at.saturating_sub(1), None);
            }))
            .child(sign(look, after, at < last, key, move |main, key| {
                main.turn_book(key, at + 1, None);
            }));
    }
    let menu = contents(look, main, key, open, line, name);
    bar = bar.child(
        row()
            .grow(1.0)
            .min_w(0.0)
            // The menu puts its button into a row of its own, which has to give way too.
            .child(menu.build(&look.kit, layer).shrink().min_w(0.0)),
    );
    let sized = |larger| move |main: &mut Main, key: &Key| main.size_book(key, larger);
    let smaller = ("book-smaller", "Smaller text", &icons::MINUS);
    let larger = ("book-larger", "Larger text", &icons::PLUS);
    let is_other = open.size != 100;
    let of = key.clone();
    let reset = Button::new(format!("{}%", open.size))
        .variant(Variant::Ghost)
        .size(Size::Xs)
        .unavailable(!is_other)
        .build(look.paint())
        .key("book-size")
        .label("Reset text size")
        .on_press(move |app: &mut App| {
            if is_other && let Some(main) = app.main_mut() {
                main.size_book(&of, None);
            }
        });
    // The pages of a picture book are as wide as the panel.
    if !(open.smaller || open.larger) {
        return bar;
    }
    bar.child(sign(look, smaller, open.smaller, key, sized(Some(false))))
        .child(reset)
        .child(sign(look, larger, open.larger, key, sized(Some(true))))
}

/// A line of the table of contents, further in the more lines it stands under.
fn indented(line: &Line) -> String {
    let steps = "\u{2003}".repeat(line.depth.min(DEEPEST));
    format!("{steps}{}", line.name)
}

fn contents(
    look: &Look,
    main: &Main,
    key: &Key,
    open: &Open<'_>,
    line: Option<usize>,
    name: &str,
) -> Menu {
    let trigger = Button::new(name.to_owned())
        .variant(Variant::Ghost)
        .size(Size::Xs)
        .trailing(&icons::CHEVRON_DOWN)
        .build(look.paint())
        .label("Table of contents")
        .shrink()
        .min_w(0.0);
    let (toggled, closed) = (key.clone(), key.clone());
    let picking = open.picking;
    let mut menu = Menu::new(pane_view::way_back(main, "book-contents"))
        .label("Table of contents")
        .trigger(trigger)
        .open(picking)
        .on_toggle(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.pick_chapter(&toggled, !picking);
            }
        })
        .on_close(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.pick_chapter(&closed, false);
            }
        });
    // There may be thousands: they are made only to be seen.
    let lines = open.book.contents.iter().filter(|_| picking);
    for (index, one) in lines.enumerate() {
        let of = key.clone();
        let (chapter, anchor) = (one.chapter, one.anchor.clone());
        let item = MenuItem::new(indented(one))
            .key(format!("chapter:{index}"))
            .radio(Some(index) == line)
            .on_select(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.turn_book(&of, chapter, anchor.clone());
                }
            });
        menu = menu.item(item);
    }
    menu
}

/// The chapter, which scrolls.
fn chapter(look: &Look, main: &Main, key: &Key, open: &Open<'_>, title: String, dark: bool) -> El {
    let (page, width) = match &open.page {
        Ok(page) => page,
        Err(why) => return said(look, why.to_string()),
    };
    if main.html.own.failed(page).is_some() {
        let again = button(look, "book-redraw", "Try again", key, Main::chapter_again);
        return said(look, "This chapter could not be drawn.".to_owned())
            .child(row().pt(8.0).child(again));
    }
    let pane = main.pane();
    let spot = Spot {
        pane,
        place: Place::File,
    };
    let page = Page {
        attachment: page.clone(),
        title,
        height: 0,
        heights: Vec::new(),
        thread: String::new(),
    };
    let fit = width.map_or(Fit::Sized(open.size), Fit::Fixed);
    // Each book has one of its own: another one is not where this one is.
    let scroller = pane_view::way_back(main, &format!("{}-scroll", page.attachment));
    // It is there for as long as the panel is to go somewhere, and takes it there.
    let goes = open.scroll.map(|(number, down)| {
        let (of, scroller) = (key.clone(), scroller.clone());
        el().key(format!("book-goes-{number}"))
            .absolute(0.0, 0.0)
            .size(1.0, 1.0)
            .on_layout_tx(move |app: &mut App, _: [f32; 4], tx: &mut Tx| {
                tx.scroll_to_y(scroller.clone(), down);
                pane_view::act_in(app, pane, |app| {
                    if let Some(main) = app.main_mut() {
                        main.book_scrolled(&of, number);
                    }
                });
            })
    });
    let (of, left) = (key.clone(), key.clone());
    let drawn = frame(look, &page, spot, &main.html, dark, ROOM, fit);
    let lacks = html_view::lacks(look, &page, &main.html);
    let room = col()
        .key(scroller)
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .on_scroll_offset_state(move |app: &mut App, at: ScrollPos, tx: &mut Tx| {
            // Where the reader is is only remembered.
            tx.live_only();
            // Hidden by the tree of a narrow pane.
            if at.viewport[1] <= 0.0 {
                return;
            }
            let tall = (at.max[1] + at.viewport[1]).max(1.0);
            // The walk that gives handlers their pane does not reach this one.
            pane_view::act_in(app, pane, |app| {
                if let Some(main) = app.main_mut() {
                    main.book_moved(&of, at.offset[1] / tall);
                }
            });
        })
        .on_unmount(move |app: &mut App, _: &mut Tx| {
            pane_view::act_in(app, pane, |app| {
                if let Some(main) = app.main_mut() {
                    main.book_left(&left);
                }
            });
        })
        .child(col().w_full().child(drawn).children(goes));
    col()
        .key("book-chapter")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(room)
        .children(lacks.map(|lacks| lacks.px(12.0).pb(8.0)))
}
