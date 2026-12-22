//! How a tool call is named: titles, MCP servers and file names.

use serde_json::Value;
use talia_contracts::{
    ToolActivityIcon, ToolActivityIconThemedLogo, ToolActivitySource, ToolActivitySourceKind, lit,
};
use talia_prims::js;

use crate::failure::regex;
use crate::frames::{collapse_whitespace, str_of};
use crate::items::non_blank;

/// `mcpToolPresentation`'s result.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Presentation {
    pub title: Option<String>,
    pub icon: Option<ToolActivityIcon>,
    pub source: Option<ToolActivitySource>,
}

impl Presentation {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// Upstream's own tools (`t3McpToolPresentation.ts`): their rows are labelled
/// by the clients.
const OWN_TOOLS: &str = include_str!("own_tools.txt");

pub fn is_own_server(server: &str) -> bool {
    matches!(
        js::to_lower_case(server).as_str(),
        "t3-code" | "t3_code" | "t3code" | "t3-code-direct" | "t3_code_direct"
    )
}

/// `resolveT3McpToolDefinition` of a server and its tool.
pub fn is_own_tool(server: &str, tool: &str) -> bool {
    regex!(DONE, r"(?i)\s+(?:complete|completed)\s*$");
    let tool = DONE.replace(tool, "");
    is_own_server(server) && OWN_TOOLS.lines().any(|known| known == js::trim(&tool))
}

fn mcp_text(value: Option<&Value>, max: usize) -> Option<String> {
    normalize(value?.as_str()?, max)
}

/// `normalizeMcpText`.
pub fn normalize(text: &str, max: usize) -> Option<String> {
    let text = collapse_whitespace(text);
    (!text.is_empty() && js::utf16_len(&text) <= max).then_some(text)
}

/// `normalizeMcpHttpUrl`.
pub fn http_url(value: Option<&Value>) -> Option<String> {
    let text = value?.as_str().filter(|text| js::utf16_len(text) <= 4096)?;
    let url = url::Url::parse(text).ok()?;
    (matches!(url.scheme(), "https" | "http") && url.as_str().len() <= 4096)
        .then(|| url.as_str().to_owned())
}

/// A name with spaces for its dashes.
pub fn words(name: &str) -> Option<String> {
    regex!(DASHES, "[_-]+");
    normalize(&DASHES.replace_all(name, " "), 160)
}

/// `mcpToolPresentation`, for a tool name and an entry of `tool_use_meta`.
pub(crate) fn mcp_presentation(tool_name: Option<&str>, meta: Option<&Value>) -> Presentation {
    regex!(
        QUALIFIED,
        r"(?i)^mcp__([^\n\r\u{2028}\u{2029}]+?)__([^\n\r\u{2028}\u{2029}]+)$"
    );
    // Connectors of claude.ai carry a prefix that names no server.
    let tool_name = tool_name.map(|name| {
        name.strip_prefix("mcp__claude_ai_")
            .map_or_else(|| name.to_owned(), |rest| format!("mcp__{rest}"))
    });
    let of_meta = |key: &str| meta.and_then(|meta| meta.get(key));
    let qualified = tool_name
        .as_deref()
        .and_then(|name| QUALIFIED.captures(name));
    let display_name = mcp_text(of_meta("server_display_name"), 160);
    let server = match &qualified {
        Some(found) => normalize(&found[1], 160),
        None => display_name.clone(),
    };
    let tool = match &qualified {
        Some(found) => normalize(&found[2], 160),
        None => tool_name.as_deref().and_then(|name| normalize(name, 160)),
    };
    if let (Some(server), Some(tool)) = (&server, &tool)
        && is_own_tool(server, tool)
    {
        return Presentation::default();
    }
    let title = mcp_text(of_meta("display_name"), 160)
        .or_else(|| server.as_ref().and(tool.as_deref()).and_then(words));
    let Some(server) = server.filter(|server| !is_own_server(server)) else {
        return Presentation {
            title,
            ..Presentation::default()
        };
    };
    let name = display_name
        .or_else(|| words(&server))
        .unwrap_or_else(|| server.clone());
    let icon = http_url(of_meta("icon_url")).and_then(|url| {
        Some(ToolActivityIcon::ThemedLogo(ToolActivityIconThemedLogo {
            tag: lit::ThemedLogo,
            logo_url: non_blank(&url)?,
            logo_url_dark: None,
        }))
    });
    let source = non_blank(&format!("mcp:{}", js::to_lower_case(&server)))
        .zip(non_blank(&name))
        .map(|(key, name)| ToolActivitySource {
            key,
            name,
            kind: ToolActivitySourceKind::Integration,
            icon: icon.clone().map(Some),
        });
    Presentation {
        title,
        icon,
        source,
    }
}

/// The entry of `tool_use_meta` for one call.
pub(crate) fn tool_use_meta<'a>(message: &'a Value, tool_use_id: &str) -> Option<&'a Value> {
    message
        .get("tool_use_meta")?
        .as_array()?
        .iter()
        .rfind(|entry| mcp_text(entry.get("id"), 512).as_deref() == Some(tool_use_id))
}

/// The first of these fields that holds text, trimmed.
pub(crate) fn first_text<'a>(input: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .filter_map(|key| str_of(input, key))
        .map(js::trim)
        .find(|text| !text.is_empty())
}

