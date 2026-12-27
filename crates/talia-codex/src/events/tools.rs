//! How a tool call of Codex is shown: file changes as patches, web searches,
//! and the names and sources of MCP and dynamic tools.

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use talia_claude_events::shared::{
    dynamic_title, http_url, is_own_server, is_own_tool, normalize, quote_patch_path, words,
};
use talia_prims::js;

use super::failure::text_of;

fn str_of<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

fn quoted(path: &str) -> String {
    let quoted = quote_patch_path(path);
    if quoted.starts_with('"') {
        quoted
    } else {
        format!("\"{quoted}\"")
    }
}

/// Where an update moves the file.
fn move_path(change: &Value) -> Option<&str> {
    (change["kind"]["type"] == "update")
        .then(|| change["kind"]["move_path"].as_str())
        .flatten()
        .filter(|path| !path.is_empty())
}

/// One file of `codexFileChangePatch`.
fn patch(change: &Value) -> String {
    let (old, diff) = (str_of(change, "path"), str_of(change, "diff"));
    let kind = str_of(&change["kind"], "type");
    let new = move_path(change).unwrap_or(old);
    let rename = if new == old {
        String::new()
    } else {
        regex!(HUNK, r"(?m)^@@");
        format!(
            "similarity index {}%\nrename from {}\nrename to {}\n",
            if HUNK.is_match(diff) { 0 } else { 100 },
            quote_patch_path(old),
            quote_patch_path(new),
        )
    };
    let (from, to) = (quoted(&format!("a/{old}")), quoted(&format!("b/{new}")));
    let git = format!("diff --git {from} {to}\n{rename}");
    if kind == "update" && diff.starts_with("diff --git ") {
        return diff.to_owned();
    }
    if kind == "update" && diff.starts_with("--- ") {
        return format!("{git}{diff}");
    }
    let mut hunks = diff.to_owned();
    // An added or deleted file comes as its contents.
    if kind != "update" && !diff.is_empty() {
        let text = diff.strip_suffix('\n');
        let lines: Vec<&str> = text.unwrap_or(diff).split('\n').collect();
        let range = format!("1,{}", lines.len());
        let (sign, before, after) = if kind == "add" {
            ('+', "0,0", range.as_str())
        } else {
            ('-', range.as_str(), "0,0")
        };
        let lines: Vec<String> = lines.iter().map(|line| format!("{sign}{line}")).collect();
        hunks = format!(
            "@@ -{before} +{after} @@\n{}\n{}",
            lines.join("\n"),
            if text.is_some() {
                ""
            } else {
                "\\ No newline at end of file\n"
            }
        );
    }
    let before = if kind == "add" { "/dev/null" } else { &from };
    let after = if kind == "delete" { "/dev/null" } else { &to };
    let mode = match kind {
        "add" => "new file mode 100644\n",
        "update" => "",
        _ => "deleted file mode 100644\n",
    };
    format!("{git}{mode}--- {before}\n+++ {after}\n{hunks}")
}

/// What a `file_change` item says, or nothing for a call that changes nothing.
pub(super) fn file_change(item: &Value) -> Option<Value> {
    let changes = item["changes"].as_array()?;
    let first = changes.first()?;
    let (kind, diff) = (str_of(&first["kind"], "type"), str_of(first, "diff"));
    // The contents of a lone new file can look like a patch themselves.
    let as_patch = changes.len() > 1
        || (kind != "update" && !diff.is_empty())
        || (kind == "update" && move_path(first).is_some());
    let text = if as_patch {
        let ended = |section: String| match section.ends_with('\n') {
            true => section,
            false => section + "\n",
        };
        changes.iter().map(patch).map(ended).collect()
    } else {
        diff.to_owned()
    };
    let list: Vec<Value> = changes
        .iter()
        .map(|change| match move_path(change) {
            Some(to) => {
                json!({ "operation": change["kind"]["type"], "path": to, "oldPath": change["path"] })
            }
            None => json!({ "operation": change["kind"]["type"], "path": change["path"] }),
        })
        .collect();
    let mut fields = json!({ "fileName": first["path"], "diffStr": text, "changes": list });
    if item["status"] == "declined" {
        fields["toolNonExecutionKind"] = json!("declined");
    }
    Some(fields)
}

