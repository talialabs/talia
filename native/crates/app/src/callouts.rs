//! The boxes an answer sets apart: GitHub's alerts (`> [!NOTE]`) and the "★ Insight" blocks
//! (`remarkAssistantInsights`), each with its name and sign over its words and a line down its side.

use rune::{Color, El, Icon, col, el, hex, icon, row, text};
use rune_kit::MarkdownStyle;

use crate::icons;
use crate::look::{Look, PARAGRAPH, SMALL_MEDIUM};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Callout {
    Insight,
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

/// The alert a quote's first line opens: `> [!NOTE]` with nothing after it.
pub fn alert(line: &str) -> Option<Callout> {
    let marker = indented(line)?.strip_prefix('>')?.trim();
    let word = marker.strip_prefix("[!")?.strip_suffix(']')?;
    [
        ("note", Callout::Note),
        ("tip", Callout::Tip),
        ("important", Callout::Important),
        ("warning", Callout::Warning),
        ("caution", Callout::Caution),
    ]
    .into_iter()
    .find_map(|(name, callout)| word.eq_ignore_ascii_case(name).then_some(callout))
}

/// How a `★ Insight ───` line begins: its indentation and its backtick, which the closing line
/// has too.
pub fn insight(line: &str) -> Option<(usize, bool)> {
    let (indent, ticked, rest) = ruled(line)?;
    let rest = rest.strip_prefix("★ Insight")?;
    let dashes = rest.trim_start_matches([' ', '\t']);
    (dashes.len() < rest.len() && dashed(dashes, ticked)).then_some((indent, ticked))
}

/// The line of dashes that closes what `insight` opened.
pub fn insight_ends(line: &str, opened: (usize, bool)) -> bool {
    ruled(line)
        .is_some_and(|(indent, ticked, rest)| (indent, ticked) == opened && dashed(rest, ticked))
}

fn indented(line: &str) -> Option<&str> {
    let rest = line.trim_start_matches(' ');
    (line.len() - rest.len() <= 3).then_some(rest)
}

fn ruled(line: &str) -> Option<(usize, bool, &str)> {
    let rest = indented(line.trim_end())?;
    let indent = line.trim_end().len() - rest.len();
    Some(match rest.strip_prefix('`') {
        Some(rest) => (indent, true, rest),
        None => (indent, false, rest),
    })
}

fn dashed(rest: &str, ticked: bool) -> bool {
    let rest = if ticked {
        rest.strip_suffix('`')
    } else {
        Some(rest)
    };
    rest.is_some_and(|dashes| dashes.chars().count() >= 3 && dashes.chars().all(|next| next == '─'))
}

/// The style of the words in one: the box draws the line, so their quote does not.
pub fn style(look: &Look) -> MarkdownStyle {
    let clear = look.text.alpha(0.0);
    look.markdown.clone().quote(clear, 0.0, 0.0, look.text)
}

/// The box around `words`.
pub fn boxed(callout: Callout, look: &Look, words: El) -> El {
    let dark = look.kit.dark;
    let update = hex(if dark { "#7dd3fc" } else { "#0284c7" }).unwrap_or(look.working);
    let (name, sign, color): (&str, &Icon, Color) = match callout {
        Callout::Insight => ("Insight", &icons::STAR, look.working),
        Callout::Note => ("Note", &icons::INFO, look.working),
        Callout::Tip => ("Tip", &icons::LIGHTBULB, look.done),
        Callout::Important => ("Important", &icons::MESSAGE_WARNING, update),
        Callout::Warning => ("Warning", &icons::WARNING, look.waiting),
        Callout::Caution => ("Caution", &icons::OCTAGON_ALERT, look.failed),
    };
    let title = row()
        .gap(8.0)
        .items_center()
        .child(icon(sign, 14.0).color(color))
        .child(text(name).font(SMALL_MEDIUM).color(color));
    row()
        .key("callout")
        .my(PARAGRAPH / 2.0)
        .gap(12.0)
        .role("note")
        .label(name)
        .child(el().w(2.0).h_full().fill(color.alpha(0.7)))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .py(2.0)
                .gap(4.0)
                .child(title)
                .child(words),
        )
}
