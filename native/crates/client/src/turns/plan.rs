//! A plan the agent proposes, as the web app's card shows and exports it (`proposedPlan.ts` and
//! `proposedPlanText.ts`), and the mode a thread is in. The tests compare with what upstream's code
//! makes of the same plans.

use serde_json::{Value, json};

/// A plan longer than this, or with more lines, is shown cut.
const LONG: usize = 900;
const MANY_LINES: usize = 20;
/// How many lines that hold something the cut plan has.
const PREVIEW_LINES: usize = 10;
/// Room for `.md` and a browser's ` (1)` in a file name of 255 bytes.
const NAME_BYTES: usize = 240;

/// The web app has no plan mode to switch to; a thread that is in it leaves it with its next message.
#[must_use]
pub fn leave_plan_mode(command: &str, thread: &str) -> Value {
    json!({
        "type": "thread.interaction-mode.set",
        "commandId": command,
        "threadId": thread,
        "interactionMode": "default",
    })
}

/// `projects.writeFile`, for "Save to workspace".
#[must_use]
pub fn write_file(cwd: &str, path: &str, contents: &str) -> Value {
    json!({"cwd": cwd, "relativePath": path, "contents": contents})
}

/// Whether the card starts cut.
#[must_use]
pub fn is_long(plan: &str) -> bool {
    plan.encode_utf16().count() > LONG || plan.lines().count() > MANY_LINES
}

/// What is copied, downloaded and saved.
#[must_use]
pub fn export(plan: &str) -> String {
    format!("{}\n", plan.trim_end())
}

struct Heading {
    /// Its first and last line.
    at: usize,
    end: usize,
    text: String,
}

/// The mark a fence opens with, and how far it is indented.
fn fence(line: &str) -> Option<(usize, &str)> {
    let rest = line.trim_start_matches(' ');
    let indent = line.len() - rest.len();
    let mark = rest
        .chars()
        .next()
        .filter(|mark| matches!(mark, '`' | '~'))?;
    let length = rest.len() - rest.trim_start_matches(mark).len();
    let opens = length >= 3 && (mark == '~' || !rest[length..].contains('`'));
    (indent <= 3 && opens).then(|| (indent, &rest[..length]))
}

/// `#` headings: what stands after the marks, without closing marks.
fn atx(line: &str) -> Option<&str> {
    let rest = line.trim_start_matches(' ');
    let marks = rest.len() - rest.trim_start_matches('#').len();
    if line.len() - rest.len() > 3 || !(1..=6).contains(&marks) {
        return None;
    }
    let text = &rest[marks..];
    if !text.is_empty() && !text.starts_with([' ', '\t']) {
        return None;
    }
    let trimmed = text.trim_end_matches([' ', '\t']);
    let without = trimmed.trim_end_matches('#');
    let closed = without.len() < trimmed.len() && without.ends_with([' ', '\t']);
    Some(if closed { without } else { text }.trim())
}

/// The line under a setext heading.
fn underline(line: &str) -> bool {
    let rest = line.trim_start_matches(' ');
    let rest_end = rest.trim_end();
    line.len() - rest.len() <= 3
        && !rest_end.is_empty()
        && (rest_end.bytes().all(|b| b == b'=') || rest_end.bytes().all(|b| b == b'-'))
}

/// A line that can be the text of a setext heading.
fn is_paragraph(line: &str) -> bool {
    let rest = line.trim_start_matches(' ');
    line.len() - rest.len() <= 3
        && !rest.is_empty()
        && !rest.starts_with(['-', '*', '+', '>', '<', '#', '`', '~', '['])
        && !rest.split_once(['.', ')']).is_some_and(|(number, _)| {
            !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
        })
}

