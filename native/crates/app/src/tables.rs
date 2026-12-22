//! Where the tables of a Markdown text end. Each table has a button under it, and the renderer has
//! no place for one inside a text, so the text is cut there.

/// A stretch of the text and, if it ends with a table, that table's source.
#[derive(Debug, PartialEq, Eq)]
pub struct Part<'a> {
    pub words: &'a str,
    pub table: Option<&'a str>,
}

/// Cuts after every table that stands by itself. A table inside a list or a quote stays where it
/// is, and a text with link references is not cut: they are looked up in one piece.
pub fn parts(text: &str) -> Vec<Part<'_>> {
    let mut parts = Vec::new();
    if !text.contains('|') || text.contains("]:") {
        parts.push(Part {
            words: text,
            table: None,
        });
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
        } else if top(line) && line.contains('|') && lines.get(index + 1).is_some_and(rule) {
            let mut end = index + 2;
            while lines.get(end).is_some_and(|(_, line)| goes_on(line)) {
                end += 1;
            }
            let stop = ends(end);
            parts.push(Part {
                words: &text[from..stop],
                table: Some(text[start..stop].trim_end()),
            });
            (from, index) = (stop, end);
            continue;
        }
        index += 1;
    }
    if parts.is_empty() || !text[from..].trim().is_empty() {
        parts.push(Part {
            words: &text[from..],
            table: None,
        });
    }
    parts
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