/// `webSearchPatterns`.
pub(super) fn web_search(item: &Value) -> Value {
    let action = &item["action"];
    let mut found: Vec<&Value> = Vec::new();
    match action["type"].as_str() {
        Some("search") => {
            found.extend(action["queries"].as_array().into_iter().flatten());
            found.push(&action["query"]);
        }
        Some("openPage") => found.push(&action["url"]),
        Some("findInPage") => found.extend([&action["pattern"], &action["url"]]),
        _ => {}
    }
    found.push(&item["query"]);
    let mut patterns: Vec<&str> = Vec::new();
    for text in found.into_iter().filter_map(text_of) {
        if !patterns.contains(&text) {
            patterns.push(text);
        }
    }
    if patterns.is_empty() {
        json!({})
    } else {
        json!({ "patterns": patterns })
    }
}

/// `mcpToolResultOutput`: what the model got, without the envelope.
fn mcp_result(result: &Value) -> Option<Value> {
    let content = &result["content"];
    let structured = match &result["structuredContent"] {
        Value::Null => None,
        Value::Array(items) if items.is_empty() => None,
        Value::Object(fields) if fields.is_empty() => None,
        other => Some(other),
    };
    match structured {
        Some(structured) if has_image(content) => {
            Some(json!({ "content": content, "structuredContent": structured }))
        }
        Some(structured) => Some(structured.clone()),
        None => Some(content).filter(|content| !content.is_null()).cloned(),
    }
}

/// Whether one of the blocks is a picture the clients can show.
fn has_image(content: &Value) -> bool {
    content.as_array().into_iter().flatten().any(|block| {
        let source = &block["source"];
        let mime = match source["type"].as_str() {
            Some("base64") => &source["media_type"],
            _ if source.is_object() => return false,
            _ => &block["mimeType"],
        };
        let mime = mime.as_str().map(js::to_lower_case);
        block["type"] == "image"
            && matches!(
                mime.as_deref(),
                Some("image/png" | "image/jpeg" | "image/webp" | "image/gif")
            )
    })
}

/// The server and the tool of an MCP call as they are stored: talia's own have
/// other names for the agent.
fn stored(item: &Value) -> (&str, &str) {
    let (server, tool) = (str_of(item, "server"), str_of(item, "tool"));
    match talia_agent_names::stored_server(server) {
        known if is_own_server(known) => (known, talia_agent_names::stored(tool)),
        server => (server, tool),
    }
}

/// `projectCodexDynamicToolItem`, without the status.
pub(super) fn dynamic(item: &Value) -> Value {
    let is_mcp = item["type"] == "mcpToolCall";
    let arguments = &item["arguments"];
    let name = match (is_mcp, text_of(&item["namespace"])) {
        (true, _) => {
            let (server, tool) = stored(item);
            format!("{server}.{tool}")
        }
        (false, Some(namespace)) => format!("{namespace}.{}", str_of(item, "tool")),
        (false, None) => str_of(item, "tool").to_owned(),
    };
    let mut shown = if is_mcp {
        presentation(item)
    } else {
        Map::new()
    };
    // A title of the server's own does not hide what a script says it does.
    let own = shown.get("title").and_then(|title| title.as_str());
    let title = script_title(&name, arguments, own).or_else(|| own.map(str::to_owned));
    if let Some(title) = title {
        shown.insert("title".into(), json!(title));
    }
    if !shown.contains_key("toolSurface") && is_computer(&name, arguments) {
        shown.insert("toolSurface".into(), json!("computer"));
    }
    let kind = shown.get("toolSource").map(|source| &source["kind"]);
    if shown.get("toolSurface") == Some(&json!("computer")) && kind != Some(&json!("computer")) {
        shown.insert(
            "toolSource".into(),
            json!({ "key": "computer-use", "name": "Computer Use", "kind": "computer" }),
        );
    }
    shown.insert("toolName".into(), json!(name));
    shown.insert("input".into(), arguments.clone());
    let output = if is_mcp {
        mcp_output(item)
    } else {
        dynamic_output(item)
    };
    if let Some(output) = output {
        shown.insert("output".into(), output);
    }
    Value::Object(shown)
}