/// The headings at the top of the document, not those in code or comments.
fn headings(lines: &[&str]) -> Vec<Heading> {
    let mut found = Vec::new();
    let mut open: Option<&str> = None;
    let mut comment = false;
    // Where the paragraph began that an underline would make a heading.
    let mut paragraph = None;
    for (at, line) in lines.iter().enumerate() {
        if let Some(mark) = open {
            let closes = fence(line).is_some_and(|(_, other)| {
                other.starts_with(mark) && line.trim().len() == other.len()
            });
            if closes {
                open = None;
            }
            continue;
        }
        if comment {
            comment = !line.contains("-->");
            continue;
        }
        if let Some((_, mark)) = fence(line) {
            (open, paragraph) = (Some(mark), None);
        } else if line.trim_start().starts_with("<!--") {
            comment = !line.contains("-->");
            paragraph = None;
        } else if let Some(text) = atx(line) {
            if !text.is_empty() {
                let text = text.to_owned();
                found.push(Heading { at, end: at, text });
            }
            paragraph = None;
        } else if underline(line) && paragraph.is_some() {
            let first: usize = paragraph.take().unwrap_or(at);
            let text = lines[first..at].iter().map(|line| line.trim());
            let text = text.collect::<Vec<_>>().join(" ");
            found.push(Heading {
                at: first,
                end: at,
                text,
            });
        } else if line.trim().is_empty() {
            paragraph = None;
        } else if paragraph.is_none() && is_paragraph(line) {
            paragraph = Some(at);
        }
    }
    found
}

/// Backslash escapes and character references are decoded outside code; the other marks stay.
fn decoded(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut code = false;
    while let Some(next) = rest.chars().next() {
        let after = &rest[next.len_utf8()..];
        if next == '`' {
            code = !code;
        }
        if !code && next == '\\' {
            if let Some(escaped) = after.chars().next().filter(char::is_ascii_punctuation) {
                out.push(escaped);
                rest = &after[1..];
                continue;
            }
        }
        if !code
            && next == '&'
            && let Some((name, after)) = after.split_once(';')
            && let Some(letter) = reference(name)
        {
            out.push(letter);
            rest = after;
            continue;
        }
        out.push(next);
        rest = after;
    }
    out
}

fn reference(name: &str) -> Option<char> {
    if let Some(number) = name.strip_prefix('#') {
        let code = match number.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16).ok()?,
            None => number.parse().ok()?,
        };
        return char::from_u32(code);
    }
    match name {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        "nbsp" => Some('\u{a0}'),
        "mdash" => Some('—'),
        "ndash" => Some('–'),
        _ => None,
    }
}

fn source(plan: &str) -> &str {
    plan.strip_prefix('\u{feff}').unwrap_or(plan)
}

fn lines(text: &str) -> Vec<&str> {
    text.split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect()
}

/// The plan's first heading, as plain words.
#[must_use]
pub fn title(plan: &str) -> Option<String> {
    let first = headings(&lines(source(plan))).into_iter().next()?;
    let title = decoded(&first.text).trim().to_owned();
    (!title.is_empty()).then_some(title)
}

