//! What a theme, its CSS and a sidebar row layout may be
//! (`contracts/server.ts`, `shared/themeCss.ts`, `shared/sidebarRowLayout.ts`).

use std::sync::LazyLock;

use regress::Regex;
use serde_json::{Map, Value};
use talia_prims::js;

/// The texts and names upstream comes with (`upstream/make.mjs`).
static DATA: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(include_str!("../data/themes.json")).unwrap_or_default());

/// The longest CSS a theme may carry.
const CSS_MAX_LENGTH: usize = 100_000;

/// The guide `t3_theme_read` returns.
#[must_use]
pub fn guide() -> &'static str {
    DATA["guide"].as_str().unwrap_or_default()
}

/// The sidebar row layout that is shown when none was set.
#[must_use]
pub fn default_layout() -> &'static Value {
    &DATA["defaultLayout"]
}

/// The themes every client has.
#[must_use]
pub fn built_in() -> &'static Value {
    &DATA["builtIn"]
}

/// The built-in that is set as "no default".
#[must_use]
pub fn stock() -> &'static str {
    DATA["stock"].as_str().unwrap_or_default()
}

/// `EnvironmentThemeId`.
#[must_use]
pub fn is_id(id: &str) -> bool {
    let inner = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit();
    let bytes = id.as_bytes();
    !matches!(id, "system" | "light" | "dark")
        && bytes.len() <= 48
        && bytes.first().copied().is_some_and(inner)
        && bytes.iter().all(|&c| inner(c) || c == b'-')
}

/// Whether a file may be published under this id.
#[must_use]
pub fn is_publishable(id: &str) -> bool {
    let taken = DATA["unpublishable"].as_array();
    !taken.is_some_and(|taken| taken.iter().any(|it| it == id))
}

fn is_color(value: &str) -> bool {
    let digits = value.strip_prefix('#').unwrap_or_default();
    matches!(digits.len(), 3 | 6) && digits.bytes().all(|c| c.is_ascii_hexdigit())
}

/// `TrimmedNonEmptyString` with a maximum length.
fn trimmed(value: &Value, max: usize) -> Option<&str> {
    let text = js::trim(value.as_str()?);
    (!text.is_empty() && text.encode_utf16().count() <= max).then_some(text)
}

fn colors(value: &Value) -> Option<Value> {
    let mut colors = Map::new();
    for (role, color) in value.as_object()? {
        let named = role.len() <= 64
            && role.bytes().next().is_some_and(|c| c.is_ascii_alphabetic())
            && role.bytes().all(|c| c.is_ascii_alphanumeric());
        if !named {
            return None;
        }
        colors.insert(role.clone(), trimmed(color, 64)?.into());
    }
    Some(colors.into())
}

/// A theme file as `EnvironmentThemeFile` reads it: only the fields it knows,
/// in its order. `None` if one of them does not fit.
#[must_use]
pub fn theme_file(value: &Value) -> Option<Map<String, Value>> {
    let given = value.as_object()?;
    let mut file = Map::new();
    let mut keep = |key: &str, value: Value| file.insert(key.to_owned(), value);
    if let Some(version) = given.get("version") {
        (version.as_f64() == Some(1.0)).then_some(())?;
        keep("version", 1.into());
    }
    keep("name", trimmed(given.get("name")?, 48)?.into());
    let appearance = given.get("appearance")?.as_str()?;
    matches!(appearance, "light" | "dark").then_some(())?;
    keep("appearance", appearance.into());
    for key in ["canvas", "accent"] {
        if let Some(color) = given.get(key) {
            keep(key, color.as_str().filter(|color| is_color(color))?.into());
        }
    }
    if let Some(given) = given.get("colors") {
        keep("colors", colors(given)?);
    }
    if let Some(given) = given.get("variants") {
        let given = given.as_object()?;
        let mut variants = Map::new();
        for key in ["light", "dark"] {
            if let Some(given) = given.get(key) {
                variants.insert(key.to_owned(), colors(given)?);
            }
        }
        keep("variants", variants.into());
    }
    if let Some(css) = given.get("css") {
        let css = css.as_str()?;
        (css.encode_utf16().count() <= CSS_MAX_LENGTH).then_some(())?;
        keep("css", css.into());
    }
    Some(file)
}

/// `environmentThemeFileHasColors`.
#[must_use]
pub fn has_colors(file: &Map<String, Value>) -> bool {
    (file.contains_key("canvas") && file.contains_key("accent"))
        || file
            .get("colors")
            .and_then(Value::as_object)
            .is_some_and(|colors| !colors.is_empty())
}

// `themeCss.ts`, pattern for pattern. `(?:\s|\S)` stands for `[\s\S]`, which
// this engine tries to the end of the text each time.
const ESCAPE: &str =
    r"\\(?:(?:[0-9a-fA-F]{6}|[0-9a-fA-F]{1,5}(?![0-9a-fA-F]))(?:\r\n|[\n\r\f])?|\r\n|[^0-9a-fA-F])";

fn pattern(source: &str, flags: &str) -> Option<Regex> {
    Regex::with_flags(source, flags).ok()
}

