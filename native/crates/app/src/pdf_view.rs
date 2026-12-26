//! A PDF in the file view, as the web app's (`PdfViewer.tsx`): the page number, zoom, the pages
//! under each other, search, and text that is marked by dragging and copied.

use rune::{
    Color, El, Key, KeyEvent, Phase, ScrollPos, SurfaceFit, TextEdit, Tx, col, el, hex, icon, row,
    text,
};
use rune_kit::TextInput;
use talia_native_client::pdf;
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::pdf::{Find, Open, Spot, Status, WAKE};
use crate::app::{App, Main, PaneId};
use crate::icons;
use crate::look::{Look, SMALL, TINY};
use crate::pane_view;

/// The room the pages scroll in.
const PAGES: &str = "pdf-pages";
/// The key of the find field.
pub const FIND: &str = "pdf-find";
const PASSWORD: &str = "pdf-password";

/// Over paper, which is white in both themes: what a search found, what was dragged over, and the
/// words about a page that could not be drawn.
const FOUND: &str = "#facc15";
const MARKED: &str = "#2563eb";
const INK: &str = "#6b6b6b";

/// The key of the pages of the pane that is worked for: another pane has its own.
pub(crate) fn pages_key(main: &Main) -> String {
    format!("{PAGES}:{}", main.place())
}

fn colour(of: &str) -> Color {
    // Only the literals above come here.
    hex(of).unwrap_or(Color::BLACK)
}

/// The file view's part for the PDF at `path`.
pub(crate) fn view(app: &App, main: &Main, path: &str, dark: bool) -> El {
    let look = app.look(dark);
    match main.pdf(path) {
        Some(Status::Open(open)) => col()
            .key("pdf")
            .grow(1.0)
            .min_h(0.0)
            // Also when the keyboard is on a button or a page, as in the web app.
            .on_key(escape)
            .child(bar(look, open))
            .children((open.find.as_ref()).map(|find| find_bar(look, main.pane(), open, find)))
            .children(notes(look, open))
            .child(pages(main, open, path)),
        Some(Status::Failed { why, again }) => failed(look, why, *again),
        Some(Status::Locked { wrong, input, sent }) => {
            locked(look, main.pane(), *wrong, input, *sent)
        }
        _ => said(look, "Loading PDF\u{2026}"),
    }
}

/// Escape closes the search.
fn escape(app: &mut App, event: &KeyEvent, _: &mut Tx) -> bool {
    let open = app.main_mut().filter(|_| event.key == Key::Escape);
    open.is_some_and(Main::close_pdf_find)
}

fn said(look: &Look, words: &str) -> El {
    col()
        .key("pdf")
        .grow(1.0)
        .center()
        .px(16.0)
        .child(text(words).font(SMALL).color(look.muted).wrap())
}

/// Why the document cannot be shown, with another go where one may help.
fn failed(look: &Look, why: &str, again: bool) -> El {
    let button = again.then(|| {
        Button::new("Try again")
            .variant(Variant::Secondary)
            .size(Size::Xs)
            .build(look.paint())
            .on_press(|app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.pdf_retry();
                }
            })
            .key("pdf-retry")
    });
    said(look, why).gap(10.0).items_center().children(button)
}

fn unlock(app: &mut App) {
    if let Some(main) = app.main_mut() {
        main.pdf_unlock();
    }
}

fn locked(look: &Look, pane: PaneId, wrong: bool, input: &TextEdit, sent: bool) -> El {
    let words = if wrong {
        "Incorrect password. Try again."
    } else {
        "This file requires a password."
    };
    let field = TextInput::new(input)
        .label("File password")
        .width(None)
        // Not disabled: the keyboard stays for the next try.
        .read_only(sent)
        .on_edit(move |app: &mut App| app.text_in(pane, |pane| pane.pdf_password_input()))
        .on_submit(|app: &mut App, _: &mut Tx| unlock(app))
        .build(&look.kit)
        .key(PASSWORD);
    let button = Button::new("Unlock")
        .variant(Variant::Secondary)
        .size(Size::Xs)
        .build(look.paint())
        .on_press(|app: &mut App, tx: &mut Tx| {
            unlock(app);
            // As in the web app, where the field has it again after a wrong password.
            if let Some(main) = app.main_mut() {
                pane_view::focus(main, tx, PASSWORD);
            }
        })
        .key("pdf-unlock");
    col()
        .key("pdf")
        .grow(1.0)
        .center()
        .gap(10.0)
        .px(16.0)
        .child(
            text(words)
                .key("pdf-locked")
                .role(if wrong { "alert" } else { "status" })
                .font(SMALL)
                .color(look.text)
                .wrap(),
        )
        .child(
            row()
                .w_full()
                .max_w(320.0)
                .gap(8.0)
                .items_center()
                .child(col().grow(1.0).min_w(0.0).child(field))
                .child(button),
        )
}

