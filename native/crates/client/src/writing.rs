//! What is written in the message field, which is plain text: the Markdown the web app sends for
//! it, what Return does in a list, a quote and a code block, what a paste puts where, the languages
//! of a code block, and which pasted text becomes a file.
//!
//! The web app's field draws Markdown and writes it anew when it is sent
//! (`composerEditor/richTextDoc.ts`); here the same is done to the text itself. Offsets are bytes.

/// The most UTF-16 units of a message.
pub const MAX_CHARS: usize = 120_000;
/// Pasted text of this many UTF-16 units, or of this many bytes, is attached as a file.
pub const PASTE_FILE_BYTES: usize = 32 * 1024;
/// The words for a paste that goes neither into the message nor beside it.
pub const PASTE_TOO_LARGE: &str = "Pasted text is too large for this message";
pub const PASTE_TOO_LARGE_WHY: &str = "Remove some text or an attachment, then paste again.";

/// The words become `words[..from] + text + words[to..]`, and the caret stands at `caret` of that.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Change {
    pub from: usize,
    pub to: usize,
    pub text: String,
    pub caret: usize,
}

impl Change {
    #[must_use]
    pub fn applied(&self, words: &str) -> String {
        format!("{}{}{}", &words[..self.from], self.text, &words[self.to..])
    }

    /// What turns `old` into `new`, as short as it can be said.
    fn between(old: &str, new: &str, caret: usize) -> Self {
        let mut from = old
            .bytes()
            .zip(new.bytes())
            .take_while(|(a, b)| a == b)
            .count();
        while !old.is_char_boundary(from) || !new.is_char_boundary(from) {
            from -= 1;
        }
        let most = old.len().min(new.len()) - from;
        let mut same = (old.bytes().rev().zip(new.bytes().rev()).take(most))
            .take_while(|(a, b)| a == b)
            .count();
        while !old.is_char_boundary(old.len() - same) || !new.is_char_boundary(new.len() - same) {
            same -= 1;
        }
        Self {
            from,
            to: old.len() - same,
            text: new[from..new.len() - same].to_owned(),
            caret,
        }
    }
}

/// A code block: its lines of fences and of code.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Block {
    /// Where the opening line begins, and where it ends before its line break.
    pub start: usize,
    pub open_end: usize,
    /// The backticks or tildes.
    pub fence: usize,
    mark: u8,
    /// The line that closes it, if one does.
    pub close: Option<(usize, usize)>,
    /// Where the block ends.
    pub end: usize,
}

impl Block {
    /// What follows the fence on the opening line: the language and more.
    #[must_use]
    pub fn info<'a>(&self, words: &'a str) -> &'a str {
        &words[self.start + self.fence..self.open_end]
    }

    /// The code, without the line breaks around it.
    #[must_use]
    pub fn code<'a>(&self, words: &'a str) -> &'a str {
        let from = self.open_end + 1;
        let to = self
            .close
            .map_or(self.end, |(start, _)| start.saturating_sub(1));
        if from >= to { "" } else { &words[from..to] }
    }

    /// Whether the code has no line at all.
    fn hollow(&self) -> bool {
        match self.close {
            Some((start, _)) => start == self.open_end + 1,
            None => self.end == self.open_end,
        }
    }
}

/// The lines of a text: where each begins and ends, without its line break.
fn lines(words: &str) -> impl Iterator<Item = (usize, usize)> + '_ {
    let mut at = 0;
    words.split('\n').map(move |line| {
        let from = at;
        at += line.len() + 1;
        (from, from + line.len())
    })
}

/// The line byte `at` stands in.
fn line_at(words: &str, at: usize) -> (usize, usize) {
    let start = words[..at].rfind('\n').map_or(0, |found| found + 1);
    let end = words[at..]
        .find('\n')
        .map_or(words.len(), |found| at + found);
    (start, end)
}

/// The mark and length of the fence a line opens.
fn opening(line: &str) -> Option<(u8, usize)> {
    let mark = *line.as_bytes().first()?;
    if mark != b'`' && mark != b'~' {
        return None;
    }
    let length = line.bytes().take_while(|byte| *byte == mark).count();
    let info = &line[length..];
    (length >= 3 && !(mark == b'`' && info.contains('`'))).then_some((mark, length))
}

