//! The credits of coding agents, taken out of a merge commit's message when
//! the setting asks (`removeAgentCredits` of `mergeMessage.ts`).

use std::sync::LazyLock;

use regex::Regex;
use talia_prims::js;

const AGENT_EMAILS: [&str; 7] = [
    "noreply@anthropic.com",
    "claude@anthropic.com",
    "noreply@openai.com",
    "codex@openai.com",
    "cursoragent@cursor.com",
    "copilot@github.com",
    "noreply@github.com",
];
const CO_AUTHOR: &str = "co-authored-by:";

struct Patterns {
    /// GitHub writes Copilot's trailer with its bot account's numbered
    /// noreply address.
    copilot_bot: Regex,
    generated: Regex,
    /// A line of a code block or a fence's opening or closing.
    fence: Regex,
    agent_link: Regex,
    list_marker: Regex,
}

static PATTERNS: LazyLock<Option<Patterns>> = LazyLock::new(|| {
    let compile = |pattern: &str| Regex::new(pattern).ok();
    Some(Patterns {
        copilot_bot: compile(r"^[0-9]+\+copilot@users\.noreply\.github\.com$")?,
        generated: compile(
            r"^(?:🤖\s*)?generated (?:with|by)\s+(?:claude(?: code)?|codex|cursor|github copilot|copilot|opencode|grok|antigravity)[.!]?$",
        )?,
        fence: compile(r"^ {0,3}(`{3,}|~{3,})([^\r\n]*)$")?,
        agent_link: compile(
            r"(?i)\[([^\[\]\r\n]+)\]\(https://(?:claude\.ai|claude\.com|www\.anthropic\.com|chatgpt\.com|openai\.com|cursor\.com|github\.com|opencode\.ai|x\.ai|antigravity\.google)(?:/[^\s)\[\]]*)?\)",
        )?,
        list_marker: compile(r"^(?:[-*]\s+)")?,
    })
});

fn is_agent_author(patterns: &Patterns, text: &str) -> bool {
    let prefixed = text
        .get(..CO_AUTHOR.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(CO_AUTHOR));
    if !prefixed || !text.ends_with('>') {
        return false;
    }
    let Some(at) = text.rfind('<').filter(|at| *at >= CO_AUTHOR.len()) else {
        return false;
    };
    let email = js::to_lower_case(&text[at + 1..text.len() - 1]);
    if patterns.copilot_bot.is_match(&email) {
        return true;
    }
    if !AGENT_EMAILS.contains(&email.as_str()) {
        return false;
    }
    // GitHub's generic noreply address is also used by people; require
    // Copilot's name.
    let name = js::trim(&text[CO_AUTHOR.len()..at]);
    email != "noreply@github.com"
        || name.eq_ignore_ascii_case("copilot")
        || name.eq_ignore_ascii_case("github copilot")
}

/// `message` without the lines that credit a coding agent, outside its code
/// blocks.
pub(crate) fn without_agent_credits(message: &str) -> String {
    let Some(patterns) = PATTERNS.as_ref() else {
        return message.to_owned();
    };
    let mut fence: Option<&str> = None;
    let mut removed = false;
    let mut lines: Vec<&str> = Vec::new();
    for raw in message.split_inclusive('\n') {
        let line = raw
            .strip_suffix('\n')
            .map_or(raw, |line| line.strip_suffix('\r').unwrap_or(line));
        if line.starts_with("    ") || line.starts_with('\t') {
            lines.push(raw);
            continue;
        }
        if let Some(found) = patterns.fence.captures(line) {
            let marker = found.get(1).map_or("", |it| it.as_str());
            let rest = found.get(2).map_or("", |it| it.as_str());
            match fence {
                None if marker.starts_with('~') || !rest.contains('`') => fence = Some(marker),
                Some(open)
                    if marker.as_bytes()[0] == open.as_bytes()[0]
                        && marker.len() >= open.len()
                        && rest.bytes().all(|byte| byte == b' ' || byte == b'\t') =>
                {
                    fence = None;
                }
                _ => {}
            }
            lines.push(raw);
            continue;
        }
        if fence.is_some() {
            lines.push(raw);
            continue;
        }
        let text = patterns.list_marker.replace(js::trim(line), "");
        if !is_agent_author(patterns, &text) {
            let footer = patterns.agent_link.replace_all(&text, "$1");
            if !patterns.generated.is_match(&footer.to_ascii_lowercase()) {
                lines.push(raw);
                continue;
            }
        }
        removed = true;
    }
    if !removed {
        return message.to_owned();
    }
    let blank = |line: &str| {
        let line = line.strip_suffix('\n').unwrap_or(line);
        let line = line.strip_suffix('\r').unwrap_or(line);
        line.bytes().all(|byte| byte == b' ' || byte == b'\t')
    };
    while lines.len() > 1 && lines.last().is_some_and(|line| blank(line)) {
        lines.pop();
    }
    let mut joined = lines.concat();
    if joined.ends_with('\n') {
        joined.pop();
        if joined.ends_with('\r') {
            joined.pop();
        }
    }
    joined
}

#[cfg(test)]
mod tests {
    use super::without_agent_credits;

    #[test]
    fn credits_go_as_upstream_takes_them() {
        let cases = include_str!("../tests/upstream/expected/merge_message.json");
        let cases: Vec<serde_json::Value> = serde_json::from_str(cases).unwrap();
        assert!(cases.len() > 15);
        for case in cases {
            let input = case["input"].as_str().unwrap();
            assert_eq!(without_agent_credits(input), case["output"], "{input:?}");
        }
    }
}
