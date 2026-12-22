//! Grep output as one result per matched line: `parseGrepOutput` of
//! `grepOutput.ts`.

use serde_json::{Value, json};
use talia_prims::js::{trim, trim_end, utf16_len};

use crate::js::{head, regex};

const PREVIEW_BUDGET: usize = 8_000;
const NOTE_MAX: usize = 500;

regex!(
    SUMMARY,
    r"(?i)^(?:Found \d+ (?:match(?:es)?|files?)|No (?:files|matches) found)(?:$|[\s:(]|[.!]+$)"
);
regex!(FILE_HEADING, r"^File: (.+)$");
regex!(NUMBERED, r"^\s*(?:(?:Line |L)(\d+): ?|(\d+):)(.*)$");
regex!(CONTEXT, r"^\s*\d+-");
regex!(PATH_TEXT, r"^(\S.*?):(\d+):(.*)$");
regex!(PATH_POSITIVE_TEXT, r"^(\S.*?):(0*[1-9]\d*):(.*)$");
regex!(OPENCODE_NUMBERED, r"^\s+Line \d+:");
regex!(RIPGREP_NUMBERED, r"^\d+:");
regex!(AFTER_NAME, r"^(\d+):(.*)$");

struct Match {
    file: String,
    line: u64,
    text: String,
}

fn inline_match(line: &str, searched: Option<&str>) -> Option<Match> {
    let number = |text: &str| text.parse().unwrap_or(u64::MAX);
    if let Some(file) = searched
        && let Some(rest) = line
            .strip_prefix(file)
            .and_then(|rest| rest.strip_prefix(':'))
        && let Some(found) = AFTER_NAME.captures(rest)
    {
        return Some(Match {
            file: file.to_owned(),
            line: number(&found[1]),
            text: found[2].to_owned(),
        });
    }
    let inline = PATH_TEXT.captures(line)?;
    let found = if number(&inline[2]) == 0 {
        PATH_POSITIVE_TEXT.captures(line).unwrap_or(inline)
    } else {
        inline
    };
    Some(Match {
        file: found[1].to_owned(),
        line: number(&found[2]),
        text: found[3].to_owned(),
    })
}

/// The matches, unless a line is something else. `root` is where was searched,
/// and `searched_file` says that it is one file.
#[must_use]
pub fn results(output: &str, root: &str, searched_file: bool) -> Option<Vec<Value>> {
    let mut matches: Vec<Match> = Vec::new();
    let mut notes: Vec<&str> = Vec::new();
    let mut file: Option<String> = None;
    let mut heading_format: Option<bool> = None;
    let lines: Vec<&str> = output
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect();
    let prefix = format!("{root}:");
    if searched_file
        && lines.iter().all(|line| {
            trim(line).is_empty()
                || ((RIPGREP_NUMBERED.is_match(line) || CONTEXT.is_match(line) || *line == "--")
                    && *line != root
                    && !line.starts_with(&prefix))
        })
    {
        file = Some(root.to_owned());
    }
    for (index, line) in lines.iter().copied().enumerate() {
        let trimmed = trim(line);
        if trimmed.is_empty() {
            if heading_format == Some(true) {
                file = None;
            }
            continue;
        }
        if trimmed == "--" || trimmed == "---" || SUMMARY.is_match(trimmed) {
            continue;
        }
        let names_searched_file = searched_file
            && (line == root
                || line
                    .strip_prefix(&prefix)
                    .is_some_and(|rest| RIPGREP_NUMBERED.is_match(rest)));
        if let Some(found) = FILE_HEADING.captures(trimmed)
            && !names_searched_file
        {
            file = Some(found[1].to_owned());
            heading_format = None;
            continue;
        }
        let next = lines.get(index + 1).copied().unwrap_or("");
        let inline = inline_match(line, searched_file.then_some(root));
        if let Some(found) = &inline {
            let before = index.checked_sub(1).map_or("", |index| lines[index]);
            let context = |line: u64| format!("{}-{line}-", found.file);
            if (found.line > 1 && before.starts_with(&context(found.line - 1)))
                || next.starts_with(&context(found.line.saturating_add(1)))
            {
                return None;
            }
        }
        if let Some(file) = &file {
            if let Some(found) = NUMBERED.captures(line) {
                let number = found
                    .get(1)
                    .or(found.get(2))
                    .map_or("0", |number| number.as_str());
                matches.push(Match {
                    file: file.clone(),
                    line: number.parse().unwrap_or(u64::MAX),
                    text: found[3].to_owned(),
                });
                continue;
            }
            if CONTEXT.is_match(line) {
                return None;
            }
        }
        let colon_heading = trim_end(line)
            .strip_suffix(':')
            .filter(|name| !name.is_empty() && !name.starts_with(char::is_whitespace));
        if heading_format != Some(false) && RIPGREP_NUMBERED.is_match(next) {
            if heading_format.is_none()
                && !(searched_file && line == root)
                && PATH_TEXT.is_match(next)
                && PATH_TEXT.is_match(trimmed)
            {
                return None;
            }
            file = Some(line.to_owned());
            heading_format = Some(true);
            continue;
        }
        if let Some(found) = inline
            && !(colon_heading.is_some() && OPENCODE_NUMBERED.is_match(next))
        {
            heading_format = Some(false);
            matches.push(found);
            continue;
        }
        if let Some(name) = colon_heading {
            file = Some(name.to_owned());
            heading_format = None;
            continue;
        }
        if trimmed.starts_with('(') && trimmed.ends_with(')') && trimmed.len() > 1 {
            notes.push(trimmed);
            continue;
        }
        if !trim_end(line).contains(char::is_whitespace) {
            file = Some(line.to_owned());
            heading_format = None;
            continue;
        }
        return None;
    }
    if matches.is_empty()
        || matches
            .iter()
            .any(|found| found.line < 1 || trim(&found.file).is_empty())
    {
        return None;
    }
    let note = head(&notes.join("\n"), NOTE_MAX)
        .trim_end_matches('\u{fffd}')
        .to_owned();
    let mut budget = PREVIEW_BUDGET - utf16_len(&note);
    let mut results: Vec<Value> = matches
        .into_iter()
        .map(|found| {
            let length = utf16_len(&found.text);
            let mut result = json!({"fileName": found.file, "line": found.line});
            if length <= budget {
                budget -= length;
                result["preview"] = json!(found.text);
            }
            result
        })
        .collect();
    if !note.is_empty() {
        results.push(json!({"fileName": root, "preview": note}));
    }
    Some(results)
}
