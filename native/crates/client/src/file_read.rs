//! What a tool that read a file answered, as the lines of that file: each provider writes its
//! numbers, its header and its notes in its own way (the web app's `fileReadExcerpt`).

use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use crate::wire::TurnItem;

/// A longer read is shown as the tool wrote it.
const LINES: usize = 2_000;

/// A read file, or the part of one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Excerpt {
    pub path: String,
    /// The number of its first line, where it is only a part of the file.
    pub start: Option<u64>,
    pub lines: Vec<String>,
    /// What the tool said besides, such as how to read on.
    pub note: Option<String>,
}

fn pattern(words: &str) -> Regex {
    Regex::new(words).expect("a pattern")
}

macro_rules! patterns {
    ($($name:ident = $words:expr;)*) => {
        $(static $name: LazyLock<Regex> = LazyLock::new(|| pattern($words));)*
    };
}

patterns! {
    COLON = r"(?s)^ *([0-9]+): ?(.*)$";
    TAB = r"(?s)^ *([0-9]+) *\t(.*)$";
    ENVELOPE = concat!(
        r#"(?s)^<file name="([^"\r\n]+)"(?: language="[^"\r\n]+")?[ \t]*>\r?\n<content>\r?\n(.*)"#,
        r"\r?\n</content>\r?\n</file>\r?\n?$"
    );
    HEADER = r"^Read file ([^\r\n]+), lines ([0-9]+)-([0-9]+)\r?\n";
    PATH_HEADER = r"^<path>([^\r\n]+)</path>\r?\n<content>\r?\n";
    CLOSED = r"(?:\r?\n)?</content>(?:\r?\n)?$";
    SHOWING = r"(?:^|\r?\n)(\.\.\. \[showing [^\r\n]+\])\r?\n?$";
    END = concat!(
        r"(?s)\r?\n\r?\n\(End of file - total ([0-9]+) lines\)",
        r"(?:\r?\n\r?\n(<system-reminder>.*</system-reminder>))?\r?\n?$"
    );
    GOES_ON = concat!(
        r"(?s)\r?\n\r?\n(\[(?:Showing lines ([0-9]+)-[0-9]+ of [0-9]+(?: \([^)\r\n]*\))?\.",
        r"|[0-9]+ more lines in file\.) Use offset=[0-9]+ to continue\.\]",
        r"|\((?:Output capped at [^)\r\n]+\. )?Showing lines ([0-9]+)-[0-9]+(?: of [0-9]+)?\. ",
        r"Use offset=[0-9]+ to continue\.\)",
        r"(?:\r?\n\r?\n<system-reminder>.*</system-reminder>)?)\r?\n?$"
    );
}

fn positive(value: &Value) -> Option<u64> {
    let number = value.as_u64().or_else(|| {
        let float = value.as_f64()?;
        (float.fract() == 0.0 && (1.0..9e15).contains(&float)).then_some(float as u64)
    })?;
    (number > 0).then_some(number)
}

/// `splitFileReadLines`.
fn split(text: &str, expected: Option<u64>) -> Option<Vec<String>> {
    let is_expected = |lines: &Vec<String>| expected == u64::try_from(lines.len()).ok();
    let lines = text.split('\n').take(LINES + 2);
    let mut lines: Vec<String> = lines
        .map(|line| line.strip_suffix('\r').unwrap_or(line).to_owned())
        .collect();
    if lines.last().is_some_and(String::is_empty) && !is_expected(&lines) {
        lines.pop();
    }
    (lines.len() <= LINES && (expected.is_none() || is_expected(&lines))).then_some(lines)
}

/// The lines without their numbers, which have to count up from `start`.
fn numbered(lines: &[String], prefix: &Regex, start: u64) -> Option<Vec<String>> {
    let line = |(line, number): (&String, u64)| {
        let found = prefix.captures(line)?;
        (found[1].parse::<u64>().ok()? == number).then(|| found[2].to_owned())
    };
    (start > 0).then(|| lines.iter().zip(start..).map(line).collect())?
}

/// The number that `prefix` finds before the first line.
fn first_of(lines: &[String], prefix: &Regex) -> Option<u64> {
    let found = prefix.captures(lines.first()?)?;
    found[1].parse().ok()
}