/// The plan without its title and the word "Summary" under it: the card has its own head.
#[must_use]
pub fn shown(plan: &str) -> String {
    let trimmed = source(plan).trim_end();
    let lines = lines(trimmed);
    let mut headings = headings(&lines).into_iter();
    let (heading, next) = (headings.next(), headings.next());

    // What stands before the first words, and the comments there that have something in them.
    let mut start = 0;
    let mut comment_from = None;
    let mut preamble: Vec<(usize, usize)> = Vec::new();
    for line in &lines {
        if comment_from.is_none() {
            let rest = line.trim_start_matches(' ');
            if line.len() - rest.len() <= 3 && rest.starts_with("<!--") {
                comment_from = Some(start);
            }
        }
        if comment_from.is_none() && !line.trim().is_empty() && atx(line) != Some("") {
            break;
        }
        let mut from = 0;
        while let Some(began) = comment_from {
            let Some(end) = line[from..].find("-->") else {
                break;
            };
            let rest = line[from + end + 3..].trim_start();
            if rest.starts_with("<!--") && rest.get(4..).is_some_and(|rest| rest.contains("-->")) {
                from = line.len() - rest.len();
                continue;
            }
            if !preamble.is_empty() || !rest.is_empty() {
                preamble.push((began, start + 1));
            }
            comment_from = None;
        }
        start += 1;
    }
    let first_block = preamble.first().copied();
    if heading.is_none()
        && let Some((from, _)) = first_block
    {
        return lines[from..].join("\n");
    }
    let content = start;
    if let Some(heading) = &heading {
        start = heading.end + 1;
    }
    let blank = |at: usize| lines.get(at).is_some_and(|line| line.trim().is_empty());
    while blank(start) {
        start += 1;
    }
    let summary = |text: &str| text.eq_ignore_ascii_case("summary");
    if lines
        .get(start)
        .and_then(|line| atx(line))
        .is_some_and(summary)
    {
        start += 1;
    } else if let Some(next) = next.filter(|next| next.at == start && summary(&next.text)) {
        start = next.end + 1;
    }
    while blank(start) {
        start += 1;
    }
    let body = lines.get(start..).unwrap_or_default().join("\n");
    if let Some(heading) = heading.filter(|heading| heading.at > content) {
        let from = first_block.map_or(content, |(from, _)| from);
        let mut before = lines[from..heading.at].to_vec();
        while before.last().is_some_and(|line| line.trim().is_empty()) {
            before.pop();
        }
        let before = before.join("\n");
        if body.is_empty() {
            return before;
        }
        // A link definition that nothing names keeps two lists apart.
        let taken: Vec<&str> = [before.as_str(), body.as_str()]
            .iter()
            .flat_map(|text| text.split(|c: char| !c.is_ascii_digit()))
            .collect();
        let label = (0..).find(|label: &usize| !taken.contains(&label.to_string().as_str()));
        return format!("{before}\n\n[{}]: <>\n\n{body}", label.unwrap_or_default());
    }
    if first_block.is_none() {
        return body;
    }
    let preamble: Vec<String> = preamble
        .iter()
        .map(|(from, to)| lines[*from..*to].join("\n"))
        .collect();
    let preamble = preamble.join("\n");
    if body.is_empty() {
        preamble
    } else {
        format!("{preamble}\n\n{body}")
    }
}

/// The beginning of a long plan: its first lines, with an open code block closed.
#[must_use]
pub fn preview(plan: &str) -> String {
    let shown = shown(plan);
    let lines = lines(&shown);
    let mut taken = Vec::new();
    let mut visible = 0;
    let mut more = false;
    for line in &lines {
        // A link definition that only separates is not a line a person sees.
        let separator = line.starts_with('[') && line.ends_with("]: <>");
        let is_visible = !separator && !line.trim().is_empty();
        if is_visible && visible >= PREVIEW_LINES {
            more = true;
            break;
        }
        taken.push((*line).to_owned());
        visible += usize::from(is_visible);
    }
    while taken.last().is_some_and(|line| line.trim().is_empty()) {
        taken.pop();
    }
    if taken.is_empty() {
        let first = headings(&self::lines(source(plan))).into_iter().next();
        return first.map_or_else(
            || "Plan preview unavailable.".to_owned(),
            |first| first.text,
        );
    }
    if more {
        if let Some(close) = open_fence(&lines[..taken.len()]) {
            taken.push(close);
        }
        taken.push(String::new());
        taken.push("...".to_owned());
    }
    taken.join("\n")
}

/// The line that closes the code block still open at the end of these lines.
fn open_fence(lines: &[&str]) -> Option<String> {
    let mut open: Option<(usize, &str)> = None;
    for line in lines {
        match (open, fence(line.trim_start())) {
            (Some((_, mark)), Some((_, other)))
                if other.starts_with(mark) && line.trim().len() == other.len() =>
            {
                open = None;
            }
            (None, Some((_, mark))) => {
                let indent = line.len() - line.trim_start().len();
                open = Some((indent, mark));
            }
            _ => {}
        }
    }
    open.map(|(indent, mark)| format!("{}{mark}", " ".repeat(indent)))
}

