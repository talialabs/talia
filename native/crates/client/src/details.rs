//! The collapsible parts of an answer (`<details>`). The renderer drops raw HTML, so an answer is
//! cut around them and what is inside is Markdown again, as the web app reads it.

use std::ops::Range;

/// How many parts are drawn inside each other. Each is read by the functions that read what is
/// around it, and each goes through what it holds again.
pub const LEVELS: usize = 32;

/// A stretch of an answer.
#[derive(Debug, PartialEq, Eq)]
pub enum Piece<'a> {
    Words(&'a str),
    Details {
        /// Written `<details open>`.
        open: bool,
        summary: String,
        body: &'a str,
    },
}

/// Cuts around every `<details>` that begins a line outside code. One inside a list or a quote
/// stays where it is. One that never ends holds the rest, as a browser closes it. `level` is how
/// many parts these words are in: what stands in [`LEVELS`] of them has only words.
#[must_use]
pub fn pieces(words: &str, level: usize) -> Vec<Piece<'_>> {
    if !words.contains('<') {
        return vec![Piece::Words(words)];
    }
    let tags = tags(words);
    if level >= LEVELS {
        return flat(words, &tags);
    }
    let mut pieces = Vec::new();
    let (mut from, mut index) = (0, 0);
    while let Some(first) = tags.get(index) {
        index += 1;
        if first.closes || !first.begins_line {
            continue;
        }
        let mut depth = 1;
        let mut end = (words.len(), words.len());
        while let Some(tag) = tags.get(index) {
            index += 1;
            if tag.closes {
                depth -= 1;
            } else {
                depth += 1;
            }
            if depth == 0 {
                end = (tag.from, tag.to);
                break;
            }
        }
        push_words(&mut pieces, &words[from..first.from]);
        let (summary, body) = summary(&words[first.to..end.0]);
        pieces.push(Piece::Details {
            open: first.open,
            summary,
            body,
        });
        from = end.1;
    }
    push_words(&mut pieces, &words[from..]);
    pieces
}

/// The words between the tags, and those of the summaries. The renderer would leave out what
/// stands on the lines of a tag.
fn flat<'a>(words: &'a str, tags: &[Tag]) -> Vec<Piece<'a>> {
    let mut pieces = Vec::new();
    let mut from = 0;
    let cuts = tags.iter().filter(|tag| tag.closes || tag.begins_line);
    for (to, next) in cuts
        .map(|tag| (tag.from, tag.to))
        .chain([(words.len(), words.len())])
    {
        let between = &words[from..to];
        let title = titled(between);
        push_words(
            &mut pieces,
            title.clone().map_or("", |title| &between[title]),
        );
        let rest = title.map_or(0, |title| title.end + "</summary>".len());
        push_words(&mut pieces, &between[rest..]);
        from = next;
    }
    pieces
}

fn push_words<'a>(pieces: &mut Vec<Piece<'a>>, words: &'a str) {
    if !words.trim().is_empty() {
        pieces.push(Piece::Words(words));
    }
}

/// A `<details>` or `</details>`.
struct Tag {
    from: usize,
    to: usize,
    closes: bool,
    open: bool,
    /// Nothing but up to three spaces before it.
    begins_line: bool,
}

/// The tags outside code fences, indented code and code spans.
fn tags(words: &str) -> Vec<Tag> {
    let mut tags = Vec::new();
    let mut fence: Option<(u8, usize)> = None;
    let mut at = 0;
    for line in words.split_inclusive('\n') {
        let start = at;
        at += line.len();
        let text = line.trim_start_matches(' ');
        let indent = line.len() - text.len();
        let run = |mark: u8| text.bytes().take_while(|byte| *byte == mark).count();
        if let Some((mark, count)) = fence {
            if run(mark) >= count && text[run(mark)..].trim().is_empty() {
                fence = None;
            }
            continue;
        }
        if indent > 3 {
            continue;
        }
        if let Some(mark) = (*b"`~").into_iter().find(|mark| run(*mark) >= 3)
            && (mark == b'~' || !text[run(mark)..].contains('`'))
        {
            fence = Some((mark, run(mark)));
            continue;
        }
        let lower = text.to_ascii_lowercase();
        let mut ticks = false;
        for (found, _) in lower.match_indices(['<', '`']) {
            if lower[found..].starts_with('`') {
                ticks = !ticks;
                continue;
            }
            let closes = lower[found + 1..].starts_with('/');
            let name = found + 1 + usize::from(closes);
            let Some(rest) = lower[name..].strip_prefix("details") else {
                continue;
            };
            let named = rest
                .chars()
                .next()
                .is_none_or(|next| next.is_whitespace() || next == '>' || next == '/');
            if ticks || !named {
                continue;
            }
            let Some(length) = rest.find('>') else {
                continue;
            };
            let open = rest[..length]
                .split(|next: char| next.is_whitespace() || next == '/')
                .any(|word| word == "open" || word.starts_with("open="));
            let from = start + indent + found;
            tags.push(Tag {
                from,
                to: start + indent + name + "details".len() + length + 1,
                closes,
                open,
                begins_line: found == 0,
            });
        }
    }
    tags
}

/// The first summary of what a `<details>` holds, and the rest.
fn summary(inside: &str) -> (String, &str) {
    let Some(title) = titled(inside) else {
        return ("Details".to_owned(), inside);
    };
    let rest = &inside[title.end + "</summary>".len()..];
    let said = plain(&inside[title]);
    if said.is_empty() {
        return ("Details".to_owned(), rest);
    }
    (said, rest)
}

/// Where the words of the summary are that `inside` begins with.
fn titled(inside: &str) -> Option<Range<usize>> {
    let start = inside.len() - inside.trim_start().len();
    let begins = inside.get(start..start + "<summary".len());
    if !begins.is_some_and(|begins| begins.eq_ignore_ascii_case("<summary")) {
        return None;
    }
    let lower = inside.to_ascii_lowercase();
    let from = start + lower[start..].find('>')? + 1;
    let to = from + lower[from..].find("</summary>")?;
    Some(from..to)
}

/// The words of a piece of HTML, without its tags.
fn plain(html: &str) -> String {
    let mut said = String::new();
    let mut rest = html;
    while let Some(at) = rest.find('<') {
        said.push_str(&rest[..at]);
        let tag =
            rest[at + 1..].starts_with(|next: char| next.is_ascii_alphabetic() || next == '/');
        match rest[at..].find('>').filter(|_| tag) {
            Some(end) => rest = &rest[at + end + 1..],
            None => {
                said.push('<');
                rest = &rest[at + 1..];
            }
        }
    }
    said.push_str(rest);
    let said = said
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
        .replace("&amp;", "&");
    said.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests;
