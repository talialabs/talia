//! What the agents wrap around what a user typed, and how a thread is named
//! after it.

use std::sync::LazyLock;

use regex::Regex;
use talia_contracts_rpc::AgentSessionSource as Source;
use talia_prims::js;
use unicode_segmentation::UnicodeSegmentation as _;

use super::record::Content;

fn pattern(source: &str) -> Regex {
    #[allow(clippy::unwrap_used, reason = "the patterns are constants")]
    Regex::new(source).unwrap()
}

static BLANK_LINES: LazyLock<Regex> = LazyLock::new(|| pattern(r"^\s*\n"));
static REMINDER: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?s)^<system-reminder>\s*The user started this session without choosing a project folder, so your working directory is a scratch workspace the app created for it:.*?</system-reminder>(?:\r?\n)?",
    )
});
static COMMAND_NAME: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"<command-name>([^<]*)</command-name>"));
static COMMAND_MESSAGE: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"<command-message>([^<]*)</command-message>"));
static COMMAND_ARGS: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?s)<command-args>(.*?)</command-args>"));
static INTERRUPTED: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"^\[Request interrupted by user(?: for tool use)?\]$"));
static SHELL_INPUT: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?s)^<bash-input>(.*)</bash-input>$"));
static SHELL_ERROR_AFTER: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"</bash-stdout>\s*<bash-stderr>"));
static WAKE: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?s)^\s*<wake(?:\s[^>]*)?>(.*?)(?:</wake>|$)"));
static PROJECT_CONTEXT: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r#"(?s)^<project id="chan_[^"\s]+" type="project">(?:.*?</project>|$)"#)
});
static PI_SKILL: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r#"(?s)^<skill name="([^"]+)" location="[^"]+">\n.*?\n</skill>(?:\n\n(.+))?$"#)
});
static PI_FILE: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r#"(?s)^<file name="([^"\n]+)">(?:\n.*?\n|\[Image[^<]*)?</file>(?:\n|$)"#)
});

const COMMAND_TAGS: [&str; 3] = ["command-name", "command-message", "command-args"];
const OUTPUT_TAGS: [&str; 5] = [
    "local-command-stdout",
    "local-command-stderr",
    "local-command-caveat",
    "bash-stdout",
    "bash-stderr",
];
const CODEX_TAGS: [&str; 8] = [
    "recommended_plugins",
    "environment_context",
    "user_instructions",
    "INSTRUCTIONS",
    "in-app-browser-context",
    "external_codex_apps_open_page",
    "image",
    "user_action",
];

fn trim_blank_lines(text: &str) -> &str {
    let start = BLANK_LINES.find(text).map_or(0, |found| found.end());
    js::trim_end(&text[start..])
}

