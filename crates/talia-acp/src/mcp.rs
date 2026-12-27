//! How calls of MCP tools are named (`mcpToolPresentation.ts` and the names in
//! `t3McpToolPresentation.ts`).

use serde_json::{Value, json};
use talia_agent_names as names;
use talia_prims::js::{to_lower_case, trim, utf16_len};

use crate::js::{Object, filled, present, put, regex};

/// The tools of this server's own MCP endpoint, one per line. The clients label
/// their rows.
static OWN_TOOLS: std::sync::LazyLock<Vec<&'static str>> = std::sync::LazyLock::new(|| {
    include_str!("../../talia-claude-events/src/own_tools.txt")
        .lines()
        .collect()
});

regex!(COMPLETED, r"(?i)\s+(?:complete|completed)\s*$");
regex!(QUALIFIED, r"(?i)^mcp__(.+?)__(.+)$");
regex!(
    NAMESPACED,
    r"(?i)^(?:t3[-_]code[-_]direct|t3-code|t3_code|t3code|talia[-_]direct|talia)(?:[.:/]|\s*·\s*)(.+)$"
);
regex!(
    PREFIXED,
    r"(?i)^(?:mcp[-_]{1,2})?(?:t3[-_ ]?code|talia)(?:__|[-_.:/ ])(.+)$"
);
// OpenCode's names of this server, which a hash of the thread ends.
regex!(OF_A_THREAD, r"(?i)^(?:t3-code-|talia-[0-9a-f]{16}_)");
regex!(DASHES, r"[_-]+");
regex!(SPACES, r"\s+");

/// `isT3McpServerName`, and the names that agents here are given.
#[must_use]
pub fn is_own_server(server: &str) -> bool {
    matches!(
        to_lower_case(server).as_str(),
        "t3-code"
            | "t3_code"
            | "t3code"
            | "t3-code-direct"
            | "t3_code_direct"
            | "talia"
            | "talia-direct"
            | "talia_direct"
    )
}

/// The tool of this server a name means (`resolveT3McpToolId`), by the name it
/// is stored with.
#[must_use]
pub fn own_tool(name: &str) -> Option<&'static str> {
    let label = COMPLETED.replace(name, "");
    let label = trim(&label);
    let known = |name: &str| {
        let stored = names::stored(name);
        OWN_TOOLS.iter().copied().find(|tool| *tool == stored)
    };
    if let Some(found) = QUALIFIED.captures(label) {
        return known(&found[2]).filter(|_| is_own_server(&found[1]));
    }
    if let Some(found) = NAMESPACED.captures(label) {
        return known(&found[1]);
    }
    let prefixed = PREFIXED.captures(label);
    let candidate = prefixed
        .as_ref()
        .map_or(label, |found| found.get(1).map_or("", |tool| tool.as_str()));
    if let Some(tool) = known(candidate) {
        return Some(tool);
    }
    // Some agents put the thread into the name: the longest known end counts.
    if !OF_A_THREAD.is_match(label) {
        return None;
    }
    let mut longest: Option<&'static str> = None;
    for tool in OWN_TOOLS.iter() {
        let ends = [tool, names::shown(tool)].iter().any(|name| {
            let rest = label.strip_suffix(name);
            rest.is_some_and(|rest| rest.ends_with('_'))
        });
        if ends && tool.len() > longest.map_or(0, str::len) {
            longest = Some(tool);
        }
    }
    longest
}

/// `normalizeMcpText`
#[must_use]
pub fn name_text(value: Option<&Value>) -> Option<String> {
    normalize(value?.as_str()?)
}

fn normalize(text: &str) -> Option<String> {
    let text = SPACES.replace_all(filled(text)?, " ").into_owned();
    (utf16_len(&text) <= 160).then_some(text)
}

fn words(name: &str) -> Option<String> {
    normalize(&DASHES.replace_all(name, " "))
}

fn http_url(value: Option<&Value>) -> Option<String> {
    let text = value?.as_str().filter(|text| utf16_len(text) <= 4096)?;
    let url = url::Url::parse(text).ok()?;
    (matches!(url.scheme(), "https" | "http") && url.as_str().len() <= 4096)
        .then(|| url.as_str().to_owned())
}

/// How a call of an MCP tool is shown: `title`, `toolIcon` and `toolSource`
/// (`mcpToolPresentation`). `input` has upstream's argument names.
#[must_use]
pub fn presentation(input: &Object) -> Object {
    let of_source = |key: &str| input.get("source").and_then(|source| source.get(key));
    let qualified = input
        .get("toolName")
        .and_then(Value::as_str)
        .and_then(|name| QUALIFIED.captures(name));
    let server = match (present(input, "serverName"), &qualified) {
        (Some(server), _) => name_text(Some(server)),
        (None, Some(found)) => normalize(&found[1]),
        (None, None) => name_text(input.get("serverDisplayName")),
    };
    let tool = match &qualified {
        Some(found) => normalize(&found[2]),
        None => name_text(input.get("toolName")),
    };
    let mut shown = Object::new();
    if let (Some(server), Some(tool)) = (&server, &tool)
        && own_tool(&format!("{server}.{tool}")).is_some()
    {
        return shown;
    }
    let title = name_text(input.get("title"))
        .or_else(|| server.as_ref().and(tool.as_deref()).and_then(words));
    put(&mut shown, "title", title);
    let Some(server) = server.filter(|server| !is_own_server(server)) else {
        return shown;
    };
    let name = name_text(input.get("serverDisplayName"))
        .or_else(|| name_text(of_source("name")))
        .or_else(|| words(&server))
        .unwrap_or_else(|| server.clone());
    let icon = http_url(input.get("iconUrl"))
        .or_else(|| http_url(of_source("logoUrl")))
        .map(|url| {
            let mut icon = Object::new();
            icon.insert("_tag".to_owned(), json!("themed-logo"));
            icon.insert("logoUrl".to_owned(), json!(url));
            let dark =
                http_url(input.get("iconUrlDark")).or_else(|| http_url(of_source("logoUrlDark")));
            put(&mut icon, "logoUrlDark", dark);
            icon
        });
    put(&mut shown, "toolIcon", icon.clone());
    let mut source = Object::new();
    source.insert(
        "key".to_owned(),
        json!(format!("mcp:{}", to_lower_case(&server))),
    );
    source.insert("name".to_owned(), json!(name));
    source.insert("kind".to_owned(), json!("integration"));
    put(&mut source, "icon", icon);
    shown.insert("toolSource".to_owned(), Value::Object(source));
    shown
}
