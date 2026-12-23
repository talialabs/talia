//! The words a voice is given for an answer's Markdown (`readAloudSpeech` of upstream's
//! `readAloud.ts`) and the pieces they go in (`splitReadAloudSpans`). Not ported: emoji names,
//! formulas as words, bare file paths in running text, and Codex's citations.

use rune_markdown::{Event, Options, Parser, Tag, TagEnd};

use crate::file_link;

/// A character, and whether it was put in for the voice and is not the answer's own.
type Run = Vec<(char, bool)>;

fn own(words: &str) -> Run {
    words.chars().map(|letter| (letter, false)).collect()
}

fn added(words: &str) -> Run {
    words.chars().map(|letter| (letter, true)).collect()
}

/// Words put in for something shown otherwise, set apart by spaces the answer does not have.
fn padded(mut run: Run) -> Run {
    run.insert(0, (' ', true));
    run.push((' ', true));
    run
}

fn space(letter: char) -> bool {
    letter.is_whitespace() || letter == '\u{feff}'
}

const fn pause(letter: char) -> bool {
    matches!(letter, ',' | '.' | ';' | ':' | '!' | '?' | '…')
}

/// Whether a sentence is over, with any closing quotes and brackets after its mark.
fn ended(sentence: &str) -> bool {
    let bare = sentence.trim_end_matches(['"', '\'', '”', '’', ')', ']', '）', '」', '』']);
    bare.ends_with([
        '.', '!', '?', '؟', '۔', '।', '॥', '…', ':', ';', '。', '！', '？', '：', '；',
    ])
}

/// Adds a block's words to what is spoken: one sentence a line.
fn speak(text: &mut String, run: &Run) {
    for part in run.split(|(letter, _)| *letter == '\n') {
        let mut line: Run = Vec::new();
        for (index, &(letter, put)) in part.iter().enumerate() {
            let blank = space(letter);
            if blank && line.last().is_some_and(|last| last.0 == ' ') {
                // A space the answer has after padding is its own.
                if !put && let Some(last) = line.last_mut() {
                    last.1 = false;
                }
                continue;
            }
            // Padding before a mark is taken back; a space the answer has there stays.
            let next = part.get(index + 1).map_or(' ', |next| next.0);
            let own_space = line.last().is_none_or(|last| !last.1)
                || line.len() >= 2 && pause(line[line.len() - 2].0);
            if pause(letter)
                && space(next)
                && line.last().is_some_and(|last| last.0 == ' ')
                && !own_space
            {
                line.pop();
            }
            line.push((if blank { ' ' } else { letter }, put));
        }
        let words: String = line.iter().map(|(letter, _)| *letter).collect();
        let sentence = words.trim_matches(space);
        if sentence.is_empty() {
            continue;
        }
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(sentence);
        if !ended(sentence) {
            text.push('.');
        }
    }
}

/// Apple's names for the key symbols of shortcuts.
const fn key_name(key: char) -> Option<&'static str> {
    Some(match key {
        '⌘' => "Command",
        '⌥' => "Option",
        '⇧' => "Shift",
        '⌃' => "Control",
        '⎋' => "Escape",
        '⏎' | '↵' => "Return",
        '⌫' => "Delete",
        '⌦' => "Forward Delete",
        '⇥' => "Tab",
        '↑' => "Up",
        '↓' => "Down",
        '←' => "Left",
        '→' => "Right",
        _ => return None,
    })
}

/// Text with its key symbols said by name. An arrow is a key only after a modifier.
fn keys(words: &str) -> Run {
    let mut run = Run::new();
    let mut letters = words.chars().peekable();
    while let Some(letter) = letters.next() {
        let mut held = Vec::new();
        if matches!(letter, '⌘' | '⌥' | '⇧' | '⌃') {
            held.push(letter);
            while let Some(&more) = letters.peek()
                && matches!(more, '⌘' | '⌥' | '⇧' | '⌃')
            {
                held.push(more);
                letters.next();
            }
            if let Some(&arrow) = letters.peek()
                && matches!(arrow, '↑' | '↓' | '←' | '→')
            {
                held.push(arrow);
                letters.next();
            }
        } else if matches!(letter, '⎋' | '⏎' | '↵' | '⌫' | '⌦' | '⇥') {
            held.push(letter);
        } else {
            run.push((letter, false));
            continue;
        }
        let names: Vec<&str> = held.into_iter().filter_map(key_name).collect();
        run.extend(padded(own(&names.join(" "))));
    }
    run
}