/// Whether a line closes a fence of `length` of `mark`.
fn closes(line: &str, mark: u8, length: usize) -> bool {
    let run = line.bytes().take_while(|byte| *byte == mark).count();
    let rest = &line[run..];
    let rest = rest.strip_suffix('\r').unwrap_or(rest);
    run >= length && rest.bytes().all(|byte| byte == b' ' || byte == b'\t')
}

/// The code blocks of a text, in order.
#[must_use]
pub fn blocks(words: &str) -> Vec<Block> {
    let mut found: Vec<Block> = Vec::new();
    let mut open: Option<Block> = None;
    for (start, end) in lines(words) {
        let line = &words[start..end];
        if let Some(block) = &mut open {
            block.end = end;
            if closes(line, block.mark, block.fence) {
                block.close = Some((start, end));
                found.extend(open.take());
            }
        } else if let Some((mark, fence)) = opening(line) {
            open = Some(Block {
                start,
                open_end: end,
                fence,
                mark,
                close: None,
                end,
            });
        }
    }
    found.extend(open);
    found
}

/// The code block the caret is in: on its opening line, in its code or on its closing line.
#[must_use]
pub fn block_at(words: &str, at: usize) -> Option<Block> {
    blocks(words)
        .into_iter()
        .find(|block| (block.start..=block.end).contains(&at))
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Kind {
    /// `- [ ]`.
    Task,
    /// The delimiter, `.` or `)`.
    Ordered(u8),
    Bullet(u8),
}

/// The start of a line of a list.
#[derive(Clone, Copy)]
struct Item<'a> {
    kind: Kind,
    indent: &'a str,
    /// `-`, `12.`.
    marker: &'a str,
    space: &'a str,
    /// Bytes before the item's words.
    length: usize,
}

fn blanks(text: &str) -> usize {
    text.len() - text.trim_start_matches([' ', '\t']).len()
}

/// A line that starts a list item, as the web app's editor reads it.
fn item(line: &str) -> Option<Item<'_>> {
    let indent = &line[..blanks(line)];
    let rest = &line[indent.len()..];
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let (kind, marker) = match rest.as_bytes().get(digits).copied()? {
        delimiter @ (b'.' | b')') if (1..=9).contains(&digits) => {
            (Kind::Ordered(delimiter), &rest[..=digits])
        }
        bullet @ (b'-' | b'*' | b'+') if digits == 0 => (Kind::Bullet(bullet), &rest[..1]),
        _ => return None,
    };
    let after = &rest[marker.len()..];
    let space = &after[..blanks(after)];
    let body = &after[space.len()..];
    // A checkbox makes a task of a `-` item alone.
    if kind == Kind::Bullet(b'-')
        && !space.is_empty()
        && let Some(length) = checkbox(body)
    {
        return Some(Item {
            kind: Kind::Task,
            indent,
            marker,
            space,
            length: indent.len() + marker.len() + space.len() + length,
        });
    }
    (!space.is_empty() || body.is_empty()).then_some(Item {
        kind,
        indent,
        marker,
        space,
        length: indent.len() + marker.len() + space.len(),
    })
}

/// The bytes of a checkbox and the blanks after it that start a text.
fn checkbox(text: &str) -> Option<usize> {
    let found = ["[ ]", "[x]", "[X]"]
        .iter()
        .any(|one| text.starts_with(one));
    let gap = found.then(|| blanks(&text[3..]))?;
    (gap > 0 || text.len() == 3).then_some(3 + gap)
}

/// A line of `---`, `***` or `___`, spaced or not.
fn rule(line: &str) -> bool {
    let line = line.strip_suffix('\r').unwrap_or(line);
    let line = line.trim_end_matches([' ', '\t']);
    let Some(mark @ (b'-' | b'*' | b'_')) = line.bytes().next() else {
        return false;
    };
    let mut marks = 0;
    for byte in line.bytes() {
        match byte {
            b' ' | b'\t' => {}
            byte if byte == mark => marks += 1,
            _ => return false,
        }
    }
    marks >= 3
}

fn heading(line: &str) -> bool {
    let level = line.bytes().take_while(|byte| *byte == b'#').count();
    (1..=6).contains(&level) && line[level..].starts_with([' ', '\t'])
}

/// The `>` and the blanks after it that start a quoted line.
fn quote(line: &str) -> Option<&str> {
    let rest = line.strip_prefix('>')?;
    Some(&line[..1 + blanks(rest)])
}

