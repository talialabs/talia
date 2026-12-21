//! Recognising this server's own MCP tools under the names providers give them
//! (`shared/t3McpToolPresentation.ts`, `resolveT3McpToolId`).

use std::sync::LazyLock;

use regex::Regex;
use talia_prims::js;

fn pattern(source: &str) -> Option<Regex> {
    Regex::new(source).ok()
}

static STATUS_SUFFIX: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r"(?i)[\s\u{feff}]+(?:complete|completed)[\s\u{feff}]*$"));
static MCP_NAME: LazyLock<Option<Regex>> = LazyLock::new(|| {
    pattern(r"(?i)^mcp__([^\n\r\u{2028}\u{2029}]+?)__([^\n\r\u{2028}\u{2029}]+)$")
});
static NAMESPACED: LazyLock<Option<Regex>> = LazyLock::new(|| {
    pattern(
        r"(?i)^(?:t3[-_]code[-_]direct|t3-code|t3_code|t3code)(?:[.:/]|[\s\u{feff}]*·[\s\u{feff}]*)([^\n\r\u{2028}\u{2029}]+)$",
    )
});
static PREFIXED: LazyLock<Option<Regex>> = LazyLock::new(|| {
    pattern(r"(?i)^(?:mcp[-_]{1,2})?t3[-_ ]?code(?:__|[-_.:/ ])([^\n\r\u{2028}\u{2029}]+)$")
});
const SERVER_ALIASES: [&str; 5] = [
    "t3-code",
    "t3_code",
    "t3code",
    "t3-code-direct",
    "t3_code_direct",
];

fn captures<'t>(pattern: &LazyLock<Option<Regex>>, text: &'t str) -> Option<regex::Captures<'t>> {
    pattern.as_ref()?.captures(text)
}

/// Whether a provider's tool name means `tool`, which must be one of this
/// server's tools that no other tool name ends with.
pub(crate) fn is_server_tool(name: &str, tool: &str) -> bool {
    let label = match STATUS_SUFFIX.as_ref() {
        Some(suffix) => suffix.replace(name, ""),
        None => name.into(),
    };
    let label = js::trim(&label);
    if let Some(found) = captures(&MCP_NAME, label) {
        return SERVER_ALIASES.contains(&found[1].to_ascii_lowercase().as_str())
            && &found[2] == tool;
    }
    if let Some(found) = captures(&NAMESPACED, label) {
        return &found[1] == tool;
    }
    let candidate = captures(&PREFIXED, label)
        .and_then(|found| found.get(1))
        .map_or(label, |found| found.as_str());
    if candidate == tool {
        return true;
    }
    // OpenCode 2 thread prefixes can contain underscores.
    label
        .get(..8)
        .is_some_and(|start| start.eq_ignore_ascii_case("t3-code-"))
        && label
            .strip_suffix(tool)
            .is_some_and(|rest| rest.ends_with('_'))
}