/// The words of a message (`extractText`).
pub(super) fn of(content: Option<&Content>) -> String {
    match content {
        None => String::new(),
        Some(Content::Text(text)) => trim_blank_lines(text).to_owned(),
        Some(Content::Blocks(blocks)) => blocks
            .iter()
            .filter(|block| {
                matches!(
                    block.kind.as_deref(),
                    Some("text" | "input_text" | "output_text")
                )
            })
            .map(|block| trim_blank_lines(block.text.as_deref().unwrap_or_default()))
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

/// How far `<tag>…</tag>` reaches at the start of `text`, for one of `tags`.
/// The opening tag may say more when `attributes` is on.
fn element(text: &str, tags: &[&str], attributes: bool) -> Option<usize> {
    let rest = text.strip_prefix('<')?;
    tags.iter().find_map(|tag| {
        let after = rest.strip_prefix(tag)?;
        let body = if let Some(body) = after.strip_prefix('>') {
            body
        } else if attributes && after.starts_with(js::is_js_whitespace) {
            &after[after.find('>')? + 1..]
        } else {
            return None;
        };
        let close = format!("</{tag}>");
        let end = body.find(&close)? + close.len();
        Some(text.len() - body.len() + end)
    })
}

/// Where a run of `tags` elements, each with the space after it, ends.
fn elements_end(text: &str, tags: &[&str]) -> usize {
    let mut at = 0;
    while let Some(length) = element(&text[at..], tags, false) {
        at = text.len() - js::trim_start(&text[at + length..]).len();
    }
    at
}

/// What a Claude user turn shows the user typed, and the part of it that may
/// name the thread.
pub(super) struct Typed {
    pub text: String,
    pub title: String,
}

impl Typed {
    fn same(text: &str) -> Self {
        Self {
            text: text.to_owned(),
            title: text.to_owned(),
        }
    }

    fn nothing() -> Self {
        Self::same("")
    }
}

fn shell_output(text: &str) -> bool {
    if text.starts_with("<bash-stderr>") {
        return text.ends_with("</bash-stderr>");
    }
    text.starts_with("<bash-stdout>")
        && (text.ends_with("</bash-stdout>")
            || (text.ends_with("</bash-stderr>") && SHELL_ERROR_AFTER.is_match(text)))
}

/// A slash command as typed.
fn command(text: &str) -> Option<Typed> {
    if !(text.starts_with("<command-name>") || text.starts_with("<command-message>")) {
        return None;
    }
    if elements_end(text, &COMMAND_TAGS) != text.len() {
        return None;
    }
    let found = |pattern: &Regex| {
        pattern
            .captures(text)
            .and_then(|found| found.get(1))
            .map(|found| js::trim(found.as_str()))
    };
    let name = found(&COMMAND_NAME)
        .filter(|name| !name.is_empty())
        .map_or_else(
            || format!("/{}", found(&COMMAND_MESSAGE).unwrap_or_default()),
            str::to_owned,
        );
    let args = found(&COMMAND_ARGS).unwrap_or_default();
    Some(Typed {
        text: match args.is_empty() {
            true => name,
            false => format!("{name} {args}"),
        },
        title: args.to_owned(),
    })
}

/// `claudeUserText`: Claude records its own UI as user turns too.
pub(super) fn claude_typed(text: &str) -> Typed {
    if let Some(reminder) = REMINDER.find(text) {
        return Typed::same(&text[reminder.end()..]);
    }
    let output = elements_end(text, &OUTPUT_TAGS);
    if output == text.len()
        || text.starts_with("<task-notification>")
        || shell_output(text)
        || INTERRUPTED.is_match(text)
    {
        return Typed::nothing();
    }
    if let Some(input) = SHELL_INPUT.captures(text) {
        return Typed {
            text: format!("!{}", &input[1]),
            title: String::new(),
        };
    }
    command(text).unwrap_or_else(|| {
        let from = match output {
            0 => elements_end(text, &COMMAND_TAGS),
            output => output,
        };
        Typed {
            text: text.to_owned(),
            title: text[from..].to_owned(),
        }
    })
}

/// A saved title can be the markup of a user turn.
pub(super) fn claude_title(title: Option<&str>) -> Option<String> {
    let trimmed = js::trim(title?);
    (!trimmed.is_empty() && claude_typed(trimmed).text == trimmed).then(|| trimmed.to_owned())
}

/// Past the blocks that `block` finds one after the other, each after any
/// space.
fn preamble(text: &str, block: impl Fn(&str) -> Option<usize>) -> &str {
    let mut end = 0;
    loop {
        let rest = js::trim_start(&text[end..]);
        let Some(length) = block(rest) else {
            return &text[end..];
        };
        end = text.len() - rest.len() + length;
    }
}

fn codex_block(text: &str) -> Option<usize> {
    if let Some(length) = element(text, &CODEX_TAGS, true) {
        return Some(length);
    }
    const AGENTS: &str = "# AGENTS.md instructions";
    if let Some(rest) = text.strip_prefix(AGENTS)
        && !rest.starts_with(|char: char| char.is_ascii_alphanumeric() || char == '_')
    {
        return Some(AGENTS.len() + rest.find('\n').unwrap_or(rest.len()));
    }
    const REQUEST: &str = "## My request for Codex:";
    text.starts_with(REQUEST).then_some(REQUEST.len())
}

fn claude_block(text: &str) -> Option<usize> {
    let tags = ["system-reminder", "ide_opened_file", "ide_selection"];
    element(text, &tags, false).or_else(|| PROJECT_CONTEXT.find(text).map(|found| found.end()))
}

fn pi_request(text: &str) -> String {
    let mut end = 0;
    while let Some(found) = PI_FILE.captures(&text[end..]) {
        let path = &found[1];
        let windows = path.starts_with("\\\\")
            || (path.as_bytes().get(1) == Some(&b':')
                && matches!(path.as_bytes().get(2), Some(b'\\' | b'/')));
        if !(path.starts_with('/') || windows) {
            break;
        }
        end += found[0].len();
    }
    let request = &text[end..];
    match PI_SKILL.captures(request) {
        Some(skill) => skill
            .get(2)
            .map(|said| js::trim(said.as_str()))
            .filter(|said| !said.is_empty())
            .map_or_else(|| format!("/skill:{}", &skill[1]), str::to_owned),
        None => request.to_owned(),
    }
}

/// Whether a message of Codex's user is only what Codex put before the prompt:
/// where it runs, the project's instructions. A picture and the outcome of a
/// review are of the conversation.
pub(super) fn is_codex_context(text: &str) -> bool {
    let block = |text: &str| {
        let is_said = ["<image", "<user_action"];
        let is_said = is_said.iter().any(|tag| text.starts_with(tag));
        (!is_said).then(|| codex_block(text)).flatten()
    };
    js::trim(preamble(text, block)).is_empty()
}

/// The name a thread gets from a message (`deriveTitle`).
pub(super) fn title(source: Source, text: &str) -> Option<String> {
    if source == Source::Codex && js::trim_start(text).starts_with("<user_shell_command>") {
        return None;
    }
    let request = match source {
        Source::Codex => preamble(text, codex_block).to_owned(),
        Source::ClaudeAgent => preamble(text, claude_block).to_owned(),
        Source::Pi => pi_request(text),
    };
    let request = WAKE.replace(&request, "${1}");
    let line = js::trim(&request).split('\n').next().unwrap_or_default();
    let line = if js::utf16_len(line) <= 100 {
        line.to_owned()
    } else {
        // Between graphemes, so that no flag or joined emoji is left half.
        let (mut cut, mut length) = (String::new(), 0);
        for grapheme in line.graphemes(true) {
            length += js::utf16_len(grapheme);
            if length > 100 {
                break;
            }
            cut.push_str(grapheme);
        }
        cut
    };
    Some(js::trim(&line).to_owned()).filter(|title| !title.is_empty())
}