/// A block of the web app's editor, as far as what stands between blocks goes.
enum Part {
    Prose(String),
    /// The number of its first item, if that is a numbered one.
    List(Option<u64>, String),
    Quote(String),
    Code(String),
    Rule(String),
    Heading(String),
}

impl Part {
    fn source(&self) -> &str {
        match self {
            Part::Prose(text)
            | Part::List(_, text)
            | Part::Quote(text)
            | Part::Code(text)
            | Part::Rule(text)
            | Part::Heading(text) => text,
        }
    }

    fn blank(&self) -> bool {
        matches!(self, Part::Prose(text) if text.is_empty())
    }
}

enum Entry<'a> {
    Line(&'a str),
    Code(String),
}

impl Entry<'_> {
    /// A line that is nobody's: not of a list, a quote, a heading, a rule or code.
    fn prose(&self) -> Option<&str> {
        let Entry::Line(line) = self else {
            return None;
        };
        let other = rule(line) || heading(line) || quote(line).is_some() || item(line).is_some();
        (!other).then_some(line)
    }
}

/// A code block as the web app writes it: an empty one has no empty line, and its fence is longer
/// than any line of the code that would end it.
fn code_source(words: &str, block: &Block) -> String {
    let code = block.code(words);
    let longest = (code.split('\n'))
        .filter_map(|line| {
            let inner = line.strip_prefix(' ').unwrap_or(line);
            let inner = inner.strip_prefix(' ').unwrap_or(inner);
            let inner = inner.strip_prefix(' ').unwrap_or(inner);
            closes(inner, block.mark, block.fence)
                .then(|| inner.bytes().take_while(|byte| *byte == block.mark).count())
        })
        .max();
    let mut fence = words[block.start..block.start + block.fence].to_owned();
    let mut close = block.close.map(|(start, end)| words[start..end].to_owned());
    if let Some(longest) = longest {
        fence = char::from(block.mark).to_string().repeat(longest + 1);
        close = close.map(|_| fence.clone());
    }
    let mut out = format!("{fence}{}", block.info(words));
    if !code.is_empty() {
        out.push('\n');
        out.push_str(code);
    }
    if let Some(close) = close {
        out.push('\n');
        out.push_str(&close);
    }
    out
}

fn entries(words: &str) -> Vec<Entry<'_>> {
    let mut blocks = blocks(words).into_iter().peekable();
    let mut out = Vec::new();
    let mut skip = 0;
    for (start, end) in lines(words) {
        if start < skip {
            continue;
        }
        if let Some(block) = blocks.next_if(|block| block.start == start) {
            out.push(Entry::Code(code_source(words, &block)));
            skip = block.end + 1;
        } else {
            out.push(Entry::Line(&words[start..end]));
        }
    }
    out
}

/// The blocks the web app's editor holds for a text (`buildTiptapContent`).
fn parts(words: &str) -> Vec<Part> {
    let entries = entries(words);
    let mut out: Vec<Part> = Vec::new();
    // Whether the last block still takes lines: a list its items, a quote its lines.
    let mut open = false;
    let prose_line = |at: usize, empty: bool| {
        let line = entries.get(at).and_then(Entry::prose);
        line.is_some_and(|line| line.is_empty() == empty)
    };
    for (index, entry) in entries.iter().enumerate() {
        if let Entry::Line(line) = entry
            && !rule(line)
            && !heading(line)
            && let Some(prefix) = quote(line)
        {
            match out.last_mut() {
                Some(Part::Quote(text)) if open && quote(text) == Some(prefix) => {
                    text.push('\n');
                    text.push_str(line);
                }
                _ => out.push(Part::Quote((*line).to_owned())),
            }
            open = true;
            continue;
        }
        // One blank line between a quote or list and the prose after it belongs to neither, and so
        // does the one before a numbered item that does not start at 1.
        let after_prose = index > 0 && prose_line(index - 1, false) && prose_line(index, true);
        let in_list = open && matches!(out.last(), Some(Part::List(..)));
        let in_block = in_list || (open && matches!(out.last(), Some(Part::Quote(_))));
        // A list looks past further empty lines for the prose, a quote does not.
        let mut prose = index + 1;
        if after_prose || (in_list && prose_line(index, true)) {
            while prose_line(prose, true) {
                prose += 1;
            }
        }
        let separator = in_block && prose_line(index, true) && prose_line(prose, false);
        let later_list = after_prose
            && matches!(entries.get(prose), Some(Entry::Line(line))
            if !rule(line) && item(line).is_some_and(|item| {
                matches!(item.kind, Kind::Ordered(_)) && number(item.marker) != 1
            }));
        if separator || later_list {
            open = false;
            continue;
        }
        let line = match entry {
            Entry::Code(source) => {
                out.push(Part::Code(source.clone()));
                open = false;
                continue;
            }
            Entry::Line(line) => *line,
        };
        if rule(line) {
            out.push(Part::Rule(line.to_owned()));
        } else if heading(line) {
            out.push(Part::Heading(line.to_owned()));
        } else if let Some(found) = item(line) {
            match out.last_mut() {
                Some(Part::List(_, text)) if open => {
                    text.push('\n');
                    text.push_str(line);
                }
                _ => {
                    let first = matches!(found.kind, Kind::Ordered(_));
                    let first = first.then(|| number(found.marker));
                    out.push(Part::List(first, line.to_owned()));
                }
            }
            open = true;
            continue;
        } else {
            out.push(Part::Prose(line.to_owned()));
        }
        open = false;
    }
    out
}

