//! An open file: its lines, the find field over them, and the buttons that wrap, copy and save it.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use rune::{
    Color, El, GrowthSpec, Key, KeyEvent, ScrollSpec, Span, TextEdit, Tx, col, el, rich_shared,
    row, text,
};
use rune_kit::TextInput;
use rune_kit::syntax::{Highlighter, SyntaxTheme, lang_for_path};
use talia_native_client::file_look::{self, Match, Query};
use talia_native_client::file_tools::{self, Form};

use super::button;
use crate::app::browse::file::COPIED;
use crate::app::{App, Main, Screen};
use crate::broadcast_view;
use crate::file_view::{SCROLL, line_key};
use crate::icons;
use crate::look::{Look, SMALL, TINY, TINY_MEDIUM};
use crate::pane_view;
use crate::select_all::SelectAll as _;

/// The key of the find field.
pub const FIELD: &str = "file-find";

/// The width of a character of the code's face, about.
const CHARACTER: f32 = 7.9;

fn edit<'a>(app: &'a mut App, file: &(String, String)) -> &'a mut TextEdit {
    let field = match &mut app.screen {
        Screen::Main(main) => main.file_find_of(file),
        Screen::Pairing(_) => None,
    };
    field.unwrap_or(&mut app.nowhere)
}

/// Brings the line of the current match into sight.
fn show(app: &mut App, tx: &mut Tx, line: Option<u32>) {
    let Some(line) = line else {
        return;
    };
    let Some(main) = app.main_mut() else {
        return;
    };
    if main.show_match_in_editor() {
        main.scroll_editor(tx);
    } else {
        tx.scroll_center_in(main.pane_key(), line_key(line));
    }
}

fn typed(app: &mut App, tx: &mut Tx) {
    let line = app
        .main_mut()
        .and_then(|main| main.file_find_changed(|_| {}));
    show(app, tx, line);
}

fn step(app: &mut App, back: bool, tx: &mut Tx) {
    let line = app.main_mut().and_then(|main| main.step_file_find(back));
    show(app, tx, line);
}

/// Return and ⌘G go to the next match, with Shift to the one before; Escape closes.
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
                main.close_file_find();
            }
        }
        _ => return false,
    }
    true
}

/// `chat.find`: the find field over the file that is shown, with what stands in it selected. False
/// when no file's lines are shown.
pub(crate) fn open(main: &mut Main, tx: &mut Tx) -> bool {
    if crate::pdf_view::open_find(main, tx) {
        return true;
    }
    if !main.open_file_find() {
        return false;
    }
    pane_view::focus(main, tx, FIELD);
    true
}

/// The row under the file's head, while the file is searched.
pub(crate) fn find_bar(look: &Look, main: &Main, path: &str) -> Option<El> {
    let find = main.file_find(path)?;
    let of = (main.project_folder()?, path.to_owned());
    let field = TextInput::new(&find.input)
        .label("Search")
        .placeholder("Search")
        .width(None)
        .height(26.0)
        .text_style(SMALL)
        .on_change(typed)
        .on_edit(move |app: &mut App| edit(app, &of))
        .build(&look.kit)
        .key(FIELD)
        .radius(7.0)
        .on_key_preview(keys);
    let switch = |key: &'static str, label: &'static str, sign: &'static str, on: bool, flip| {
        let flip: fn(&mut Query) = flip;
        let one = el()
            .key(key)
            .role("button")
            .focusable(true)
            .label(label)
            .checked(on)
            .h(24.0)
            .min_w(24.0)
            .px(3.0)
            .center()
            .radius(6.0)
            .hover_fill(look.hover)
            .child(
                text(sign)
                    .font(TINY_MEDIUM)
                    .color(if on { look.text } else { look.muted }),
            )
            .on_press(move |app: &mut App, tx: &mut Tx| {
                let line = app.main_mut().and_then(|main| main.file_find_changed(flip));
                show(app, tx, line);
                if let Some(main) = app.main() {
                    pane_view::focus(main, tx, FIELD);
                }
            });
        if on { one.fill(look.hover) } else { one }
    };
    let query = &find.query;
    let count = find.found.len();
    let words = if query.text.is_empty() {
        String::new()
    } else {
        file_look::counted(find.current, count)
    };
    let steps = [
        ("find-previous", "Previous", &icons::CHEVRON_UP, true),
        ("find-next", "Next", &icons::CHEVRON_DOWN, false),
    ]
    .map(|(key, label, sign, back)| {
        let one = button(look, key, label, sign);
        if count == 0 {
            return one.aria_disabled(true).opacity(0.4);
        }
        one.on_press(move |app: &mut App, tx: &mut Tx| step(app, back, tx))
    });
    let close = button(look, "find-close", "Close", &icons::CLOSE).on_press(|app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.close_file_find();
        }
    });
    Some(
        row()
            .key("find-bar")
            .role("search")
            .px(8.0)
            .pb(6.0)
            .gap(2.0)
            .items_center()
            .child(col().grow(1.0).min_w(0.0).child(field))
            .child(switch(
                "find-case",
                "Match Case",
                "Aa",
                query.case,
                |query| query.case = !query.case,
            ))
            .child(switch(
                "find-word",
                "Whole Word",
                "ab|",
                query.word,
                |query| query.word = !query.word,
            ))
            .child(switch("find-regex", "Regexp", ".*", query.regex, |query| {
                query.regex = !query.regex
            }))
            .child(
                text(words)
                    .key("find-count")
                    .font(TINY)
                    .color(look.muted)
                    .mx(4.0),
            )
            .children(steps)
            .child(close),
    )
}