/// `formatSearchToolLabel` of a tool's input.
pub(crate) fn search_title(input: &Value) -> Option<String> {
    let nested = ["rawInput", "input"]
        .iter()
        .map(|key| input.get(key))
        .chain([input.get("item").and_then(|item| item.get("input"))])
        .flatten()
        .find(|value| value.as_object().is_some_and(|fields| !fields.is_empty()));
    let input = nested.unwrap_or(input);
    let query = first_text(
        input,
        &["pattern", "query", "searchTerm", "regex", "grep", "needle"],
    );
    let glob = first_text(
        input,
        &[
            "glob",
            "globPattern",
            "glob_pattern",
            "include",
            "filePattern",
            "file_pattern",
        ],
    );
    let target = first_text(
        input,
        &[
            "path",
            "target_directory",
            "targetDirectory",
            "directory",
            "cwd",
            "root",
        ],
    )
    .and_then(|path| {
        path.rsplit(['/', '\\'])
            .find(|part| !part.is_empty() && *part != ".")
    });
    match (query, glob, target) {
        (Some(query), _, Some(target)) => Some(format!("Searched {query} in {target}")),
        (_, Some(glob), Some(target)) => Some(format!("Searched files {glob} in {target}")),
        (_, Some(glob), None) => Some(format!("Searched files {glob}")),
        (Some(query), None, None) => Some(format!("Searched {query}")),
        (None, None, Some(target)) => Some(format!("Searched in {target}")),
        (None, None, None) => None,
    }
}

/// `dynamicToolTitle`.
pub fn dynamic_title(tool: &str, input: &Value) -> Option<String> {
    if matches!(tool, "js" | "cua_repl.js" | "node_repl.js") {
        if let Some(title) = first_text(input, &["title"]) {
            return Some(title.to_owned());
        }
        regex!(SKY, r#"\bsky\s*\.|["']@oai/sky["']"#);
        let computer =
            tool == "cua_repl.js" || str_of(input, "code").is_some_and(|code| SKY.is_match(code));
        let title = if computer {
            "Computer use"
        } else {
            "Run JavaScript"
        };
        return Some(title.to_owned());
    }
    (tool == "Skill")
        .then(|| first_text(input, &["skill"]))
        .flatten()
        .map(|name| format!("Skill: {name}"))
}

/// `viewedImagePreviewPath` of a trimmed path.
pub(crate) fn viewed_image(path: &str) -> Option<&str> {
    regex!(SCHEME, r"(?i)^[a-z][a-z\d+.-]+://");
    const IMAGES: [&str; 15] = [
        ".apng", ".avif", ".bmp", ".gif", ".ico", ".heic", ".heif", ".jfif", ".jpeg", ".jpg",
        ".png", ".svg", ".tif", ".tiff", ".webp",
    ];
    let lower = js::to_lower_case(path);
    (js::utf16_len(path) <= 4096
        && !path.contains(['\r', '\n'])
        && (lower.starts_with("file://") || !SCHEME.is_match(path))
        && IMAGES.iter().any(|image| lower.ends_with(image)))
    .then_some(path)
}

/// `extractStreamedToolField`: the first field that names the call, from JSON
/// that is still being written.
pub(crate) fn streamed_field(json: &str) -> Option<Value> {
    regex!(
        FIELD,
        r#"[{,]\s*"(file_path|notebook_path|path|filename|fileName|command|cmd|script|pattern|glob|query|url)"\s*:\s*"((?:[^"\\]|\\[^\n\r\x{2028}\x{2029}])*)""#
    );
    FIELD.captures_iter(json).find_map(|found| {
        if !is_top_level(json, found.get(0)?.start()) {
            return None;
        }
        let value: Value = talia_json::parse(&format!("\"{}\"", &found[2])).ok()?;
        let text = value.as_str().filter(|text| !js::trim(text).is_empty())?;
        Some(serde_json::json!({ &found[1]: text }))
    })
}

fn is_top_level(json: &str, offset: usize) -> bool {
    let (mut depth, mut in_string, mut escaped) = (0_i32, false, false);
    for byte in json.bytes().take(offset + 1) {
        match (in_string, byte) {
            (true, _) if escaped => escaped = false,
            (true, b'\\') => escaped = true,
            (_, b'"') => in_string = !in_string,
            (false, b'{' | b'[') => depth += 1,
            (false, b'}' | b']') => depth -= 1,
            _ => {}
        }
    }
    !in_string && depth == 1
}

/// `quoteGitPatchPath`.
pub fn quote_patch_path(path: &str) -> String {
    let special = |ch: char| matches!(ch, '"' | '\\' | '\0'..='\x1f' | '\x7f');
    if !path.contains(special) {
        return path.to_owned();
    }
    let mut quoted = String::from("\"");
    for ch in path.chars() {
        match ch {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            '\x07' => quoted.push_str("\\a"),
            '\x08' => quoted.push_str("\\b"),
            '\t' => quoted.push_str("\\t"),
            '\n' => quoted.push_str("\\n"),
            '\x0b' => quoted.push_str("\\v"),
            '\x0c' => quoted.push_str("\\f"),
            '\r' => quoted.push_str("\\r"),
            ch if special(ch) => quoted.push_str(&format!("\\{:03o}", u32::from(ch))),
            ch => quoted.push(ch),
        }
    }
    quoted.push('"');
    quoted
}