/// An accented Latin letter without its accent.
fn plain(letter: char) -> char {
    match letter {
        'à'..='å' | 'ā' | 'ă' | 'ą' => 'a',
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => 'c',
        'ď' => 'd',
        'è'..='ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => 'e',
        'ĝ' | 'ğ' | 'ġ' | 'ģ' => 'g',
        'ĥ' => 'h',
        'ì'..='ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' => 'i',
        'ĵ' => 'j',
        'ķ' => 'k',
        'ĺ' | 'ļ' | 'ľ' => 'l',
        'ñ' | 'ń' | 'ņ' | 'ň' => 'n',
        'ò'..='ö' | 'ō' | 'ŏ' | 'ő' => 'o',
        'ŕ' | 'ŗ' | 'ř' => 'r',
        'ś' | 'ŝ' | 'ş' | 'š' => 's',
        'ţ' | 'ť' => 't',
        'ù'..='ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => 'u',
        'ŵ' => 'w',
        'ý' | 'ÿ' | 'ŷ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        other => other,
    }
}

/// The name a downloaded or saved plan gets.
#[must_use]
pub fn file_name(plan: &str) -> String {
    const DROPPED: &str = "`'\".,!?()[]{}";
    let title = title(plan).unwrap_or_else(|| "plan".to_owned());
    let mut name = String::new();
    for letter in title.chars().flat_map(char::to_lowercase).map(plain) {
        if DROPPED.contains(letter) {
            continue;
        }
        if letter.is_alphanumeric() {
            name.push(letter);
        } else if !name.is_empty() && !name.ends_with('-') {
            name.push('-');
        }
    }
    name.truncate(name.floor_char_boundary(NAME_BYTES));
    let name = name.trim_end_matches('-');
    // Windows keeps these names for devices, also with an ending.
    let device = matches!(name, "con" | "prn" | "aux" | "nul")
        || name
            .strip_prefix("com")
            .or_else(|| name.strip_prefix("lpt"))
            .is_some_and(|port| matches!(port.as_bytes(), [b'1'..=b'9']));
    match name {
        "" => "plan.md".to_owned(),
        name if device => format!("{name}-plan.md"),
        name => format!("{name}.md"),
    }
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;
    use talia_contracts_rpc::OrchestrationV2Command as Command;

    use super::*;

    #[derive(Deserialize)]
    struct Case {
        plan: String,
        title: Option<String>,
        shown: String,
        preview: String,
        filename: String,
    }

    #[test]
    fn a_plan_reads_as_upstreams_card_reads_it() {
        let cases = include_str!("../../tests/upstream/expected/plan-text.json");
        let cases: Vec<Case> = serde_json::from_str(cases).expect("the recorded cases");
        for case in cases {
            let plan = &case.plan;
            assert_eq!(title(plan), case.title, "title of {plan:?}");
            assert_eq!(shown(plan), case.shown, "shown of {plan:?}");
            assert_eq!(preview(plan), case.preview, "preview of {plan:?}");
            assert_eq!(file_name(plan), case.filename, "file name of {plan:?}");
        }
    }

    #[test]
    fn the_contract_reads_the_commands() {
        let command: Command =
            serde_json::from_value(leave_plan_mode("command:1", "t")).expect("a command");
        assert!(matches!(command, Command::ThreadInteractionModeSet(_)));
        let payload = write_file("/work", "plan.md", "x\n");
        serde_json::from_value::<talia_contracts_rpc::ProjectWriteFileInput>(payload)
            .expect("the payload");
    }

    #[test]
    fn a_long_plan_starts_cut() {
        assert!(!is_long("# Short\n\nOne."));
        assert!(is_long(&"line\n".repeat(21)));
        assert!(is_long(&"word ".repeat(200)));
        assert_eq!(export("x\n\n"), "x\n");
    }
}
