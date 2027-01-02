//! A PDF in the file view, as the web app's (`PdfViewer.tsx`): the page number, zoom, the pages
//! under each other, search, and text that is marked by dragging and copied. The slides of a
//! presentation are shown in the same way, each with its notes under it (`office/Presentation.tsx`),
//! and so are the pages of a Word document (`office/WordDocument.tsx`).

use rune::{
    Color, El, Icon, Key, KeyEvent, Phase, ScrollPos, SurfaceFit, TextEdit, Tx, col, el, hex, row,
    text,
};
use rune_kit::TextInput;
use talia_native_client::approval_text;
use talia_native_client::pdf;
use talia_native_office::slides::Slide;
use talia_native_parts::button::{Button, IconButton, Size, Square, Variant};

use crate::app::pdf::{Find, Kind, Open, Spot, Status, WAKE, Words};
use crate::app::{App, Main, PaneId};
use crate::file_tools_view::again;
use crate::icons;
use crate::late::Told;
use crate::look::{Look, SMALL, TINY};
use crate::pane_view;
use crate::pressed_words;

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

/// The file view's part for the PDF, the presentation or the document at `path`, or of a message's file with this
/// id; `name` is what it is called.
pub(crate) fn view(app: &App, main: &Main, path: &str, name: &str, dark: bool) -> El {
    let look = app.look(dark);
    let words = main.pdf_kind().words();
    match main.pdf(path) {
        Some(Status::Open(open)) => col()
            .key("pdf")
            .grow(1.0)
            .min_h(0.0)
            // Also when the keyboard is on a button or a page, as in the web app.
            .on_key(any_key)
            .child(bar(look, open, words))
            .children(
                (open.find.as_ref()).map(|find| find_bar(look, main.pane(), open, find, words)),
            )
            .children(notes(look, main, open, words))
            .child(pages(look, main, open, name)),
        Some(Status::Failed { why, again, unread }) => {
            let told = match unread {
                Some(unread) => main.unread_told(words.name, unread),
                None if *again => Some(Told::broken(why)),
                None => Some(Told::plain(why)),
            };
            match told {
                Some(told) => failed(look, &told, words.name),
                None => said(look, words.loading),
            }
        }
        Some(Status::Locked { wrong, input, sent }) => {
            locked(look, main.pane(), *wrong, input, *sent)
        }
        Some(Status::TooLarge { anyway }) => {
            let load = anyway.then(|| {
                let load = button_of(look, "slides-anyway", "Load anyway", Main::office_anyway);
                row().pt(8.0).child(load)
            });
            said(look, words.too_large).children(load)
        }
        Some(Status::Refused(why)) => said(look, &why.to_string()),
        _ => said(look, words.loading),
    }
}

/// Escape closes the search. Page Up and Page Down go from slide to slide, or from page to page of
/// a document, where a whole one is seen, and so do the arrows to the side where there is nothing to
/// scroll to.
fn any_key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(main) = app.main_mut() else {
        return false;
    };
    if event.key == Key::Escape {
        return main.close_pdf_find();
    }
    let mods = event.mods;
    if mods.alt || mods.cmd || mods.ctrl || mods.logo || mods.shift {
        return false;
    }
    let Some(open) = main.pdf_shown().filter(|open| open.kind.is_office()) else {
        return false;
    };
    let [across, down] = open.fits();
    let across = across && open.find.is_none();
    let current = open.current();
    let to = match event.key {
        Key::PageUp if down => current.checked_sub(1),
        Key::PageDown if down => Some(current + 1),
        Key::Left if across => current.checked_sub(1),
        Key::Right if across => Some(current + 1),
        _ => None,
    };
    let Some(to) = to.filter(|to| *to < open.sizes.len()) else {
        return false;
    };
    act(app, tx, |main| main.pdf_go(to));
    true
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
fn failed(look: &Look, told: &Told, kind: &'static str) -> El {
    let offers = |main: &Main| main.is_pdf_failed();
    let button = again(look, told, ("pdf-retry", kind), Main::pdf_retry, offers);
    said(look, &told.words).items_center().children(button)
}

fn button_of(look: &Look, key: &'static str, words: &'static str, press: fn(&mut Main)) -> El {
    pressed_words::act(words)
        .build(look.paint())
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                press(main);
            }
        })
        .key(key)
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
    let button = pressed_words::act("Unlock")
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