/// The line a path ends with, and the last line of a range: `:10`, `:10-20`, `#L10-L20`.
fn lines_of(href: &str) -> Vec<u32> {
    let tail = href
        .rsplit_once("#L")
        .map(|(_, tail)| tail)
        .or_else(|| href.rsplit_once(':').map(|(_, tail)| tail));
    let Some(tail) = tail else { return Vec::new() };
    let numbers = tail.split('-').map(|part| {
        let part = part.trim_start_matches('L');
        part.split('C').next().unwrap_or_default().parse::<u32>()
    });
    numbers.collect::<Result<_, _>>().unwrap_or_default()
}

/// A file as it is said: its name, then the lines a chip shows after it.
fn file(href: &str) -> Option<Run> {
    let target = file_link::target(href, "")?;
    let name = target.path.rsplit('/').next()?.to_owned();
    let mut run = own(&name);
    let mut lines = lines_of(href);
    if target.line.is_none() {
        lines.clear();
    } else if lines.len() != 2 {
        lines = target.line.into_iter().collect();
    }
    for (index, line) in lines.iter().enumerate() {
        let word = if index > 0 {
            "to"
        } else if lines.len() > 1 {
            "lines"
        } else {
            "line"
        };
        run.extend(added(&format!(" {word} {line}")));
    }
    Some(run)
}

/// [`file`] of a path inline code names. A bare `Makefile:3` is a file here, where a link of one
/// word is not.
fn in_code(path: &str) -> Option<Run> {
    if path.contains('/') {
        file(path)
    } else {
        file(&format!("./{path}"))
    }
}

/// The path inline code names, when it reads as one (`inlineCodeFilePathCandidate`, the usual
/// cases).
fn path_in_code(code: &str) -> Option<&str> {
    let code = code.trim();
    if code.is_empty() || code.contains(['`', '<', '>']) || code.chars().any(space) {
        return None;
    }
    let positioned = !lines_of(code).is_empty();
    let path = match code.rsplit_once("#L") {
        Some((path, _)) if positioned => path,
        _ if positioned => code.split(':').next()?,
        _ => code,
    };
    if path.contains(['#', '?']) || !positioned && !path.contains('/') {
        return None;
    }
    if path.split('/').any(|part| part == "..." || part == "…") {
        return None;
    }
    if path.starts_with('/') || path.starts_with("./") || path.starts_with("../") {
        return (!path.trim_matches(['/', '.']).is_empty()).then_some(code);
    }
    if path.starts_with('$') || path.contains(['&', '\'', ',', '!', '%']) {
        return None;
    }
    let host = path.split('/').next().is_some_and(|first| {
        first == "localhost"
            || [".com", ".org", ".io", ".net", ".dev"]
                .iter()
                .any(|end| first.ends_with(end))
    });
    let name = path.rsplit('/').next()?;
    let extension = name.rsplit_once('.').is_some_and(|(_, extension)| {
        !extension.is_empty() && extension.chars().any(|letter| letter.is_ascii_alphabetic())
    });
    let known = matches!(
        name,
        "Makefile" | "Dockerfile" | "LICENSE" | "README" | "Gemfile" | "Procfile" | "Rakefile"
    );
    (!host && (extension || known)).then_some(code)
}

/// Whether a link's label only repeats its path, so that the link reads as a file
/// (`isMarkdownFileLinkLabel`, the usual cases).
fn names_the_file(label: &str, href: &str) -> bool {
    let Some(target) = file_link::target(href, "") else {
        return false;
    };
    let label = label.trim().trim_start_matches("./");
    let label = match label.split_once(':') {
        Some((path, _)) if !lines_of(label).is_empty() => path,
        _ => label,
    };
    let label = label.trim_end_matches('/');
    !label.is_empty() && (target.path == label || target.path.ends_with(&format!("/{label}")))
}