/// `textFromBlocks`: an answer that is only text.
fn blocks(value: &Value, depth: usize) -> Option<String> {
    if depth > 4 {
        return None;
    }
    if let Some(blocks) = value.as_array() {
        let parts: Option<Vec<String>> = { blocks.iter() }
            .map(|one| self::blocks(one, depth + 1))
            .collect();
        let parts: Vec<String> = { parts?.into_iter() }
            .filter(|one| !one.is_empty())
            .collect();
        return Some(parts.join("\n"));
    }
    if let Some(text) = value.as_str() {
        return Some(text.to_owned());
    }
    let fields = value.as_object()?;
    match (value["type"].as_str(), value["text"].as_str()) {
        (Some("text"), Some(text)) => return Some(text.to_owned()),
        (Some("content"), _) if value["content"].is_object() => {
            return blocks_of(&value["content"], depth);
        }
        (Some("image"), _) => return Some("[image]".to_owned()),
        _ => {}
    }
    let mut keys = fields
        .keys()
        .filter(|key| !matches!(&***key, "isError" | "is_error" | "_meta"));
    let only = keys.next().is_some_and(|key| key == "content") && keys.next().is_none();
    only.then(|| blocks_of(&value["content"], depth))?
}

fn blocks_of(value: &Value, depth: usize) -> Option<String> {
    blocks(value, depth + 1)
}

/// The one file the call names (`collectToolFilePaths`).
fn named(input: &Value) -> Option<&str> {
    const KEYS: [&str; 8] = [
        "path",
        "filePath",
        "file_path",
        "relativePath",
        "filename",
        "fileName",
        "newPath",
        "oldPath",
    ];
    let mut found: Vec<&str> = Vec::new();
    for key in KEYS {
        if let Some(path) = input[key].as_str().filter(|path| !path.trim().is_empty())
            && !found.contains(&path)
        {
            found.push(path);
        }
    }
    match found.as_slice() {
        [path] => Some(path),
        _ => None,
    }
}