/// `dynamicToolTitle` with the title the server gave.
fn script_title(name: &str, arguments: &Value, given: Option<&str>) -> Option<String> {
    let shown = dynamic_title(name, arguments)?;
    if !matches!(name, "js" | "cua_repl.js" | "node_repl.js")
        || text_of(&arguments["title"]).is_some()
    {
        return Some(shown);
    }
    let lower = |text: &str| js::to_lower_case(text);
    given
        .map(js::trim)
        .filter(|title| !title.is_empty() && lower(title) != "js" && lower(title) != lower(name))
        .map(str::to_owned)
        .or(Some(shown))
}

/// `dynamicToolSurface`.
fn is_computer(name: &str, arguments: &Value) -> bool {
    regex!(SKY, r#"(?-u:\b)sky\s*\.|["']@oai/sky["']"#);
    name == "cua_repl.js"
        || (matches!(name, "js" | "node_repl.js")
            && arguments["code"]
                .as_str()
                .is_some_and(|code| SKY.is_match(code)))
}

fn mcp_output(item: &Value) -> Option<Value> {
    let result = Some(&item["result"])
        .filter(|result| !result.is_null())
        .and_then(mcp_result);
    if item["error"].is_null() {
        return result;
    }
    let mut output = json!({ "error": item["error"]["message"] });
    if let Some(result) = result {
        output["result"] = result;
    }
    Some(output)
}

fn dynamic_output(item: &Value) -> Option<Value> {
    regex!(
        DATA_URL,
        r"(?i)^data:(image/[a-z0-9.+-]+);base64,([A-Za-z0-9+/=]+)$"
    );
    let Some(contents) = item["contentItems"].as_array() else {
        return (item["success"] == false).then(|| json!({ "success": false }));
    };
    let shown = contents.iter().map(|content| {
        let image = (content["type"] == "inputImage")
            .then(|| content["imageUrl"].as_str())
            .flatten()
            .and_then(|url| DATA_URL.captures(url));
        match image {
            Some(image) => json!({
                "type": "image",
                "mimeType": js::to_lower_case(&image[1]),
                "data": &image[2],
            }),
            None => content.clone(),
        }
    });
    Some(shown.collect())
}

fn label(value: &Value) -> Option<String> {
    normalize(value.as_str()?, 160)
}

/// `normalizedImageUrl`.
fn image_url(value: &Value) -> Option<String> {
    let text = value.as_str().filter(|text| js::utf16_len(text) <= 4096)?;
    let url = url::Url::parse(text).ok()?;
    matches!(url.scheme(), "http" | "https" | "data").then(|| url.as_str().to_owned())
}

fn logo(records: [&Value; 3]) -> Option<Value> {
    records.into_iter().find_map(|record| {
        let mut icon = json!({ "_tag": "themed-logo", "logoUrl": image_url(&record["logoUrl"])? });
        let dark = Some(&record["logoUrlDark"]).filter(|dark| !dark.is_null());
        if let Some(dark) = image_url(dark.unwrap_or(&record["logoDarkUrl"])) {
            icon["logoUrlDark"] = json!(dark);
        }
        Some(icon)
    })
}

/// `mcpToolPresentation` of `CodexToolPresentation.ts`.
fn presentation(item: &Value) -> Map<String, Value> {
    let metadata = &item["result"]["_meta"];
    let surface = &metadata["codex/toolSurface"];
    let app = &item["appContext"];
    let logo = logo([surface, &metadata["source"], app]);
    let shown = match surface["kind"].as_str() {
        Some("browserUse") => browser(surface, metadata, app, logo),
        Some("computerUse") => computer(surface, item, app, logo),
        _ => return integration(item, metadata, logo),
    };
    match shown {
        Value::Object(shown) => shown,
        _ => Map::new(),
    }
}

fn browser_name(value: &Value) -> Option<String> {
    let name = label(value)?;
    let lower = js::to_lower_case(&name);
    let has = |part: &str| lower.contains(part);
    let known = if has("chrome") || lower == "chromium" {
        "Chrome"
    } else if has("edge") {
        "Microsoft Edge"
    } else if has("firefox") {
        "Firefox"
    } else if has("safari") {
        "Safari"
    } else if has("arc") {
        "Arc"
    } else if lower == "iab" || has("in-app") {
        "Browser"
    } else {
        &name
    };
    Some(known.to_owned())
}

fn first_url(value: &Value, keys: [&str; 2]) -> Option<String> {
    let found = keys
        .iter()
        .map(|key| &value[*key])
        .find(|url| !url.is_null())?;
    image_url(found)
}

fn browser(surface: &Value, metadata: &Value, app: &Value, logo: Option<Value>) -> Value {
    let screenshot = &surface["screenshot"];
    let used = &metadata["browser_use"];
    let tabs = surface["openTabs"].as_array().into_iter().flatten();
    let tab = tabs.rev().find(|tab| http_url(tab.get("url")).is_some());
    let page = [
        (screenshot, "pageUrl"),
        (used, "url"),
        (tab.unwrap_or(&Value::Null), "url"),
    ]
    .into_iter()
    .find_map(|(record, key)| Some((record, http_url(record.get(key))?)));
    let name = browser_name(&app["appName"])
        .or_else(|| browser_name(&surface["browserFamily"]))
        .or_else(|| browser_name(&surface["backend"]))
        .unwrap_or_else(|| "Browser".to_owned());
    let native = match name.as_str() {
        "Chrome" => Some("Google Chrome"),
        "Microsoft Edge" | "Firefox" | "Safari" | "Arc" => Some(name.as_str()),
        _ => None,
    };
    let icon = logo.or_else(|| {
        let app = json!({ "_tag": "display-name", "displayName": native? });
        Some(json!({ "_tag": "native-app", "app": app }))
    });
    let mut source = json!({
        "key": format!("browser-use:{}", js::to_lower_case(&name)),
        "name": name,
        "kind": if name == "Browser" { "browser" } else { "integration" },
    });
    if let Some(icon) = icon {
        source["icon"] = icon;
    }
    let mut shown = json!({ "toolSurface": "browser", "toolSource": source });
    if let Some((record, url)) = page {
        let mut icon = json!({ "_tag": "website", "pageUrl": url });
        if let Some(url) = first_url(record, ["faviconUrl", "favIconUrl"]) {
            icon["faviconUrl"] = json!(url);
        }
        if let Some(url) = first_url(record, ["faviconUrlDark", "favIconUrlDark"]) {
            icon["faviconUrlDark"] = json!(url);
        }
        shown["toolIcon"] = icon;
    }
    shown
}

fn computer(surface: &Value, item: &Value, context: &Value, logo: Option<Value>) -> Value {
    regex!(APP_ID, "^[A-Za-z0-9._-]+$");
    let app = &surface["app"];
    let id = (app["kind"] == "appId")
        .then(|| text_of(&app["appId"]))
        .flatten()
        .filter(|id| id.len() <= 512 && APP_ID.is_match(id));
    let display = (app["kind"] == "displayName")
        .then(|| label(&app["displayName"]))
        .flatten();
    let arguments = &item["arguments"];
    let known = |id: &str| {
        let name = match id.to_ascii_lowercase().as_str() {
            "com.apple.finder" => "Finder",
            "com.apple.safari" => "Safari",
            "com.google.chrome" => "Chrome",
            "com.microsoft.edgemac" => "Microsoft Edge",
            "org.mozilla.firefox" => "Firefox",
            "company.thebrowser.browser" => "Arc",
            _ => return None,
        };
        Some(name.to_owned())
    };
    let name = label(&context["appName"])
        .or_else(|| label(&arguments["appName"]))
        .or_else(|| label(&arguments["application"]))
        .or_else(|| label(&arguments["app"]))
        .or_else(|| display.clone())
        .or_else(|| id.and_then(known))
        .unwrap_or_else(|| "Computer Use".to_owned());
    let app = match (id, &display) {
        (Some(id), _) => Some(json!({ "_tag": "app-id", "appId": id })),
        (None, Some(name)) => Some(json!({ "_tag": "display-name", "displayName": name })),
        (None, None) => None,
    };
    let key = match (id, &display) {
        (Some(id), _) => native_app_key(id),
        (None, Some(name)) => format!("native-app-name:{}", js::to_lower_case(name)),
        (None, None) => "computer-use".to_owned(),
    };
    let native = app.map(|app| json!({ "_tag": "native-app", "app": app }));
    let mut source = json!({ "key": key, "name": name, "kind": "computer" });
    if let Some(icon) = logo.or_else(|| native.clone()) {
        source["icon"] = icon;
    }
    let mut shown = json!({ "toolSurface": "computer", "toolSource": source });
    if let Some(icon) = native {
        shown["toolIcon"] = icon;
    }
    shown
}

fn native_app_key(id: &str) -> String {
    let key = format!("native-app:{}", id.to_ascii_lowercase());
    if key.len() <= 512 {
        return key;
    }
    let digest: String = Sha256::digest(key.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("{}:{digest}", &key[..512 - digest.len() - 1])
}

/// `mcpToolPresentation` of the shared package, for a call of Codex.
fn integration(item: &Value, metadata: &Value, logo: Option<Value>) -> Map<String, Value> {
    let app = &item["appContext"];
    let mut shown = Map::new();
    let connector = Some(&app["connectorId"]).filter(|id| !id.is_null());
    let display = label(&app["appName"]);
    let (server, tool) = stored(item);
    let server = label(connector.unwrap_or(&Value::from(server)));
    let tool = label(&Value::from(tool));
    if let (Some(server), Some(tool)) = (&server, &tool)
        && is_own_tool(server, tool)
    {
        return shown;
    }
    let title =
        label(&app["actionName"]).or_else(|| server.as_ref().and(tool.as_deref()).and_then(words));
    if let Some(title) = title {
        shown.insert("title".into(), json!(title));
    }
    let Some(server) = server.filter(|server| !is_own_server(server)) else {
        return shown;
    };
    let source = &metadata["source"];
    let name = display
        .or_else(|| label(&source["name"]))
        .or_else(|| words(&server))
        .unwrap_or_else(|| server.clone());
    let url = |key: &str| {
        http_url(logo.as_ref().and_then(|logo| logo.get(key))).or_else(|| http_url(source.get(key)))
    };
    let mut origin = json!({
        "key": format!("mcp:{}", js::to_lower_case(&server)),
        "name": name,
        "kind": "integration",
    });
    if let Some(light) = url("logoUrl") {
        let mut icon = json!({ "_tag": "themed-logo", "logoUrl": light });
        if let Some(dark) = url("logoUrlDark") {
            icon["logoUrlDark"] = json!(dark);
        }
        origin["icon"] = icon.clone();
        shown.insert("toolIcon".into(), icon);
    }
    shown.insert("toolSource".into(), origin);
    shown
}
