//! Where the tables of a Markdown text end. Each table has a button under it, and the renderer has
//! no place for one inside a text, so the text is cut there.

use crate::callouts::{self, Callout};

/// A stretch of the text and, if it ends with a table, that table's source. A callout is a stretch
/// of its own: a quote without its marker's line, or what stands between an insight's two lines.
#[derive(Debug, PartialEq, Eq)]
pub struct Part<'a> {
    pub words: &'a str,
    pub table: Option<&'a str>,
    pub callout: Option<Callout>,
}

impl<'a> Part<'a> {
    pub fn plain(words: &'a str) -> Self {
        Self {
            words,
            table: None,
            callout: None,
        }
    }
}

/// What the toolkit draws of a table: this many columns, and, unless its rows are made as they come
/// into sight, this many cells.
const DRAWN_COLUMNS: usize = 128;
const DRAWN_CELLS: usize = 4_096;

/// Past this many columns the text is no table to the parser, and all of it is shown as words.
const PARSED_COLUMNS: usize = 1024;

/// How many columns and rows under its head the table written in `source` has.
fn size(source: &str) -> (usize, usize) {
    let mut lines = source.lines().skip(1);
    let rule = lines.next().unwrap_or_default().trim();
    let cells = rule.trim_start_matches('|').trim_end_matches('|');
    (cells.split('|').count(), lines.count())
}

/// Whether the table has too many cells to be made all at once, so that it would end in "… more
/// rows". The web app shows every row.
pub fn long(source: &str) -> bool {
    let (columns, rows) = size(source);
    rows > (DRAWN_CELLS / columns.clamp(1, DRAWN_COLUMNS)).max(1)
}

/// What to say under a table whose last columns are not drawn: the toolkit says nothing of them.
pub fn left_out(source: &str) -> Option<String> {
    let (columns, _) = size(source);
    (DRAWN_COLUMNS + 1..=PARSED_COLUMNS)
        .contains(&columns)
        .then(|| {
            format!("{DRAWN_COLUMNS} of {columns} columns are shown. “Copy table” has all of them.")
        })
}

/// Cuts after every table that stands by itself, and around every callout that does. A table
/// inside a list or a quote stays where it is, and a text with link references is not cut: they are
/// looked up in one piece.
pub fn parts(text: &str) -> Vec<Part<'_>> {
    let mut parts = Vec::new();
    let marked = text.contains('|') || text.contains("[!") || text.contains("★ Insight");
    if !marked || text.contains("]:") {
        parts.push(Part::plain(text));
        return parts;
    }
    let mut lines = Vec::new();
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        lines.push((at, line.trim_end()));
        at += line.len();
    }
    let ends = |index: usize| lines.get(index).map_or(text.len(), |(at, _)| *at);
    let (mut from, mut index, mut fence) = (0, 0, None);
    while index < lines.len() {
        let (start, line) = lines[index];
        if let Some(open) = fence {
            if closes(line, open) {
                fence = None;
            }
        } else if let Some(open) = opens(line) {
            fence = Some(open);
        } else if let Some((callout, words, end)) = callout(text, &lines, index) {
            if !text[from..start].trim().is_empty() {
                parts.push(Part::plain(&text[from..start]));
            }
            parts.push(Part {
                words,
                table: None,
                callout: Some(callout),
            });
            (from, index) = (ends(end), end);
            continue;
        } else if top(line) && line.contains('|') && lines.get(index + 1).is_some_and(rule) {
            let mut end = index + 2;
            while lines.get(end).is_some_and(|(_, line)| goes_on(line)) {
                end += 1;
            }
            let stop = ends(end);
            parts.push(Part {
                words: &text[from..stop],
                table: Some(text[start..stop].trim_end()),
                callout: None,
            });
            (from, index) = (stop, end);
            continue;
        }
        index += 1;
    }
    if parts.is_empty() || !text[from..].trim().is_empty() {
        parts.push(Part::plain(&text[from..]));
    }
    parts
}

