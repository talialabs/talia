//! An open file: its lines, the find field over them, and the buttons that wrap, copy and save it.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use rune::{
    El, GrowthSpec, Key, KeyEvent, Mods, ScrollSpec, Span, TextEdit, Tx, col, el, rich_shared, row,
    text,
};
use rune_kit::TextInput;
use rune_kit::syntax::{Highlighter, lang_for_path};
use talia_native_client::file_look::{self, Match, Query};
use talia_native_client::file_tools::{self, Form};

use super::button;
use crate::app::browse::file::COPIED;
use crate::app::{App, Main, Screen};
use crate::diff_comments;
use crate::file_view::{SCROLL, line_key};
use crate::icons;
use crate::look::{Look, SMALL, TINY, TINY_MEDIUM};

/// The key of the find field.
pub const FIELD: &str = "file-find";

const LINE: f32 = 18.0;
/// The width of a character of the code's face, about.
const CHARACTER: f32 = 7.9;

fn edit(app: &mut App) -> &mut TextEdit {
    match &mut app.screen {
        Screen::Main(main) => match main.file_find_mut() {
            Some(edit) => edit,
            None => &mut app.nowhere,
        },
        Screen::Pairing(_) => &mut app.nowhere,
    }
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
        tx.scroll_center(line_key(line));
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
    if !main.open_file_find() {
        return false;
    }
    if let Some(edit) = main.file_find_mut() {
        edit.set_selection(0, edit.text.len());
    }
    tx.focus_when_shown(FIELD, false);
    true
}

/// The row under the file's head, while the file is searched.
pub(crate) fn find_bar(look: &Look, main: &Main, path: &str) -> Option<El> {
    let find = main.file_find(path)?;
    let field = TextInput::new(&find.input)
        .label("Search")
        .placeholder("Search")
        .width(None)
        .height(26.0)
        .text_style(SMALL)
        .on_change(typed)
        .on_edit(edit)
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
                tx.focus(FIELD, false);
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

/// What [`painted`] made last, and of what.
type Kept = Option<(Arc<[String]>, String, bool, Rc<Painted>)>;

thread_local! {
    /// The last file that was coloured: it is drawn far more often than it changes.
    static PAINTED: RefCell<Kept> = const { RefCell::new(None) };
}

fn painted(path: &str, lines: &Arc<[String]>, look: &Look, dark: bool) -> Rc<Painted> {
    PAINTED.with_borrow_mut(|kept| {
        if let Some((of, at, night, painted)) = kept
            && Arc::ptr_eq(of, lines)
            && at == path
            && *night == dark
        {
            return Rc::clone(painted);
        }
        let whole = lines.join("\n");
        // Of a large file only the beginning is coloured.
        let spans = Highlighter::builtin().shared_spans(
            lang_for_path(path),
            &whole,
            &look.syntax_theme(),
            0,
        );
        let painted = Rc::new(Painted {
            lines: split(&spans, lines),
            widest: lines
                .iter()
                .map(|line| line.chars().count())
                .max()
                .unwrap_or(0),
        });
        *kept = Some((
            Arc::clone(lines),
            path.to_owned(),
            dark,
            Rc::clone(&painted),
        ));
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
    let painted = painted(path, &lines, look, dark);
    let find = main.file_find(path);
    let found: Arc<[Match]> = find.map_or_else(|| Arc::new([]) as _, |one| Arc::clone(&one.found));
    let current = find.and_then(|one| one.current);
    let wrapped = !main.browse.file.unwrapped;
    let count = lines.len();
    let picked = main.picked_lines(path);
    let of: Arc<str> = path.into();
    let digits = u8::try_from(count.to_string().len()).unwrap_or(9);
    let gutter = f32::from(digits) * 8.0 + 12.0;
    #[expect(clippy::cast_precision_loss, reason = "a line's length")]
    let long = painted.widest as f32 * CHARACTER + gutter + 34.0;
    let rows = col()
        .key("lines")
        .role("list")
        .w_full()
        .pb(12.0)
        .selection_group(true)
        .growth(GrowthSpec::default())
        .virtual_rows(
            count,
            LINE,
            |_: &App, index| line_key(number(index)).into(),
            move |app: &App, index| {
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
                    .font(SMALL.mono().lh(LINE))
                    .color(look.text)
                    .grow(1.0)
                    .min_w(0.0)
                    .selectable(true);
                let code = lit.fold(code, El::text_highlight);
                let pick = |extend: bool| {
                    let of = Arc::clone(&of);
                    move |app: &mut App, tx: &mut Tx| {
                        if let Some(main) = app.main_mut() {
                            main.start_file_comment(&of, index + 1, extend);
                            tx.focus_when_shown(diff_comments::FIELD, false);
                        }
                    }
                };
                let shift = Mods {
                    shift: true,
                    ..Mods::default()
                };
                let line = row()
                    .min_h(LINE)
                    .px(8.0)
                    .gap(10.0)
                    .child(
                        row()
                            .key(format!("line-pick:{at}"))
                            .role("button")
                            .label(format!("Comment on line {at}"))
                            .w(gutter)
                            .justify_end()
                            .on_press(pick(false))
                            .on_press_with(shift, pick(true))
                            .child(
                                text(at.to_string())
                                    .font(SMALL.mono().lh(LINE))
                                    .color(look.muted),
                            ),
                    )
                    .child(if wrapped { code.wrap_anywhere() } else { code });
                let chosen =
                    picked.is_some_and(|(first, last)| (first..=last).contains(&(index + 1)));
                if chosen || marked == Some(at) {
                    line.fill(look.hover)
                } else {
                    line
                }
            },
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

fn number(index: usize) -> u32 {
    u32::try_from(index + 1).unwrap_or(u32::MAX)
}

/// "Wrap", "Copy contents" and "Save file" of the file's head.
pub(crate) fn buttons(app: &App, main: &Main, path: &str, dark: bool) -> Vec<El> {
    let look = app.look(dark);
    let mut buttons = Vec::new();
    if main.opened_file(path).is_none() {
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