fn number(marker: &str) -> u64 {
    marker[..marker.len() - 1].parse().unwrap_or(0)
}

/// Whether the web app writes a blank line before block `index` (`needsBlankLineBetween`).
fn blank_before(parts: &[Part], index: usize) -> bool {
    let (previous, part) = (&parts[index - 1], &parts[index]);
    let next = parts[index..].iter().find(|part| !part.blank());
    match previous {
        Part::List(..) => matches!(next, Some(Part::Prose(_))),
        Part::Quote(_) => matches!(part, Part::Prose(text) if !text.is_empty()),
        Part::Prose(text) if !text.is_empty() => {
            matches!(next, Some(Part::List(Some(first), _)) if *first != 1)
                || matches!(part, Part::Rule(source) if source.starts_with('-') && !source.trim_end().contains([' ', '\t']))
        }
        _ => false,
    }
}

/// The Markdown the web app sends for what is written.
#[must_use]
pub fn as_sent(words: &str) -> String {
    let parts = parts(words);
    let mut out = String::with_capacity(words.len());
    for (index, part) in parts.iter().enumerate() {
        if index > 0 {
            // The empty line the editor keeps under a last rule is not written.
            let under_rule = index == parts.len() - 1
                && part.blank()
                && matches!(parts[index - 1], Part::Rule(_));
            if !under_rule {
                out.push('\n');
            }
            if blank_before(&parts, index) {
                out.push('\n');
            }
        }
        out.push_str(part.source());
    }
    out
}

/// Return in a code block, or after a fence that opens one: it breaks the line there and sends
/// nothing. `None` elsewhere.
#[must_use]
pub fn return_in_code(words: &str, at: usize) -> Option<Change> {
    let blocks = blocks(words);
    let index = blocks
        .iter()
        .position(|block| (block.start..=block.end).contains(&at))?;
    let block = &blocks[index];
    let insert = |text: String, caret: usize| Change {
        from: at,
        to: at,
        text,
        caret,
    };
    if at <= block.open_end {
        if at < block.open_end {
            return None;
        }
        // A fence that nothing closes gets its closing one, with the caret between the two.
        if block.close.is_none() {
            let fence = &words[block.start..block.start + block.fence];
            return Some(insert(format!("\n\n{fence}"), at + 1));
        }
        return Some(insert("\n".to_owned(), at + 1));
    }
    if let Some((close, close_end)) = block.close
        && at >= close
    {
        // A fence typed to end the block, over the one that was put there: that one goes.
        let next = blocks.get(index + 1).filter(|next| {
            next.start == close_end + 1
                && next.close.is_none()
                && next.hollow()
                && closes(&words[next.start..next.open_end], block.mark, block.fence)
        });
        return next.filter(|_| at == close_end).map(|next| Change {
            from: at,
            to: next.open_end,
            text: "\n".to_owned(),
            caret: at + 1,
        });
    }
    let code_from = block.open_end + 1;
    let code_to = code_from + block.code(words).len();
    let before = &words[code_from..at];
    if at == code_to {
        // Two empty lines at the end leave the block.
        let mut back = before.rsplitn(3, '\n');
        let blank = |line: Option<&str>| line.is_some_and(|line| line.trim().is_empty());
        if blank(back.next()) && blank(back.next()) {
            let kept = back.next();
            if let Some(kept) = kept {
                let cut = code_from + kept.len();
                let close = match block.close {
                    Some((start, end)) => format!("\n{}", &words[start..end]),
                    None => format!("\n{}", &words[block.start..block.start + block.fence]),
                };
                let text = format!("{close}\n");
                let caret = cut + text.len();
                return Some(Change {
                    from: cut,
                    to: block.close.map_or(at, |(_, end)| end),
                    text,
                    caret,
                });
            }
        }
    }
    let line = before.rsplit('\n').next().unwrap_or_default();
    let indent = &line[..blanks(line)];
    Some(insert(format!("\n{indent}"), at + 1 + indent.len()))
}