fn button(
    look: &Look,
    key: &'static str,
    label: &'static str,
    sign: &'static Icon,
    on: bool,
) -> El {
    IconButton::new(sign, label)
        .size(Square::Xs)
        .icon_size(14.0)
        .disabled(!on)
        .build(look.paint())
        .key(key)
}

/// "1 / 3 pages", previous and next, zoom out, "Fit width" and zoom in.
fn bar(look: &Look, open: &Open, words: &Words) -> El {
    let (scale, _) = open.width();
    let current = open.current();
    let total = open.total;
    let noun = words.parts[usize::from(total != 1)];
    let counted = format!("{} / {total} {noun}", current + 1);
    let previous = button(
        look,
        "pdf-previous",
        words.previous,
        &icons::CHEVRON_UP,
        current > 0,
    )
    .on_press(move |app: &mut App, tx: &mut Tx| {
        act(app, tx, |main| main.pdf_go(current.saturating_sub(1)));
    });
    let next = button(
        look,
        "pdf-next",
        words.next,
        &icons::CHEVRON_DOWN,
        current + 1 < open.sizes.len(),
    )
    .on_press(move |app: &mut App, tx: &mut Tx| {
        act(app, tx, |main| main.pdf_go(current + 1));
    });
    let out = button(
        look,
        "pdf-zoom-out",
        "Zoom out",
        &icons::MINUS,
        scale > pdf::MIN_ZOOM,
    )
    .on_press(|app: &mut App, tx: &mut Tx| act(app, tx, |main| main.pdf_zoom(Some(false))));
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a share of a page"
    )]
    let percent = (scale * 100.0).round() as u32;
    let shown = if open.zoom.is_none() {
        "Fit width".to_owned()
    } else {
        format!("{percent}%")
    };
    let fit = Button::new(shown)
        .size(Size::Xs)
        .variant(Variant::GhostMuted)
        .build(look.paint())
        .key("pdf-fit")
        .label("Fit width")
        .checked(open.zoom.is_none())
        .on_press(|app: &mut App, tx: &mut Tx| act(app, tx, |main| main.pdf_zoom(None)));
    let larger = button(
        look,
        "pdf-zoom-in",
        "Zoom in",
        &icons::PLUS,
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

fn find_bar(look: &Look, pane: PaneId, open: &Open, find: &Find, words: &Words) -> El {
    let field = TextInput::new(&find.input)
        .label(words.find)
        .placeholder(words.find)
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
        if open.kind == Kind::Slides {
            "Next matching slide"
        } else {
            "Next matching page"
        },
        &icons::CHEVRON_DOWN,
        count > 0,
    )
    .on_press(|app: &mut App, tx: &mut Tx| step(app, false, tx));
    let close = button(look, "pdf-find-close", "Close find", &icons::CLOSE, true).on_press(
        |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_pdf_find();
            }
        },
    );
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