/// The callout that begins at a line: what it is, its words and the line after it.
fn callout<'a>(
    text: &'a str,
    lines: &[(usize, &str)],
    index: usize,
) -> Option<(Callout, &'a str, usize)> {
    let at = |index: usize| lines.get(index).map_or(text.len(), |(at, _)| *at);
    let line = lines[index].1;
    let quoted = |line: &str| line.trim_start().starts_with('>');
    if let Some(alert) = callouts::alert(line) {
        // Further down in a quote the marker is only words.
        if index > 0 && quoted(lines[index - 1].1) {
            return None;
        }
        let mut end = index + 1;
        while let Some((_, line)) = lines.get(end) {
            // A line without the mark goes on with the quote's paragraph.
            let lazy = goes_on(line)
                && !["- ", "* ", "+ "]
                    .iter()
                    .any(|item| line.trim_start().starts_with(item))
                && !lines[end - 1].1.trim_start_matches([' ', '>']).is_empty();
            if !quoted(line) && !lazy {
                break;
            }
            end += 1;
        }
        // The marker's own line is the box's title.
        return Some((alert, &text[at(index + 1)..at(end)], end));
    }
    let opened = callouts::insight(line)?;
    let (mut end, mut fence) = (index + 1, None);
    while let Some((_, line)) = lines.get(end) {
        if let Some(open) = fence {
            if closes(line, open) {
                fence = None;
            }
        } else if callouts::insight_ends(line, opened) {
            return Some((Callout::Insight, &text[at(index + 1)..at(end)], end + 1));
        } else {
            fence = opens(line);
        }
        end += 1;
    }
    // The end of the text closes one that was never closed.
    Some((Callout::Insight, &text[at(index + 1)..], end))
}

/// Not indented into a list or a code block.
fn top(line: &str) -> bool {
    !line.starts_with("  ") && !line.starts_with('\t')
}

/// The line of dashes under a table's head.
fn rule(&(_, line): &(usize, &str)) -> bool {
    let line = line.trim();
    let cells = line.trim_start_matches('|').trim_end_matches('|');
    top(line)
        && line.contains('|')
        && cells.split('|').all(|cell| {
            let dashes = cell.trim().trim_start_matches(':').trim_end_matches(':');
            !dashes.is_empty() && dashes.bytes().all(|byte| byte == b'-')
        })
}

fn goes_on(line: &str) -> bool {
    let line = line.trim_start();
    !line.is_empty() && opens(line).is_none() && !line.starts_with(['#', '>'])
}

/// The marks a line of code fence begins with.
fn opens(line: &str) -> Option<(char, usize)> {
    let line = line.trim_start();
    let mark = line
        .chars()
        .next()
        .filter(|mark| matches!(mark, '`' | '~'))?;
    let count = line.chars().take_while(|next| *next == mark).count();
    (count >= 3).then_some((mark, count))
}

fn closes(line: &str, (mark, count): (char, usize)) -> bool {
    let line = line.trim();
    line.len() >= count && line.chars().all(|next| next == mark)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cut(text: &str) -> Vec<(&str, Option<&str>)> {
        parts(text)
            .into_iter()
            .map(|part| (part.words, part.table))
            .collect()
    }

    #[test]
    fn a_text_is_cut_after_each_table() {
        let table = "| a | b |\n|---|:-:|\n| 1 | 2 |";
        let text = format!("Before:\n\n{table}\n\nAfter.\n");
        assert_eq!(
            cut(&text),
            [
                (&*format!("Before:\n\n{table}\n"), Some(table)),
                ("\nAfter.\n", None)
            ]
        );
        // A table that ends the text leaves nothing after it.
        assert_eq!(cut(table), [(table, Some(table))]);
        let two = format!("{table}\n\n{table}");
        assert_eq!(cut(&two).len(), 2);
    }

    #[test]
    fn alerts_and_insights_are_cut_out() {
        let shown = |text| {
            parts(text)
                .into_iter()
                .map(|part| (part.words, part.callout))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            shown("Done.\n\n> [!warning]\n> Cold.\nStill.\n\nAfter."),
            [
                ("Done.\n\n", None),
                ("> Cold.\nStill.\n", Some(Callout::Warning)),
                ("\nAfter.", None),
            ]
        );
        assert_eq!(
            shown("So.\n`★ Insight ─────`\n- one\n`─────────`\nAfter."),
            [
                ("So.\n", None),
                ("- one\n", Some(Callout::Insight)),
                ("After.", None),
            ]
        );
        assert_eq!(
            shown("★ Insight ───\nopen to the end"),
            [("open to the end", Some(Callout::Insight))]
        );
        // Words after the marker, an escape, a list, code and a second line are not one.
        for text in [
            "> [!TIP] Keep this.",
            "> \\[!NOTE\\]\n> Literal.",
            "- > [!NOTE]\n",
            "```\n> [!NOTE]\n★ Insight ───\n```\n",
            "> said\n> [!NOTE]\n",
        ] {
            assert_eq!(shown(text), [(text, None)], "{text}");
        }
    }

    #[test]
    fn a_table_in_code_a_list_or_a_quote_is_not_cut_out() {
        for text in [
            "```\n| a |\n|---|\n```\n",
            "- item\n\n  | a |\n  |---|\n",
            "> | a |\n> |---|\n",
            "| a |\n|---|\n\n[x]: https://example.invalid\n",
            "a | b\nno table",
        ] {
            assert_eq!(cut(text), [(text, None)], "{text}");
        }
    }
}