/// A line break in a list or a quote: the next item or quoted line is begun, and an empty one ends
/// the list or quote. `None` where a line break is only that.
#[must_use]
pub fn line_break(words: &str, at: usize) -> Option<Change> {
    let (start, end) = line_at(words, at);
    let line = &words[start..end];
    if block_at(words, at).is_some() || rule(line) {
        return None;
    }
    if let Some(prefix) = quote(line) {
        let inside = at >= start + prefix.len();
        if !inside {
            return None;
        }
        if line.len() == prefix.len() {
            return Some(Change {
                from: start,
                to: end,
                text: String::new(),
                caret: start,
            });
        }
        let text = format!("\n{prefix}");
        let caret = at + text.len();
        return Some(Change {
            from: at,
            to: at,
            text,
            caret,
        });
    }
    let found = item(line)?;
    // A numbered item can carry a checkbox too, and so does the one after it.
    let boxed = match found.kind {
        Kind::Ordered(_) => checkbox(&line[found.length..]),
        _ => None,
    };
    let length = found.length + boxed.unwrap_or(0);
    if found.space.is_empty() || at < start + length {
        return None;
    }
    if line[length..].trim().is_empty() {
        // An empty item steps out to the list around it, or out of the list.
        let parent = parent(words, start, width(found.indent));
        let marker = parent.map_or_else(String::new, |parent| following(&parent));
        let caret = start + marker.len();
        let mut new = format!("{}{marker}{}", &words[..start], &words[end..]);
        if let Some(parent) = parent
            && let Kind::Ordered(delimiter) = parent.kind
        {
            let next = number(parent.marker) + 1;
            renumber(&mut new, caret, width(parent.indent), delimiter, next + 1);
        }
        return Some(Change::between(words, &new, caret));
    }
    let unchecked = if boxed.is_some() { "[ ] " } else { "" };
    let text = format!("\n{}{unchecked}", following(&found));
    let caret = at + text.len();
    let mut new = format!("{}{text}{}", &words[..at], &words[at..]);
    if let Kind::Ordered(delimiter) = found.kind {
        let next = number(found.marker) + 1;
        let done = new[caret..]
            .find('\n')
            .map_or(new.len(), |found| caret + found);
        renumber(&mut new, done, width(found.indent), delimiter, next + 1);
    }
    Some(Change::between(words, &new, caret))
}

/// Columns of an indent; a tab goes to the next fourth.
fn width(indent: &str) -> usize {
    indent.bytes().fold(0, |column, byte| match byte {
        b'\t' => column + 4 - column % 4,
        _ => column + 1,
    })
}

/// The item a nested one hangs under: the nearest above with less indent.
fn parent(words: &str, start: usize, inner: usize) -> Option<Item<'_>> {
    let above = words[..start].strip_suffix('\n')?;
    for line in above.rsplit('\n') {
        let found = item(line)?;
        if width(found.indent) < inner {
            return Some(found);
        }
    }
    None
}

/// The number after a marker's, padded as it was.
fn after(marker: &str) -> String {
    let digits = marker.len() - 1;
    let next = format!("{:0digits$}", number(marker) + 1);
    let next = if next.len() <= 9 {
        &next
    } else {
        &marker[..digits]
    };
    format!("{next}{}", &marker[digits..])
}

/// The start of the item after one.
fn following(found: &Item<'_>) -> String {
    let indent = found.indent;
    match found.kind {
        Kind::Ordered(_) => format!("{indent}{} ", after(found.marker)),
        Kind::Task => format!("{indent}{} [ ] ", found.marker),
        Kind::Bullet(_) => format!("{indent}{} ", found.marker),
    }
}