/// The colours of a file's lines, and how long its longest is.
struct Painted {
    lines: Vec<Rc<[Span]>>,
    widest: usize,
}

/// What [`painted`] made, and of what.
struct Kept {
    of: Arc<[String]>,
    path: String,
    /// The colours it was painted in.
    colours: SyntaxTheme,
    painted: Rc<Painted>,
}

/// More than Rune colours of a text: no line past this is handed to it.
const COLOURED: usize = 256 * 1024;

/// Lets go of what was painted of files that are not held anywhere else.
pub(crate) fn forget_painted() {
    PAINTED.with_borrow_mut(|kept| kept.retain(|one| Arc::strong_count(&one.of) > 1));
}

/// How many files are on the screen at once, at most: one more is coloured anew each time.
const KEPT: usize = 6;

thread_local! {
    /// The files that were coloured last: they are drawn far more often than they change.
    static PAINTED: RefCell<Vec<Kept>> = const { RefCell::new(Vec::new()) };
}

fn painted(path: &str, lines: &Arc<[String]>, look: &Look) -> Rc<Painted> {
    PAINTED.with_borrow_mut(|kept| {
        let colours = look.syntax_theme();
        let same =
            |one: &&Kept| Arc::ptr_eq(&one.of, lines) && one.path == path && one.colours == colours;
        if let Some(one) = kept.iter().find(same) {
            return Rc::clone(&one.painted);
        }
        // Of a large file only the beginning is coloured.
        let mut bytes = 0;
        let within = lines.iter().position(|line| {
            bytes += line.len() + 1;
            bytes > COLOURED
        });
        let head = &lines[..within.map_or(lines.len(), |at| at + 1)];
        let spans =
            Highlighter::builtin().shared_spans(lang_for_path(path), &head.join("\n"), &colours, 0);
        kept.retain(|one| Arc::strong_count(&one.of) > 1);
        let painted = Rc::new(Painted {
            lines: split(&spans, head),
            widest: lines
                .iter()
                .map(|line| line.chars().count())
                .max()
                .unwrap_or(0),
        });
        kept.truncate(KEPT - 1);
        kept.insert(
            0,
            Kept {
                of: Arc::clone(lines),
                path: path.to_owned(),
                colours,
                painted: Rc::clone(&painted),
            },
        );
        painted
    })
}

/// The colours of the joined lines, cut into those of each line.
fn split(spans: &[Span], lines: &[String]) -> Vec<Rc<[Span]>> {
    let mut at = 0;
    let mut first = 0;
    let mut all = Vec::with_capacity(lines.len());
    for line in lines {
        let start = u32::try_from(at).unwrap_or(u32::MAX);
        let end = u32::try_from(at + line.len()).unwrap_or(u32::MAX);
        while spans.get(first).is_some_and(|span| span.end <= start) {
            first += 1;
        }
        let mine = spans.get(first..).unwrap_or_default();
        let mine = mine.iter().take_while(|span| span.start < end).map(|span| {
            let mut span = span.clone();
            span.start = span.start.max(start) - start;
            span.end = span.end.min(end) - start;
            span
        });
        all.push(mine.collect());
        at += line.len() + 1;
    }
    all
}