fn percent_decoded(words: &str) -> String {
    let mut out = Vec::with_capacity(words.len());
    let mut bytes = words.as_bytes();
    while let Some((&byte, rest)) = bytes.split_first() {
        let code = (byte == b'%')
            .then(|| rest.get(..2))
            .flatten()
            .and_then(|hex| std::str::from_utf8(hex).ok())
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match code {
            Some(code) => {
                out.push(code);
                bytes = &rest[2..];
            }
            None => {
                out.push(byte);
                bytes = rest;
            }
        }
    }
    let decoded = String::from_utf8(out).unwrap_or_else(|_| words.to_owned());
    decoded.replace(char::is_control, " ")
}

/// A place on a code host as words.
fn place(host: &str, path: &[&str]) -> Option<String> {
    let site = match host {
        "github.com" => "GitHub",
        "gitlab.com" => "GitLab",
        _ => return None,
    };
    if path.is_empty() {
        return None;
    }
    let gitlab = site == "GitLab";
    // GitLab nests groups, and puts `-` between a project and its pages.
    let dash = if gitlab {
        path.iter().position(|part| *part == "-")
    } else {
        None
    };
    let dash = dash.filter(|at| *at > 0);
    let project = match dash {
        Some(at) => &path[..at],
        None if gitlab => path,
        None => &path[..path.len().min(2)],
    };
    let after = dash.map_or(project.len(), |at| at + 1);
    let mut rest = path.get(after..).unwrap_or_default().iter().copied();
    let (kind, id) = (rest.next(), rest.next());
    let repo = project.last()?;
    let words = match (kind, id) {
        (Some("pull"), Some(id)) => format!("{repo} pull request {id}"),
        (Some("merge_requests"), Some(id)) => format!("{repo} merge request {id}"),
        (Some("issues"), Some(id)) => format!("{repo} issue {id}"),
        (Some("commit"), Some(id)) => {
            let short: String = id.chars().take(7).collect();
            format!("{repo} commit {short}")
        }
        (Some("blob"), _) => match rest.last() {
            Some(file) => format!("{} in {repo}", percent_decoded(file)),
            None => format!("{repo} on {site}"),
        },
        _ => format!("{repo} on {site}"),
    };
    Some(words)
}

/// A bare web address as words: a place on a code host, a short address, or else its host.
fn address(href: &str) -> Option<String> {
    let rest = ["http://", "https://"].iter().find_map(|scheme| {
        let head = href.get(..scheme.len())?;
        head.eq_ignore_ascii_case(scheme)
            .then(|| &href[scheme.len()..])
    })?;
    let end = rest.find(['?', '#']).unwrap_or(rest.len());
    let (before, query) = rest.split_at(end);
    let (authority, path) = before.split_once('/').unwrap_or((before, ""));
    let authority = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let host = match authority.rsplit_once(':') {
        Some((host, port)) if port.chars().all(|c| c.is_ascii_digit()) => host,
        _ => authority,
    };
    if host.is_empty() {
        return None;
    }
    let host = host.to_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host);
    let path: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    if let Some(words) = place(host, &path) {
        return Some(words);
    }
    let mut short = vec![host];
    short.extend(&path);
    let short = short.join("/");
    let whole = query.is_empty() && path.len() <= 1 && short.encode_utf16().count() <= 32;
    Some(if whole { short } else { host.to_owned() })
}

fn options() -> Options {
    Options::ENABLE_TABLES
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_GFM
        | Options::ENABLE_AUTOLINKS
}

/// A link that is being read: its address, and what its label says so far.
struct Link {
    href: String,
    label: String,
    words: Run,
}

#[derive(Default)]
struct Reading {
    text: String,
    /// The block or the table cell being gathered.
    run: Run,
    cells: Vec<Run>,
    links: Vec<Link>,
}

impl Reading {
    fn push(&mut self, run: Run) {
        match self.links.last_mut() {
            Some(link) => link.words.extend(run),
            None => self.run.extend(run),
        }
    }

    fn label(&mut self, words: &str) {
        for link in &mut self.links {
            link.label.push_str(words);
        }
    }

    /// The gathered words are a block of their own.
    fn flush(&mut self) {
        let run = std::mem::take(&mut self.run);
        speak(&mut self.text, &run);
    }