/// Counts the numbered items after the line that ends at `from` on from `next`. An item whose
/// number grew takes the lines nested in it along.
fn renumber(words: &mut String, from: usize, level: usize, delimiter: u8, mut next: u64) {
    let mut at = from;
    let mut grown = 0;
    while at < words.len() {
        let start = at + 1;
        let end = words[start..]
            .find('\n')
            .map_or(words.len(), |found| start + found);
        let line = &words[start..end];
        let inner = width(&line[..blanks(line)]);
        if line.trim().is_empty() || inner < level {
            return;
        }
        if inner > level {
            words.insert_str(start, &" ".repeat(grown));
            at = end + grown;
            continue;
        }
        let Some(found) = item(line).filter(|found| found.kind == Kind::Ordered(delimiter)) else {
            return;
        };
        let digits = found.marker.len() - 1;
        let written = format!(
            "{next:0width$}",
            width = if found.marker.starts_with('0') {
                digits
            } else {
                0
            }
        );
        grown = written.len().saturating_sub(digits);
        let marker = start + found.indent.len();
        let length = written.len();
        words.replace_range(marker..marker + digits, &written);
        at = end + length - digits;
        next += 1;
    }
}

/// What a clipboard's text reads as: no mark at its start, and one kind of line break.
#[must_use]
pub fn plain(text: &str) -> String {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// Whether a line is something else than prose.
fn block_syntax(line: &str) -> bool {
    rule(line)
        || heading(line)
        || quote(line).is_some()
        || item(line).is_some()
        || opening(line).is_some()
}

/// Several lines pasted where a list item's words begin continue its list: a list of the same kind
/// gives its items, and plain lines become one item each.
fn paste_items(words: &str, from: usize, to: usize, text: &str) -> Option<Change> {
    let (start, _) = line_at(words, from);
    let line = &words[start..line_at(words, from).1];
    let here = item(line).filter(|here| !rule(line) && from == start + here.length)?;
    let lines: Vec<&str> = text.split('\n').collect();
    let full = lines
        .iter()
        .rposition(|line| !line.is_empty())
        .map_or(0, |last| last + 1);
    let first = lines.first().and_then(|line| item(line));
    // A pasted list of the kind the caret is in.
    let level = first.map(|first| width(first.indent));
    let same = first.is_some_and(|first| {
        let kinds = matches!(
            (first.kind, here.kind),
            (Kind::Task, Kind::Task)
                | (Kind::Bullet(_), Kind::Bullet(_))
                | (Kind::Ordered(_), Kind::Ordered(_))
        );
        kinds
            && lines[..full].iter().all(|line| {
                item(line).is_some_and(|one| {
                    width(one.indent) > width(first.indent)
                        || (Some(width(one.indent)) == level && one.kind == first.kind)
                })
            })
    });
    let prose = lines.iter().all(|line| !block_syntax(line));
    if lines.len() < 2 || !(same || prose) {
        return None;
    }
    // What a further item of the caret's list starts with.
    let fresh = match here.kind {
        Kind::Task => format!("{}{}{}[ ] ", here.indent, here.marker, here.space),
        _ => format!("{}{}{}", here.indent, here.marker, here.space),
    };
    let ordered = matches!(here.kind, Kind::Ordered(_));
    let mut count = number_of(&here);
    let mut items = Vec::with_capacity(lines.len());
    for (index, line) in lines.iter().enumerate() {
        let pasted = (same && index < full).then(|| item(line)).flatten();
        items.push(match pasted {
            Some(pasted) => {
                let indented = format!("{}{line}", here.indent);
                let top = Some(width(pasted.indent)) == level;
                match (ordered && top, pasted.kind) {
                    (true, Kind::Ordered(_)) => {
                        let at = here.indent.len() + pasted.indent.len();
                        let marker = count_marker(here.marker, count);
                        count += 1;
                        format!(
                            "{}{marker}{}",
                            &indented[..at],
                            &indented[at + pasted.marker.len()..]
                        )
                    }
                    _ => indented,
                }
            }
            None => {
                let prefix = if index == 0 {
                    &line_prefix(&here, words, start)
                } else {
                    &fresh
                };
                let mut prefix = prefix.clone();
                if ordered {
                    let marker = count_marker(here.marker, count);
                    count += 1;
                    prefix = format!(
                        "{}{marker}{}",
                        here.indent,
                        &prefix[here.indent.len() + here.marker.len()..]
                    );
                }
                format!("{prefix}{line}")
            }
        });
    }
    let joined = items.join("\n");
    let caret = start + joined.len();
    let mut new = format!("{}{joined}{}", &words[..start], &words[to..]);
    if let Kind::Ordered(delimiter) = here.kind {
        let done = new[caret..]
            .find('\n')
            .map_or(new.len(), |found| caret + found);
        renumber(&mut new, done, width(here.indent), delimiter, count);
    }
    Some(Change::between(words, &new, caret))
}

fn number_of(found: &Item<'_>) -> u64 {
    match found.kind {
        Kind::Ordered(_) => number(found.marker),
        _ => 0,
    }
}

fn count_marker(marker: &str, count: u64) -> String {
    let digits = marker.len() - 1;
    let padded = if marker.starts_with('0') { digits } else { 0 };
    format!("{count:0padded$}{}", &marker[digits..])
}

fn line_prefix(found: &Item<'_>, words: &str, start: usize) -> String {
    words[start..start + found.length].to_owned()
}

/// Pasted text in place of `from..to`, as the web app's editor takes it: as it is into code, with
/// its lines going on a list or a quote, and on lines of its own where it is more than prose.
#[must_use]
pub fn paste(words: &str, from: usize, to: usize, text: &str) -> Change {
    let simple = |text: String| {
        let caret = from + text.len();
        Change {
            from,
            to,
            text,
            caret,
        }
    };
    if let Some(block) = block_at(words, from)
        && from > block.open_end
    {
        return paste_code(words, from, to, text, &block)
            .unwrap_or_else(|| simple(text.to_owned()));
    }
    if let Some(change) = paste_items(words, from, to, text) {
        return change;
    }
    let (start, _) = line_at(words, from);
    let (_, end) = line_at(words, to);
    let line = &words[start..line_at(words, from).1];
    if let Some(prefix) = quote(line)
        && from >= start + prefix.len()
    {
        return simple(text.replace('\n', &format!("\n{prefix}")));
    }
    // In a list the other lines stay the text they are.
    if item(line).is_some() && from > start {
        return simple(text.to_owned());
    }
    let mut out = String::new();
    let first = text.split('\n').next().unwrap_or_default();
    if from > start && block_syntax(first) {
        out.push('\n');
    }
    out.push_str(text);
    let caret = from + out.len();
    let last = text.rsplit('\n').next().unwrap_or_default();
    let ends_block = block_syntax(last) || blocks(text).iter().any(|block| block.end == text.len());
    if to < end && ends_block {
        out.push('\n');
    }
    Change {
        from,
        to,
        text: out,
        caret,
    }
}

/// A paste into code that holds a line which would end the block: the block's fences grow.
fn paste_code(words: &str, from: usize, to: usize, text: &str, block: &Block) -> Option<Change> {
    let longest = (text.split('\n'))
        .map(|line| line.trim_start_matches(' '))
        .filter(|line| closes(line, block.mark, block.fence))
        .map(|line| line.bytes().take_while(|byte| *byte == block.mark).count())
        .max()?;
    let (close, close_end) = block.close.filter(|(close, _)| to < *close)?;
    let fence = char::from(block.mark).to_string().repeat(longest + 1);
    let head = format!(
        "{fence}{}{}{text}",
        block.info(words),
        &words[block.open_end..from]
    );
    let caret = block.start + head.len();
    let new = format!(
        "{}{head}{}{fence}{}",
        &words[..block.start],
        &words[to..close],
        &words[close_end..]
    );
    Some(Change::between(words, &new, caret))
}

/// Whether pasted text in place of `from..to` would make the message too long.
#[must_use]
pub fn too_long(words: &str, from: usize, to: usize, text: &str) -> bool {
    let units = |text: &str| text.encode_utf16().count();
    units(words) - units(&words[from..to]) + units(text) > MAX_CHARS
}

/// Whether pasted text is attached as a file rather than written into the message.
#[must_use]
pub fn becomes_file(words: &str, from: usize, to: usize, text: &str) -> bool {
    !text.is_empty()
        && (too_long(words, from, to, text)
            || text.encode_utf16().count() >= PASTE_FILE_BYTES
            || text.len() >= PASTE_FILE_BYTES)
}

/// The name of the next file of pasted text, beside files of these names.
#[must_use]
pub fn file_name<'a>(taken: impl Iterator<Item = &'a str>) -> String {
    let taken: Vec<String> = taken.map(str::to_lowercase).collect();
    let mut name = "pasted-text.txt".to_owned();
    let mut count = 2;
    while taken.contains(&name) {
        name = format!("pasted-text-{count}.txt");
        count += 1;
    }
    name
}