/// Does something with the document of the pane that is worked for, and scrolls its pages to
/// where that says.
fn act(app: &mut App, tx: &mut Tx, what: impl FnOnce(&mut Main) -> Option<f32>) {
    let Some(main) = app.main_mut() else { return };
    if let Some(top) = what(main) {
        tx.scroll_to_y(pages_key(main), top);
    }
}

fn button(look: &Look, key: &'static str, label: &'static str, sign: El, on: bool) -> El {
    let one = el()
        .key(key)
        .role("button")
        .label(label)
        .h(24.0)
        .min_w(24.0)
        .px(4.0)
        .radius(6.0)
        .center()
        .child(sign);
    if on {
        one.focusable(true).hover_fill(look.hover)
    } else {
        one.aria_disabled(true).opacity(0.4)
    }
}

/// "1 / 3 pages", previous and next, zoom out, "Fit width" and zoom in.
fn bar(look: &Look, open: &Open) -> El {
    let (scale, _) = open.width();
    let current = open.current();
    let total = open.total;
    let noun = if total == 1 { "page" } else { "pages" };
    let counted = format!("{} / {total} {noun}", current + 1);
    let sign = |of| icon(of, 14.0).color(look.muted);
    let previous = button(
        look,
        "pdf-previous",
        "Previous page",
        sign(&icons::CHEVRON_UP),
        current > 0,
    )
    .on_press(move |app: &mut App, tx: &mut Tx| {
        act(app, tx, |main| main.pdf_go(current.saturating_sub(1)));
    });
    let next = button(
        look,
        "pdf-next",
        "Next page",
        sign(&icons::CHEVRON_DOWN),
        current + 1 < open.sizes.len(),
    )
    .on_press(move |app: &mut App, tx: &mut Tx| {
        act(app, tx, |main| main.pdf_go(current + 1));
    });
    let out = button(
        look,
        "pdf-zoom-out",
        "Zoom out",
        sign(&icons::MINUS),
        scale > pdf::MIN_ZOOM,
    )
    .on_press(|app: &mut App, tx: &mut Tx| act(app, tx, |main| main.pdf_zoom(Some(false))));
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a share of a page"
    )]
    let percent = (scale * 100.0).round() as u32;
    let words = if open.zoom.is_none() {
        "Fit width".to_owned()
    } else {
        format!("{percent}%")
    };
    let fit = button(
        look,
        "pdf-fit",
        "Fit width",
        text(words).font(TINY).color(look.muted),
        true,
    )
    .checked(open.zoom.is_none())
    .on_press(|app: &mut App, tx: &mut Tx| act(app, tx, |main| main.pdf_zoom(None)));
    let larger = button(
        look,
        "pdf-zoom-in",
        "Zoom in",
        sign(&icons::PLUS),
        scale < pdf::MAX_ZOOM,
    )
    .on_press(|app: &mut App, tx: &mut Tx| act(app, tx, |main| main.pdf_zoom(Some(true))));
    row()
        .key("pdf-bar")
        .h(34.0)
        .px(8.0)
        .gap(2.0)
        .items_center()
        .border_sides([0.0, 0.0, 1.0, 0.0], look.line)
        .child(
            text(counted)
                .key("pdf-count")
                .font(TINY)
                .color(look.muted)
                .grow(1.0)
                .truncate(),
        )
        .children([previous, next, out, fit, larger])
}

fn step(app: &mut App, back: bool, tx: &mut Tx) {
    act(app, tx, |main| main.pdf_step(back));
}