    fn cell(&mut self) {
        let run = std::mem::take(&mut self.run);
        let start = run.iter().position(|(letter, _)| !space(*letter));
        let end = run.iter().rposition(|(letter, _)| !space(*letter));
        if let (Some(start), Some(end)) = (start, end) {
            self.cells.push(run[start..=end].to_vec());
        }
    }

    fn row(&mut self) {
        let mut run = Run::new();
        for (index, cell) in std::mem::take(&mut self.cells).into_iter().enumerate() {
            if index > 0 {
                run.extend(added(", "));
            }
            run.extend(cell);
        }
        speak(&mut self.text, &run);
    }

    fn close_link(&mut self) {
        let Some(link) = self.links.pop() else { return };
        let as_file = names_the_file(&link.label, &link.href).then(|| file(&link.href));
        let bare = [
            link.label.clone(),
            format!("http://{}", link.label),
            format!("https://{}", link.label),
        ]
        .contains(&link.href);
        let run = match as_file.flatten() {
            Some(run) => run,
            None => match bare.then(|| address(&link.href)).flatten() {
                Some(words) => padded(own(&words)),
                None => link.words,
            },
        };
        self.push(run);
    }
}

/// The footnotes something refers to: a note nothing points at is not shown, so not read.
fn referred(markdown: &str) -> Vec<String> {
    if !markdown.contains("[^") {
        return Vec::new();
    }
    let events = Parser::new_ext(markdown, options());
    let names = events.filter_map(|event| match event {
        Event::FootnoteReference(name) => Some(name.to_string()),
        _ => None,
    });
    names.collect()
}

/// The answer as plain sentences, one a line.
#[must_use]
pub fn speech(markdown: &str, skip_code_blocks: bool) -> String {
    let notes = referred(markdown);
    let mut reading = Reading::default();
    // Inside a block that is not read, and how deep.
    let mut skipped = 0_usize;
    let mut code: Option<String> = None;
    for event in Parser::new_ext(markdown, options()) {
        if skipped > 0 {
            match event {
                Event::Start(_) => skipped += 1,
                Event::End(_) => skipped -= 1,
                _ => {}
            }
            continue;
        }
        match event {
            Event::Start(tag) => match tag {
                Tag::Emphasis | Tag::Strong | Tag::Strikethrough => {}
                Tag::Image { .. } | Tag::HtmlBlock => skipped = 1,
                Tag::Link { dest_url, .. } => reading.links.push(Link {
                    href: dest_url.to_string(),
                    label: String::new(),
                    words: Run::new(),
                }),
                Tag::CodeBlock(kind) => {
                    reading.flush();
                    let diagram = matches!(
                        &kind,
                        rune_markdown::CodeBlockKind::Fenced(language)
                            if language.split_whitespace().next() == Some("mermaid")
                    );
                    if skip_code_blocks || diagram {
                        skipped = 1;
                    } else {
                        code = Some(String::new());
                    }
                }
                Tag::FootnoteDefinition(name) => {
                    reading.flush();
                    if !notes.iter().any(|note| note.as_str() == name.as_ref()) {
                        skipped = 1;
                    }
                }
                Tag::TableCell => reading.run.clear(),
                _ => reading.flush(),
            },
            Event::End(end) => match end {
                TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough => {}
                TagEnd::Link => reading.close_link(),
                TagEnd::CodeBlock => {
                    if let Some(code) = code.take() {
                        speak(&mut reading.text, &own(code.trim_end_matches('\n')));
                    }
                }
                TagEnd::TableCell => reading.cell(),
                TagEnd::TableHead | TagEnd::TableRow => reading.row(),
                _ => reading.flush(),
            },
            Event::Text(words) => match &mut code {
                Some(code) => code.push_str(&words),
                None => {
                    reading.label(&words);
                    let run = keys(&words);
                    reading.push(run);
                }
            },
            Event::Code(words) => {
                reading.label(&words);
                let linked = !reading.links.is_empty();
                let chip = (!linked).then(|| path_in_code(&words).and_then(in_code));
                let run = chip.flatten().unwrap_or_else(|| keys(&words));
                reading.push(run);
            }
            Event::SoftBreak | Event::HardBreak => reading.push(added("\n")),
            Event::InlineHtml(html) | Event::Html(html) => {
                let tag = html.trim_start_matches('<').trim_start_matches('/');
                let br = tag
                    .get(..2)
                    .is_some_and(|name| name.eq_ignore_ascii_case("br"));
                if br && tag[2..].starts_with([' ', '/', '>', '\t', '\n']) {
                    reading.push(added("\n"));
                }
            }
            Event::Rule => reading.flush(),
            _ => {}
        }
    }
    reading.flush();
    reading.text
}