/// The languages a code block is offered, by the word written after its fence.
pub const LANGUAGES: [(&str, &str); 43] = [
    ("", "Plain text"),
    ("asm", "Assembly"),
    ("bash", "Bash"),
    ("c", "C"),
    ("cpp", "C++"),
    ("csharp", "C#"),
    ("css", "CSS"),
    ("dart", "Dart"),
    ("diff", "Diff"),
    ("dockerfile", "Dockerfile"),
    ("elixir", "Elixir"),
    ("go", "Go"),
    ("graphql", "GraphQL"),
    ("haskell", "Haskell"),
    ("html", "HTML"),
    ("java", "Java"),
    ("javascript", "JavaScript"),
    ("json", "JSON"),
    ("jsx", "JSX"),
    ("kotlin", "Kotlin"),
    ("lua", "Lua"),
    ("markdown", "Markdown"),
    ("php", "PHP"),
    ("powershell", "PowerShell"),
    ("python", "Python"),
    ("r", "R"),
    ("ruby", "Ruby"),
    ("rust", "Rust"),
    ("scala", "Scala"),
    ("scss", "SCSS"),
    ("sql", "SQL"),
    ("svelte", "Svelte"),
    ("swift", "Swift"),
    ("systemverilog", "SystemVerilog"),
    ("toml", "TOML"),
    ("tsx", "TSX"),
    ("typescript", "TypeScript"),
    ("verilog", "Verilog"),
    ("vhdl", "VHDL"),
    ("vue", "Vue"),
    ("xml", "XML"),
    ("yaml", "YAML"),
    ("zig", "Zig"),
];