/// None where the answer is not a file's lines, or not in a way that is known.
pub(crate) fn excerpt(item: &TurnItem) -> Option<Excerpt> {
    let (input, output) = (&item.input, &item.output);
    if item.kind != "dynamic_tool" || item.status != "completed" {
        return None;
    }
    let path = named(input);
    let given = ["offset", "startLine", "start_line", "line"];
    let start = given
        .iter()
        .find_map(|key| positive(&input[*key]))
        .unwrap_or(1);
    let limits = ["limit", "endLine", "end_line", "line_count"];
    let bounded = start > 1 || limits.iter().any(|key| positive(&input[*key]).is_some());
    let of = |path: &str, start: Option<u64>, lines: Vec<String>| Excerpt {
        path: path.to_owned(),
        start: start.filter(|_| !lines.is_empty()),
        lines,
        note: None,
    };
    let count = |lines: &Vec<String>| lines.len() as u64;

    let grok = &output["FileContent"];
    if output["type"] == "ReadFile"
        && let Some(path) = grok["absolute_path"]
            .as_str()
            .filter(|path| !path.is_empty())
        && let Some(text) = grok["raw_output"].as_str()
    {
        let lines = split(text, None)?;
        let first = positive(&grok["offset"]).unwrap_or(start);
        // Grok counts the empty line after the last line break too.
        let returned = count(&lines) + u64::from(text.ends_with('\n'));
        let partial =
            first > 1 || positive(&grok["total_lines"]).map_or(bounded, |total| returned < total);
        return Some(of(path, partial.then_some(first), lines));
    }
    let file = &output["file"];
    if output["type"] == "text"
        && let Some(path) = file["filePath"].as_str().filter(|path| !path.is_empty())
        && let Some(text) = file["content"].as_str()
    {
        let lines = split(text, file["numLines"].as_u64())?;
        let first = positive(&file["startLine"])?;
        let total = positive(&file["totalLines"]);
        let partial = first > 1 || total.map_or(bounded, |total| count(&lines) < total);
        return Some(of(path, partial.then_some(first), lines));
    }
    if let Some(path) = path
        && let Some(text) = output["content"].as_str()
        && output["totalLines"].is_number()
        && output["fileSize"].is_number()
    {
        return Some(of(path, None, split(text, None)?));
    }

    let raw = blocks(output, 0);
    let message = output["message"]
        .as_str()
        .or(raw.as_deref())
        .unwrap_or_default();
    if let Some(found) = ENVELOPE.captures(message) {
        let lines = split(&found[2], None)?;
        return Some(of(
            path.unwrap_or(&found[1]),
            bounded.then_some(start),
            lines,
        ));
    }
    let raw = raw?;
    if let Some(found) = HEADER.captures(&raw) {
        let (first, last): (u64, u64) = (found[2].parse().ok()?, found[3].parse().ok()?);
        let lines = split(&raw[found[0].len()..], Some((last + 1).checked_sub(first)?))?;
        let lines = numbered(&lines, &COLON, first)?;
        return Some(of(
            &found[1],
            (first > 1 || bounded).then_some(first),
            lines,
        ));
    }
    if let Some(found) = PATH_HEADER.captures(&raw) {
        let closed = CLOSED.find(&raw);
        let end = closed.map_or(raw.len(), |closed| closed.start());
        let body = raw.get(found[0].len()..end)?;
        let note = SHOWING.captures(body);
        let text = note.as_ref().and_then(|note| note.get(0));
        let text = &body[..text.map_or(body.len(), |note| note.start())];
        let lines = split(text, None)?;
        let first = first_of(&lines, &TAB).unwrap_or(start);
        let lines = numbered(&lines, &TAB, first)?;
        let partial = first > 1 || closed.is_none() || note.is_some();
        return Some(Excerpt {
            note: note.map(|note| note[1].to_owned()),
            ..of(path.unwrap_or(&found[1]), partial.then_some(first), lines)
        });
    }
    let path = path?;

    let end = END.captures(&raw);
    let goes_on = GOES_ON.captures(&raw);
    let cut = |found: &regex::Captures| found.get(0).map(|all| all.start());
    let cut = { end.as_ref().and_then(cut) }.or_else(|| goes_on.as_ref().and_then(cut));
    let said = |found: &regex::Captures, group| found.get(group).map(|one| one.as_str().to_owned());
    let note = { goes_on.as_ref().and_then(|found| said(found, 1)) }
        .or_else(|| end.as_ref().and_then(|found| said(found, 2)));
    let text = split(&raw[..cut.unwrap_or(raw.len())], None)?;
    let tool = item.tool_name.as_deref();
    let driver = item.native_item_ref.as_ref().map(|of| of.driver.as_str());
    let open_code =
        driver == Some("opencode") && tool == Some("read") && input["filePath"].is_string();
    let colon = end.is_some()
        || goes_on.as_ref().is_some_and(|found| found.get(3).is_some())
        || open_code
        || ["Path", "AbsolutePath", "absolute_path"]
            .iter()
            .any(|key| input[*key].is_string());
    let tab = tool == Some("Read") && input["file_path"].is_string();
    let prefix = match (colon, tab) {
        (true, _) => Some(&*COLON),
        (false, true) => Some(&*TAB),
        _ => None,
    };
    let told = |group| {
        goes_on
            .as_ref()
            .and_then(|found| said(found, group)?.parse().ok())
    };
    let first = { prefix.and_then(|prefix| first_of(&text, prefix)) }
        .or_else(|| told(2))
        .unwrap_or(start);
    let lines = { prefix.and_then(|prefix| numbered(&text, prefix, first)) }.unwrap_or(text);
    let total = end.as_ref().and_then(|found| found[1].parse::<u64>().ok());
    let partial =
        first > 1 || goes_on.is_some() || total.map_or(bounded, |total| count(&lines) < total);
    Some(Excerpt {
        note,
        ..of(path, partial.then_some(first), lines)
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn read(tool: &str, input: Value, output: Value) -> Option<Excerpt> {
        let item = json!({"id": "i", "type": "dynamic_tool", "status": "completed",
            "toolName": tool, "input": input, "output": output});
        excerpt(&serde_json::from_value(item).unwrap())
    }

    #[test]
    fn numbers_and_notes_of_the_providers_are_not_lines_of_the_file() {
        let claude = read(
            "Read",
            json!({"file_path": "/a/b.rs", "offset": 4}),
            json!("     4\tfn a() {\n     5\t}\n"),
        );
        let claude = claude.unwrap();
        assert_eq!(
            (claude.start, claude.lines),
            (Some(4), vec!["fn a() {".to_owned(), "}".to_owned()])
        );

        let ended = read(
            "read",
            json!({"filePath": "/a/b.rs"}),
            json!("1: one\n2: two\n\n(End of file - total 2 lines)"),
        );
        let ended = ended.unwrap();
        assert_eq!(
            (ended.start, ended.lines.join("|")),
            (None, "one|two".to_owned())
        );

        let plain = read(
            "read",
            json!({"path": "b.txt"}),
            json!([{"type": "text", "text": "a\nb"}]),
        );
        assert_eq!(plain.unwrap().lines, ["a", "b"]);
        assert_eq!(read("read", json!({}), json!("a")), None);
    }
}
