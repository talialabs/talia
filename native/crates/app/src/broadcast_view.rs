//! Broadcast mode (`useBroadcastMode.ts`, `broadcast.css`): what is found in the words on screen is
//! painted over. One walk over the elements of a frame, when they are all built, does it, so no
//! view knows of it; what is built later (the rows of a long list, a memo) is given the walk where
//! it is built. It only paints: what is copied, sent and kept, and what a screen reader is told,
//! stay as they are.

use std::cell::{Cell, RefCell};
use std::hash::Hash;

use rune::{Color, El, TextHighlight, TextStyle, el, memo, text};
use rune_kit::syntax::Highlighter;
use rune_kit::{InlineDecorations, Markdown};
use talia_native_client::broadcast::Found;
use talia_native_parts::popover;

use crate::app::{App, Main};
use crate::look::Look;

/// The key of the web app's client settings.
pub(crate) const ON: &str = "broadcastMode";

/// The key of every painted box.
const MARK: &str = "masked";

/// What the whole walk does otherwise with an element and all it holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mask {
    /// A field that holds a code or a link that lets somebody in (`data-broadcast-field`).
    Field,
    /// Not shown at all, and nothing in it can be pressed (`data-broadcast-private`).
    Private,
    /// Written as in a page, not in a form field: only what is found is painted over.
    Written,
    /// Drawn on a canvas in the web app, which its mask does not reach: the grid of a terminal.
    Canvas,
}

/// Whether this device hides what looks secret.
pub(crate) fn on(app: &App) -> bool {
    app.device_on(ON)
}

thread_local! {
    /// Whether the frame being built hides, for what has no `App` at hand.
    static HIDING: Cell<bool> = const { Cell::new(false) };
}

/// Before a frame is built.
pub(crate) fn frame(app: &App) {
    HIDING.set(on(app));
}

/// Whether names are being hidden in what is built now.
pub(crate) fn hiding() -> bool {
    HIDING.get()
}

/// `shown`, or while names are hidden the word "Hidden" in its place: a row without any name looks
/// broken.
pub(crate) fn or_hidden(look: &Look, shown: El, font: TextStyle) -> El {
    if hiding() {
        text("Hidden").font(font).color(look.muted)
    } else {
        shown.data(Mask::Private)
    }
}

/// A Markdown keeps its blocks in memos of its own, which the walk cannot look into. A hook on
/// its words that captures something and has no key makes it keep none, so while the switch is
/// on every block is built where the walk finds it. The hook itself adds nothing.
pub(crate) fn written(markdown: Markdown) -> Markdown {
    if !HIDING.get() {
        return markdown;
    }
    let captured = true;
    let markdown = markdown.on_inline_text(move |_, _| {
        std::hint::black_box(captured);
        InlineDecorations::new()
    });
    // The memo of a code block ends only with a highlighter of the app's own. This one colours
    // as the kit does.
    markdown.highlight(|lang, code| Highlighter::builtin().highlight(lang, code).to_vec())
}

/// The version of a long list's rows: another one while the switch is on, or the list would go on
/// showing the rows it built before.
pub(crate) fn version(app: &App, rows: u64) -> u64 {
    rows.wrapping_mul(2).wrapping_add(u64::from(on(app)))
}

/// The same where only the server's screen is at hand.
pub(crate) fn of_main(main: &Main, rows: u64) -> u64 {
    rows.wrapping_mul(2)
        .wrapping_add(u64::from(main.device().on(ON)))
}

/// `drawn` as it is shown: for what is built after the frame's elements.
pub(crate) fn shown(app: &App, mut drawn: El) -> El {
    if on(app) {
        mask(&mut drawn);
    }
    drawn
}

/// A memo where no `App` is at hand: while the switch is on it is built anew, where the walk finds
/// it.
pub(crate) fn kept(key: String, version: impl Hash, build: impl FnOnce() -> El) -> El {
    if HIDING.get() {
        return build();
    }
    memo(key, version, build)
}

/// For the builder of a long list's rows, which the walk over the frame never sees.
pub(crate) fn rows(
    build: impl Fn(&App, usize) -> El + 'static,
) -> impl Fn(&App, usize) -> El + 'static {
    move |app, index| shown(app, build(app, index))
}

/// The same for one line of a diff, whose rows the diff builds itself.
pub(crate) fn line(app: &App, words: Option<&str>) -> Vec<TextHighlight> {
    let words = words.filter(|_| on(app));
    words.map_or_else(Vec::new, |words| painted(words, false))
}

thread_local! {
    /// What was found in each text, so that a frame reads none twice.
    static FOUND: RefCell<Found> = RefCell::default();
}

/// The bytes of `content` to paint over: all of them where `whole` says so.
fn painted(content: &str, whole: bool) -> Vec<TextHighlight> {
    if content.is_empty() {
        return Vec::new();
    }
    let over = |range| {
        TextHighlight::new(range, Color::srgb_u8(0x80, 0x80, 0x80))
            // A test finds what is painted over by this.
            .key(MARK)
            .color(Color::TRANSPARENT)
            .pad(0.0)
            .radius(0.0)
    };
    if whole {
        return vec![over(0..content.len())];
    }
    let found = FOUND.with_borrow_mut(|found| found.of(content));
    found.iter().cloned().map(over).collect()
}

/// A tooltip's words with what is found in them left out.
fn blanked(words: &str) -> Option<String> {
    let found = FOUND.with_borrow_mut(|found| found.of(words));
    if found.is_empty() {
        return None;
    }
    let mut out = String::new();
    let mut at = 0;
    for range in found.iter() {
        out.push_str(&words[at..range.start]);
        out.push_str("••••");
        at = range.end;
    }
    out.push_str(&words[at..]);
    Some(out)
}

pub(crate) fn mask(drawn: &mut El) {
    walk(drawn, None);
}

fn walk(drawn: &mut El, above: Option<Mask>) {
    // A memo's place holds nothing yet: its builder gives it the walk itself.
    if drawn.cold.has_memo() {
        return;
    }
    let own = drawn.cold.rare.data.iter();
    let own = own
        .filter_map(|data| (**data).downcast_ref::<Mask>())
        .next();
    let kind = own.copied().or(above);
    match kind {
        Some(Mask::Canvas) => return,
        Some(Mask::Private) => {
            let hidden = std::mem::replace(drawn, el());
            *drawn = hidden.opacity(0.0).inert();
            return;
        }
        Some(Mask::Field | Mask::Written) | None => {}
    }
    if let Some(help) = drawn.cold.help.as_deref().and_then(blanked) {
        let taken = std::mem::replace(drawn, el());
        *drawn = taken.help(help);
    }
    if let Some(input) = drawn.cold.input.as_deref() {
        let content = input.edit.text.as_str();
        // A form field with anything found in it is hidden whole, as a password is.
        let whole = kind == Some(Mask::Field)
            || (kind != Some(Mask::Written) && !painted(content, false).is_empty());
        let over = painted(content, whole);
        if !over.is_empty() {
            let taken = std::mem::replace(drawn, el());
            *drawn = taken.text_highlights(over);
        }
        // What stands between its lines, such as the comments on a file, is not the field's.
        for child in &mut drawn.children {
            walk(child, None);
        }
        return;
    }
    if drawn.text.is_some() {
        let whole = kind == Some(Mask::Field);
        let taken = std::mem::replace(drawn, el());
        *drawn = taken.highlight_texts(|content| painted(content, whole));
        return;
    }
    for child in &mut drawn.children {
        walk(child, kind);
    }
    for floating in popover::floated(drawn) {
        walk(floating, kind);
    }
}