/// Where the last sentence within `limit` units of `rest` ends.
fn sentence_end(rest: &[u16], limit: usize) -> Option<usize> {
    let letters: Vec<(usize, char)> = {
        let mut at = 0;
        let decoded = char::decode_utf16(rest.iter().copied().take(limit + 1));
        decoded
            .map(|letter| {
                let letter = letter.unwrap_or(char::REPLACEMENT_CHARACTER);
                let here = at;
                at += letter.len_utf16();
                (here, letter)
            })
            .collect()
    };
    let closing = |letter: char| matches!(letter, '"' | '\'' | '”' | '’' | ')' | ']');
    let mut found = None;
    let mut index = 0;
    while index < letters.len() {
        let letter = letters[index].1;
        let mut after = index + 1;
        let ends = match letter {
            '.' | '!' | '?' => {
                while letters.get(after).is_some_and(|next| closing(next.1)) {
                    after += 1;
                }
                letters.get(after).is_some_and(|next| space(next.1))
            }
            '؟' | '۔' | '।' | '॥' => letters.get(after).is_some_and(|next| space(next.1)),
            '。' | '！' | '？' => {
                let close = |letter: char| closing(letter) || matches!(letter, '）' | '」' | '』');
                while letters.get(after).is_some_and(|next| close(next.1)) {
                    after += 1;
                }
                true
            }
            _ => false,
        };
        if ends {
            let end = letters
                .get(after)
                .map_or(rest.len().min(limit + 1), |next| next.0);
            if end <= limit {
                found = Some(end);
            }
        }
        index = if ends { after } else { index + 1 };
    }
    found
}

/// The pieces a text is spoken in, none longer than `limit` UTF-16 units, cut at the end of a
/// sentence where there is one.
#[must_use]
pub fn pieces(text: &str, limit: usize) -> Vec<String> {
    let limit = limit.max(2);
    let mut rest: Vec<u16> = text.trim().encode_utf16().collect();
    let mut out = Vec::new();
    let trimmed = |units: &[u16]| String::from_utf16_lossy(units).trim().to_owned();
    while rest.len() > limit {
        let at = sentence_end(&rest, limit).or_else(|| {
            let blank = u16::from(b' ');
            rest[..limit].iter().rposition(|unit| *unit == blank)
        });
        let mut at = at.filter(|at| *at > 0).unwrap_or(limit);
        // Not in the middle of a pair.
        if (0xD800..0xDC00).contains(&rest[at - 1]) && at > 1 {
            at -= 1;
        }
        out.push(trimmed(&rest[..at]));
        rest = trimmed(&rest[at..]).encode_utf16().collect();
    }
    if !rest.is_empty() {
        out.push(String::from_utf16_lossy(&rest));
    }
    out
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    fn recorded() -> Value {
        let text = include_str!("../../tests/upstream/expected/read_aloud.json");
        serde_json::from_str(text).unwrap()
    }

    #[test]
    fn an_answer_is_spoken_as_upstream_speaks_it() {
        let mut wrong = Vec::new();
        for case in recorded()["speech"].as_array().unwrap() {
            let answer = case[0].as_str().unwrap();
            for (skip, expected) in [(true, &case[1]), (false, &case[2])] {
                let spoken = speech(answer, skip);
                if spoken != expected.as_str().unwrap() {
                    wrong.push(format!(
                        "{answer:?} {skip}\n  ours   {spoken:?}\n  theirs {expected}"
                    ));
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    #[test]
    fn a_long_text_is_cut_where_upstream_cuts_it() {
        for case in recorded()["pieces"].as_array().unwrap() {
            let ours = pieces(case[0].as_str().unwrap(), 40);
            assert_eq!(serde_json::json!(ours), case[1], "{}", case[0]);
        }
    }
}