/// Return goes to the next page with a match, with Shift to the one before; Escape closes.
fn keys(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let mods = event.mods;
    if mods.alt {
        return false;
    }
    match &event.key {
        Key::Enter if !mods.cmd && !mods.ctrl => step(app, mods.shift, tx),
        Key::Command(letter) if letter.eq_ignore_ascii_case(&'g') => step(app, mods.shift, tx),
        Key::Escape => {
            if let Some(main) = app.main_mut() {
                main.close_pdf_find();
            }
        }
        _ => return false,
    }
    true
}

/// `chat.find` while a PDF is shown. False when none is open.
pub(crate) fn open_find(main: &mut Main, tx: &mut Tx) -> bool {
    if !main.open_pdf_find() {
        return false;
    }
    if let Some(edit) = main.pdf_find_input() {
        edit.set_selection(0, edit.text.len());
    }
    pane_view::focus(main, tx, FIND);
    true
}

fn find_bar(look: &Look, pane: PaneId, open: &Open, find: &Find) -> El {
    let field = TextInput::new(&find.input)
        .label("Find in PDF")
        .placeholder("Find in PDF")
        .width(None)
        .height(26.0)
        .text_style(SMALL)
        .on_change(|app: &mut App, tx: &mut Tx| {
            let now = app.time();
            let due = app.main_mut().and_then(|main| main.pdf_find_changed(now));
            if let Some(due) = due {
                tx.wake_at_unix_key(WAKE, due);
            }
        })
        .on_edit(move |app: &mut App| app.text_in(pane, |pane| pane.pdf_find_input()))
        .build(&look.kit)
        .key(FIND)
        .radius(7.0)
        .on_key_preview(keys);
    let count = find.pages.len();
    let words = if find.input.text.trim().is_empty() || open.search_is_refused() {
        String::new()
    } else if count == 0 && !open.searched() {
        "Searching\u{2026}".to_owned()
    } else {
        format!("{}/{count}", if count == 0 { 0 } else { find.current + 1 })
    };
    let next = button(
        look,
        "pdf-find-next",
        "Next matching page",
        icon(&icons::CHEVRON_DOWN, 14.0).color(look.muted),
        count > 0,
    )
    .on_press(|app: &mut App, tx: &mut Tx| step(app, false, tx));
    let close = button(
        look,
        "pdf-find-close",
        "Close find",
        icon(&icons::CLOSE, 14.0).color(look.muted),
        true,
    )
    .on_press(|app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.close_pdf_find();
        }
    });
    row()
        .key("pdf-find-bar")
        .role("search")
        .px(8.0)
        .py(5.0)
        .gap(2.0)
        .items_center()
        .child(col().grow(1.0).min_w(0.0).child(field))
        .child(
            text(words)
                .key("pdf-find-count")
                .font(TINY)
                .color(look.muted)
                .mx(4.0),
        )
        .child(next)
        .child(close)
}

fn notes(look: &Look, open: &Open) -> Vec<El> {
    let note = |key: &'static str, words: &str| {
        col()
            .key(key)
            .px(12.0)
            .py(4.0)
            .child(text(words).font(TINY).color(look.muted).wrap())
    };
    let mut notes = Vec::new();
    if open.total > open.sizes.len() {
        notes.push(note(
            "pdf-limited",
            "Preview limited to 2,000 pages. Save this PDF to read it in full.",
        ));
    }
    if open.find.is_some() && open.search_is_refused() {
        notes.push(note(
            "pdf-unsearchable",
            "This PDF has too much text to search. Save it to search in another app.",
        ));
    }
    notes
}

/// The parts of a run that are lit, over the page: from the character `from` to `to`.
fn lit(
    run: &crate::pdf::wire::Run,
    from: usize,
    to: usize,
    scale: f32,
    colour: rune::Color,
) -> Option<El> {
    let last = run.xs.len().checked_sub(1)?;
    let (from, to) = (run.xs[from.min(last)], run.xs[to.min(last)]);
    let width = (to - from).abs() * scale;
    (width > 0.0).then(|| {
        el().absolute(from.min(to) * scale, run.top * scale)
            .size(width, (run.bottom - run.top) * scale)
            .fill(colour)
    })
}