const ALIASES: [(&str, &str); 19] = [
    ("assembly", "asm"),
    ("cs", "csharp"),
    ("c#", "csharp"),
    ("c++", "cpp"),
    ("js", "javascript"),
    ("md", "markdown"),
    ("plaintext", ""),
    ("py", "python"),
    ("rb", "ruby"),
    ("rs", "rust"),
    ("s", "asm"),
    ("sh", "bash"),
    ("shell", "bash"),
    ("sv", "systemverilog"),
    ("system-verilog", "systemverilog"),
    ("text", ""),
    ("ts", "typescript"),
    ("txt", ""),
    ("yml", "yaml"),
];

/// The first word of what follows a fence.
#[must_use]
pub fn language_of(info: &str) -> &str {
    info.split_whitespace().next().unwrap_or_default()
}

/// The listed language a word means.
#[must_use]
pub fn language(word: &str) -> Option<(&'static str, &'static str)> {
    let word = word.to_lowercase();
    let id =
        (ALIASES.iter().find(|(alias, _)| *alias == word)).map_or(word.as_str(), |found| found.1);
    LANGUAGES.into_iter().find(|(listed, _)| *listed == id)
}

/// A language's name; one that is not listed is shown as it is written.
#[must_use]
pub fn language_label(word: &str) -> &str {
    language(word).map_or(word, |(_, label)| label)
}

/// The languages a search finds, the one its alias names first.
#[must_use]
pub fn matching_languages(query: &str) -> Vec<(&'static str, &'static str)> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return LANGUAGES.to_vec();
    }
    let aliased = language(&needle);
    let matches = LANGUAGES.into_iter().filter(|one @ (id, label)| {
        Some(*one) != aliased && (label.to_lowercase().contains(&needle) || id.contains(&needle))
    });
    aliased.into_iter().chain(matches).collect()
}

/// What follows a fence once a language is chosen: the rest of the line stays.
#[must_use]
pub fn with_language(info: &str, chosen: &str) -> String {
    let leading = &info[..info.len() - info.trim_start().len()];
    let rest = &info[leading.len() + language_of(info).len()..];
    if !chosen.is_empty() {
        format!("{leading}{chosen}{rest}")
    } else if rest.trim().is_empty() {
        String::new()
    } else {
        format!("{leading}text{rest}")
    }
}

#[cfg(test)]
mod tests;