fn notes(look: &Look, main: &Main, open: &Open, words: &Words) -> Vec<El> {
    let note = |key: &'static str, words: &str| {
        col()
            .key(key)
            .px(12.0)
            .py(4.0)
            .child(text(words).font(TINY).color(look.muted).wrap())
    };
    let mut notes = Vec::new();
    if open.total > open.sizes.len() {
        let said = match open.kind {
            Kind::Document => "Preview limited to 1,000 pages.",
            _ => "Preview limited to 2,000 pages. Save this PDF to read it in full.",
        };
        notes.push(note("pdf-limited", said));
    }
    if open.is_cut {
        notes.push(note(
            "document-cut",
            "Preview limited. Save it or open it in another app to read the full document.",
        ));
    }
    if open.find.is_some() && open.search_is_refused() {
        notes.push(note("pdf-unsearchable", words.unsearchable));
    }
    if main.judges_shown_office() {
        let said = match open.kind {
            Kind::Document => "Characters that cannot be seen are not marked in the pages.",
            _ => "Characters that cannot be seen are not marked in the slides.",
        };
        notes.push(note("slides-judged", said));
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

/// The words under a slide: that it is left out when the presentation is given, and what the speaker
/// has written down.
fn caption(look: &Look, main: &Main, index: usize, slide: &Slide, width: f32) -> El {
    let pane = main.pane();
    let words = |words: String| text(words).font(SMALL).color(look.muted).wrap();
    let hidden = { slide.is_hidden }.then(|| words("Hidden slide".to_owned()));
    let notes = (!slide.notes.is_empty()).then(|| {
        let notes = if main.judges_shown_office() {
            approval_text::named(&slide.notes)
        } else {
            slide.notes.clone()
        };
        words(notes)
            .key(format!("slide-notes:{}", index + 1))
            .role("note")
            .label("Speaker notes")
            .selectable(true)
    });
    col()
        .key(format!("slide-below:{}", index + 1))
        .w(width)
        .gap(4.0)
        .pt(8.0)
        .on_layout_tx(move |app: &mut App, [_, _, _, height], tx: &mut Tx| {
            // The walk that gives handlers their pane does not reach this one.
            let is_moved = pane_view::act_in(app, pane, |app| {
                let main = app.main_mut()?;
                let top = main.slide_below(index, height)?;
                tx.scroll_to_y(pages_key(main), top);
                Some(())
            });
            if is_moved.is_none() {
                tx.live_only();
            }
        })
        // What is copied is what was marked last.
        .on_any_press(move |app: &mut App, _, at, _: &mut Tx| {
            // It hears of every press in the window.
            if !(0.0..=at.w).contains(&at.x) || !(0.0..=at.h).contains(&at.y) {
                return;
            }
            pane_view::act_in(app, pane, |app| {
                if let Some(main) = app.main_mut() {
                    main.pdf_unmark();
                }
            });
        })
        .children(hidden)
        .children(notes)
}

/// Every page at its height, so that the scroll bar is true; only those around the view have
/// pixels.
fn pages(look: &Look, main: &Main, open: &Open, name: &str) -> El {
    let words = open.kind.words();
    let pane = main.pane();
    let (_, width) = open.width();
    #[expect(clippy::cast_possible_truncation, reason = "sizes of pages")]
    let width = width as f32;
    #[expect(clippy::cast_possible_truncation, reason = "sizes of pages")]
    let gap = pdf::PAGE_GAP as f32;
    // The words under a slide are as wide as it is, but not wider than the view, nor so narrow that
    // they cannot be read.
    let most = (open.view.0 - 2.0 * gap).max(1.0);
    let least = most.min(280.0);
    // Only the pages in view are marked: a document has up to 2,000.
    let shown = open.shown();
    let sheets = (open.sizes.iter().enumerate()).map(|(index, size)| {
        #[expect(clippy::cast_possible_truncation, reason = "sizes of pages")]
        let height = (f64::from(width) * open.ratios[index]) as f32;
        let scale = width / size.0;
        let label = format!("{} {}", words.part, index + 1);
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
        let slide = open.slides.get(index);
        let picture = open.pages.get(&index).map(|page| {
            let picture = el()
                .absolute(0.0, 0.0)
                .size(width, height)
                .pixels_fit(&page.pixels, SurfaceFit::Fill);
            if slide.is_some_and(|slide| slide.is_hidden) {
                picture.opacity(0.5)
            } else {
                picture
            }
        });
        let failed = open.failed.contains(&index).then(|| {
            col()
                .absolute(0.0, 0.0)
                .size(width, height)
                .center()
                .child(text(words.undrawn).font(SMALL).color(colour(INK)).wrap())
        });
        let sheet = sheet.children(picture).children(failed).children(
            (shown.contains(&index))
                .then(|| marks(open, index, scale))
                .into_iter()
                .flatten(),
        );
        // Before the view has a width they would be laid out letter under letter.
        let is_laid_out = open.view.0 > 0.0;
        match slide.filter(|slide| is_laid_out && (slide.is_hidden || !slide.notes.is_empty())) {
            Some(slide) => {
                let below = caption(look, main, index, slide, width.clamp(least, most));
                col().items_center().child(sheet).child(below)
            }
            None => sheet,
        }
    });
    col()
        .key(pages_key(main))
        .label(name)
        .focusable(true)
        .grow(1.0)
        .min_h(0.0)
        .scroll_xy()
        .on_key(copy)
        // The walk that gives handlers their pane does not reach this one.
        .on_scroll_offset_state(move |app: &mut App, at: ScrollPos, tx: &mut Tx| {
            pane_view::act_in(app, pane, |app| {
                act(app, tx, |main| {
                    main.pdf_viewed(at.viewport[0], at.viewport[1], at.offset[1], at.source)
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