static CSS_TOKENS: LazyLock<Option<Regex>> = LazyLock::new(|| {
    let string = format!(r#""(?:{ESCAPE}|[^"\\\n\r\f])*"|'(?:{ESCAPE}|[^'\\\n\r\f])*'"#);
    let source = format!(
        r#"\/\*(?:\s|\S)*?\*\/|url\((?![ \t\n\f\r]*["'])([^)]*)|url\([ \t\n\f\r]*({string})|{string}|{ESCAPE}"#
    );
    pattern(&source, "gi")
});
static LOCAL_ADDRESS: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r##"^[ \t\n\f\r]*["']?(?:data:|#)"##, "i"));
static FETCHES_BY_STRING: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r"image-set\(|\bsrc\(", "i"));
static URL_NOT_LOCAL: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r##"url\((?![ \t\n\f\r]*["']?(?:data:|#))"##, "i"));
static IMPORT: LazyLock<Option<Regex>> = LazyLock::new(|| pattern("@import", "i"));

fn found(pattern: &LazyLock<Option<Regex>>, text: &str) -> bool {
    // A pattern that does not build refuses everything.
    pattern.as_ref().is_none_or(|it| it.find(text).is_some())
}

/// The stylesheet with its strings and comments removed, keeping `url(` where
/// an address can load a file.
fn without_strings(css: &str) -> String {
    let Some(tokens) = CSS_TOKENS.as_ref() else {
        return css.to_owned();
    };
    let mut code = String::new();
    let mut after = 0;
    for token in tokens.find_iter(css) {
        code.push_str(&css[after..token.start()]);
        after = token.end();
        let text = &css[token.range()];
        let address = token.group(1).or_else(|| token.group(2));
        if let Some(address) = address {
            let local = LOCAL_ADDRESS
                .as_ref()
                .is_some_and(|it| it.find(&css[address]).is_some());
            if !local {
                code.push_str("url(");
            }
        } else if !(text.starts_with("/*") || text.starts_with(['"', '\''])) {
            code.push_str(text);
        }
    }
    code.push_str(&css[after..]);
    code
}

/// `themeCssLoadsRemoteFiles`: a text check for early feedback; the clients'
/// own check is the guard.
#[must_use]
pub fn loads_remote_files(css: &str) -> bool {
    let code = without_strings(css);
    found(&IMPORT, &code) || found(&FETCHES_BY_STRING, &code) || found(&URL_NOT_LOCAL, &code)
}

const LINES: [&str; 4] = ["top", "middle", "bottom", "hidden"];
const ITEMS: [&str; 12] = [
    "title",
    "projectIcon",
    "projectName",
    "environment",
    "branch",
    "terminals",
    "pullRequest",
    "issues",
    "agents",
    "subagents",
    "time",
    "spacer",
];
const MAX_SPACERS: usize = 6;

fn forms(item: &str) -> &'static [&'static str] {
    match item {
        "environment" | "branch" => &["wide", "compact"],
        "title" => &["truncate", "wrap"],
        _ => &[],
    }
}

/// `sidebarRowLayoutProblem`: why an agent's layout cannot be set.
#[must_use]
pub fn layout_problem(layout: &Map<String, Value>) -> Option<String> {
    if layout.is_empty() {
        return None;
    }
    let mut placed = Vec::new();
    let mut spacers = 0;
    for (line, values) in layout {
        let values: Vec<&str> = values
            .as_array()
            .map(|values| values.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        if line == "keep" {
            let both =
                values.len() == 2 && values.contains(&"middle") && values.contains(&"bottom");
            if !values.is_empty() && !both {
                return Some(r#"`keep` must be [] or ["middle", "bottom"]."#.to_owned());
            }
            continue;
        }
        if !LINES.contains(&line.as_str()) {
            let lines = LINES.join(", ");
            return Some(format!(r#""{line}" is not a line. Use {lines}, keep."#));
        }
        for value in values {
            let mut parts = value.split(':');
            let item = parts.next().unwrap_or_default();
            let (form, extra) = (parts.next(), parts.next());
            if !ITEMS.contains(&item) || extra.is_some() {
                let items = ITEMS.join(", ");
                return Some(format!(r#""{value}" is not an item. Use {items}."#));
            }
            if let Some(form) = form
                && !forms(item).contains(&form)
            {
                return Some(match forms(item) {
                    [] => format!(r#""{item}" has no forms."#),
                    forms => format!(
                        r#""{item}" takes the forms {}, not "{form}"."#,
                        forms.join(", ")
                    ),
                });
            }
            if item == "spacer" {
                if line == "hidden" {
                    return Some("A spacer cannot be hidden. Leave it out.".to_owned());
                }
                spacers += 1;
                if spacers > MAX_SPACERS {
                    return Some(format!("Use at most {MAX_SPACERS} spacers."));
                }
                continue;
            }
            if item == "title" && line == "hidden" {
                return Some("The title cannot be hidden.".to_owned());
            }
            if placed.contains(&item) {
                return Some(format!(r#""{item}" appears more than once."#));
            }
            placed.push(item);
        }
    }
    let missing: Vec<&str> = ITEMS
        .into_iter()
        .filter(|item| *item != "spacer" && !placed.contains(item))
        .collect();
    (!missing.is_empty()).then(|| {
        format!(
            r#"Place every item. Missing: {}. Put ones to hide in "hidden"."#,
            missing.join(", ")
        )
    })
}