/// The file's lines, numbered. Only those in sight are made.
pub(crate) fn listing(
    app: &App,
    main: &Main,
    path: &str,
    lines: Arc<[String]>,
    marked: Option<u32>,
    dark: bool,
) -> El {
    let look = app.look(dark);
    let painted = painted(path, &lines, look);
    let find = main.file_find(path);
    let found: Arc<[Match]> = find.map_or_else(|| Arc::new([]) as _, |one| Arc::clone(&one.found));
    let current = find.and_then(|one| one.current);
    let wrapped = !main.browse.file.unwrapped;
    let pane = main.pane();
    let count = lines.len();
    let digits = u8::try_from(count.to_string().len()).unwrap_or(9);
    let font = look.code_font;
    let (high, wider) = (font.line_height, font.size / 13.0);
    let gutter = f32::from(digits) * 8.0 * wider + 12.0;
    #[expect(clippy::cast_precision_loss, reason = "a line's length")]
    let long = painted.widest as f32 * CHARACTER * wider + gutter + 34.0;
    let rows = col()
        .key("lines")
        .role("list")
        .label("Lines of the file")
        .w_full()
        .pb(12.0)
        .one_selection("lines")
        .growth(GrowthSpec::default())
        .virtual_rows(
            count,
            high,
            |_: &App, index| line_key(number(index)).into(),
            broadcast_view::rows(move |app: &App, index| {
                let Some(words) = lines.get(index) else {
                    return el();
                };
                let look = app.look(dark);
                let at = number(index);
                let spans = painted.lines.get(index).map(Rc::clone);
                let first = found.partition_point(|one| one.line < index);
                let lit = found.iter().enumerate().skip(first);
                let lit = lit
                    .take_while(|(_, one)| one.line == index)
                    .map(|(n, one)| {
                        look.kit
                            .find_highlight(one.range.clone(), current == Some(n))
                    });
                let code = rich_shared(words.as_str(), spans.unwrap_or_else(|| Rc::from([])))
                    .font(look.code_font)
                    .color(look.text)
                    .grow(1.0)
                    .min_w(0.0)
                    .selectable(true);
                let code = lit.fold(code, El::text_highlight);
                let mut place = row().w(gutter + 13.0).self_stretch().justify_end().pr(5.0);
                if marked == Some(at) {
                    place = place.fill(marks(look, dark).1);
                }
                let line = row()
                    .role("listitem")
                    .min_h(high)
                    .pr(8.0)
                    .gap(5.0)
                    .child(place.child(text(at.to_string()).font(look.code_font).color(look.muted)))
                    .child(if wrapped { code.wrap_anywhere() } else { code });
                let line = if marked == Some(at) {
                    line.fill(marks(look, dark).0)
                } else {
                    line
                };
                // It is built when it is scrolled to, so the walk over the pane misses it.
                pane_view::own(pane, line)
            }),
        );
    let list = col()
        .key(SCROLL)
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .child(rows);
    if wrapped {
        return list;
    }
    row()
        .key("file-sideways")
        .grow(1.0)
        .min_h(0.0)
        .min_w(0.0)
        .scroll_x()
        .child(list.min_w(long))
}

/// What marks the line a link points to: the ground of its text and that of its number
/// (`fileLinkReveal.css`).
pub(crate) fn marks(look: &Look, dark: bool) -> (Color, Color) {
    let (line, number) = if dark { (0.25, 0.4) } else { (0.18, 0.25) };
    (look.modified.alpha(line), look.modified.alpha(number))
}

fn number(index: usize) -> u32 {
    u32::try_from(index + 1).unwrap_or(u32::MAX)
}

/// "Wrap", "Copy contents" and "Save file" of the file's head.
pub(crate) fn buttons(app: &App, main: &Main, path: &str, dark: bool) -> Vec<El> {
    let look = app.look(dark);
    let mut buttons = Vec::new();
    // A PDF, a video, a sound, an archive, a database and a font are never read as text; they can still be saved.
    let unread = talia_native_client::pdf::is_pdf(path)
        || talia_native_client::file_tools::archive::is_archive(path)
        || talia_native_client::file_tools::sqlite::is_sqlite(path)
        || talia_native_client::file_tools::font::is_font(path)
        || main.plays_file(path);
    if main.opened_file(path).is_none() && !unread {
        return buttons;
    }
    let wrapped = !main.browse.file.unwrapped;
    let lines = main.shows_lines(path);
    let words = if wrapped {
        "Disable word wrap"
    } else {
        "Enable word wrap"
    };
    let wrap = button(look, "file-wrap", words, &icons::WRAP)
        .checked(wrapped)
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_file_wrap();
            }
        });
    if lines {
        buttons.push(if wrapped { wrap.fill(look.hover) } else { wrap });
    }
    let picture = file_tools::form(path) == Form::Picture;
    if let Some(whole) = main.whole_file(path).filter(|_| !picture) {
        let copied = main.browse.file.copied(path);
        let (words, sign) = if copied {
            ("Copied", &icons::CHECK)
        } else {
            ("Copy contents", &icons::COPY)
        };
        let of = path.to_owned();
        buttons.push(button(look, "file-copy", words, sign).on_press(
            move |app: &mut App, tx: &mut Tx| {
                tx.copy(whole.to_string());
                let now = app.time();
                if let Some(main) = app.main_mut() {
                    tx.wake_at_unix_key(COPIED, main.file_copied(&of, now));
                }
            },
        ));
    }
    if let Some(downloads) = app.downloads.clone() {
        let of = path.to_owned();
        buttons.push(
            button(look, "file-save", "Save file", &icons::DOWNLOAD).on_press(
                move |app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.download_file(downloads.clone(), &of);
                    }
                },
            ),
        );
    }
    buttons
}