/// What a page is marked with: the matches of the search, and what was dragged over.
fn marks(open: &Open, page: usize, scale: f32) -> Vec<El> {
    let mut marks = Vec::new();
    let Some(runs) = open.texts.get(&page) else {
        return marks;
    };
    if let Some(hits) = open.find.as_ref().and_then(|find| find.hits.get(&page)) {
        let yellow = colour(FOUND).alpha(0.35);
        marks.extend(
            runs.iter()
                .zip(hits)
                .filter(|(_, hit)| **hit)
                .filter_map(|(run, _)| lit(run, 0, usize::MAX, scale, yellow)),
        );
    }
    if let Some((from, to)) = open.marked {
        let (from, to) = if from <= to { (from, to) } else { (to, from) };
        let blue = colour(MARKED).alpha(0.3);
        for (index, run) in runs.iter().enumerate() {
            let here = Spot {
                page,
                run: index,
                at: 0,
            };
            let after = Spot {
                page,
                run: index + 1,
                at: 0,
            };
            if after <= from || here > to {
                continue;
            }
            let start = if (page, index) == (from.page, from.run) {
                from.at
            } else {
                0
            };
            let end = if (page, index) == (to.page, to.run) {
                to.at
            } else {
                usize::MAX
            };
            marks.extend(lit(run, start, end, scale, blue));
        }
    }
    marks
}

/// ⌘C, or Ctrl+C: the marked words.
fn copy(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let command = event.mods.cmd || event.mods.ctrl;
    let Key::Command(letter) = event.key else {
        return false;
    };
    if !command || !letter.eq_ignore_ascii_case(&'c') {
        return false;
    }
    let Some(words) = app.main().and_then(Main::pdf_marked_words) else {
        return false;
    };
    tx.copy(words);
    true
}

/// Every page at its height, so that the scroll bar is true; only those around the view have
/// pixels.
fn pages(main: &Main, open: &Open, path: &str) -> El {
    let pane = main.pane();
    let (_, width) = open.width();
    #[expect(clippy::cast_possible_truncation, reason = "sizes of pages")]
    let width = width as f32;
    // Only the pages in view are marked: a document has up to 2,000.
    let shown = open.shown();
    let sheets = (open.sizes.iter().enumerate()).map(|(index, size)| {
        #[expect(clippy::cast_possible_truncation, reason = "sizes of pages")]
        let height = (f64::from(width) * open.ratios[index]) as f32;
        let scale = width / size.0;
        let label = format!("Page {}", index + 1);
        let sheet = el()
            .key(format!("pdf-page:{}", index + 1))
            .role("img")
            .label(label)
            .size(width, height)
            .fill(Color::WHITE)
            .on_drag(move |app: &mut App, drag, _: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.pdf_mark(
                        index,
                        drag.x / scale,
                        drag.y / scale,
                        drag.phase == Phase::Down,
                    );
                }
            });
        let picture = open.pages.get(&index).map(|page| {
            el().absolute(0.0, 0.0)
                .size(width, height)
                .pixels_fit(&page.pixels, SurfaceFit::Fill)
        });
        let failed = open.failed.contains(&index).then(|| {
            col().absolute(0.0, 0.0).size(width, height).center().child(
                text("This PDF page could not render.")
                    .font(SMALL)
                    .color(colour(INK))
                    .wrap(),
            )
        });
        sheet.children(picture).children(failed).children(
            (shown.contains(&index))
                .then(|| marks(open, index, scale))
                .into_iter()
                .flatten(),
        )
    });
    #[expect(clippy::cast_possible_truncation, reason = "sizes of pages")]
    let gap = pdf::PAGE_GAP as f32;
    col()
        .key(pages_key(main))
        .label(path)
        .focusable(true)
        .grow(1.0)
        .min_h(0.0)
        .scroll_xy()
        .on_key(copy)
        // The walk that gives handlers their pane does not reach this one.
        .on_scroll_offset_state(move |app: &mut App, at: ScrollPos, tx: &mut Tx| {
            pane_view::act_in(app, pane, |app| {
                act(app, tx, |main| {
                    main.pdf_viewed(at.viewport[0], at.viewport[1], at.offset[1])
                });
            });
        })
        .child(
            col()
                .min_w(width + 2.0 * gap)
                .w_full()
                .items_center()
                .gap(gap)
                .py(gap)
                .children(sheets),
        )
}
