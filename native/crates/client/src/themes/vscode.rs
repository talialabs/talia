//! VS Code color theme files (`vscodeThemeImport.ts`): the text may have comments and commas
//! before a closing bracket; its workbench colours become the theme's and its token rules the
//! colours of code.
//!
//! `include` is not followed, as the web app does not for a file chosen by hand: nothing such a
//! file names is read.

use std::sync::OnceLock;

use regex::Regex;
use serde_json::{Map, Value, json};

use super::color;
use super::import::{humanized, truncated_name};
use super::{Mode, Refused, Theme, id_from_name, is_reserved, parse_value, refused, stock, vivid};

/// The text without comments and without commas before a closing bracket, as `jsonc-parser` reads
/// it. None where a comment or a string has no end.
pub(super) fn plain_json(text: &str) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    // Where in `out` the last comma is, while nothing but blanks came after it.
    let mut comma: Option<usize> = None;
    // The last character that was not a blank or part of a comment.
    let mut last = ' ';
    while let Some(one) = chars.next() {
        match one {
            '"' => {
                comma = None;
                out.push('"');
                loop {
                    let next = chars.next()?;
                    out.push(next);
                    match next {
                        '"' => break,
                        '\\' => out.push(chars.next()?),
                        _ => {}
                    }
                }
                last = '"';
            }
            '/' if chars.peek() == Some(&'/') => {
                while chars.peek().is_some_and(|&one| one != '\n' && one != '\r') {
                    chars.next();
                }
                out.push(' ');
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut star = false;
                loop {
                    let next = chars.next()?;
                    if star && next == '/' {
                        break;
                    }
                    star = next == '*';
                }
                out.push(' ');
            }
            ' ' | '\t' | '\n' | '\r' => out.push(one),
            _ => {
                if matches!(one, '}' | ']')
                    && let Some(at) = comma
                {
                    out.replace_range(at..=at, " ");
                }
                // A comma after nothing is a mistake and stays one.
                comma = (one == ',' && !matches!(last, '[' | '{' | ',' | ':' | ' '))
                    .then_some(out.len());
                out.push(one);
                last = one;
            }
        }
    }
    Some(out)
}

/// `isVsCodeThemeFile`.
pub(super) fn is_theme(value: &Value) -> bool {
    let Some(file) = value.as_object() else {
        return false;
    };
    if file.get("version").and_then(Value::as_f64) == Some(1.0) {
        return false;
    }
    let workbench = file
        .get("colors")
        .and_then(Value::as_object)
        .is_some_and(|colors| colors.keys().any(|key| key.contains('.')));
    workbench || file.get("tokenColors").is_some_and(Value::is_array)
}

/// Red, green and blue of 0 to 255, not rounded, and the opacity.
#[derive(Clone, Copy)]
struct Rgba {
    rgb: [f64; 3],
    a: f64,
}

/// `Number.parseFloat`: the number the text starts with.
fn parse_float(text: &str) -> Option<f64> {
    static NUMBER: OnceLock<Option<Regex>> = OnceLock::new();
    let number = NUMBER
        .get_or_init(|| Regex::new(r"^\s*[+-]?(?:\d+\.?\d*|\.\d+)(?:[eE][+-]?\d+)?").ok())
        .as_ref()?;
    number.find(text)?.as_str().trim_start().parse().ok()
}

/// A percentage as a share of one, any other number as it is.
fn share(text: &str) -> Option<f64> {
    let value = parse_float(text)?;
    let value = if text.ends_with('%') {
        value / 100.0
    } else {
        value
    };
    value.is_finite().then_some(value)
}

fn decoded(value: f64) -> f64 {
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

fn encoded(value: f64) -> f64 {
    let c = value.clamp(0.0, 1.0);
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// `color(display-p3 r g b / a)` and `color(srgb ..)`.
fn color_function(value: &str) -> Option<Rgba> {
    static FORM: OnceLock<Option<Regex>> = OnceLock::new();
    let form = FORM
        .get_or_init(|| Regex::new(r"^(?i-u:color)\(\s*((?i-u:display-p3|srgb))\s+([^)]+)\)$").ok())
        .as_ref()?;
    let found = form.captures(value)?;
    let space = found[1].to_ascii_lowercase();
    let mut parts = found[2].split('/');
    let channels: Vec<Option<f64>> = parts.next()?.split_whitespace().map(share).collect();
    let [Some(r), Some(g), Some(b)] = channels[..] else {
        return None;
    };
    let alpha = match parts.next() {
        None => 1.0,
        Some(part) => share(part.trim())?,
    };
    let a = alpha.clamp(0.0, 1.0);
    if space == "srgb" {
        return Some(Rgba {
            rgb: [r * 255.0, g * 255.0, b * 255.0],
            a,
        });
    }
    let [r, g, b] = [r, g, b].map(decoded);
    let rgb = [
        1.224_940_176_280_5 * r - 0.224_940_176_280_5 * g,
        -0.042_056_961_239 * r + 1.042_056_961_239 * g,
        -0.019_637_554_764_3 * r - 0.078_636_065_501_2 * g + 1.098_273_620_265_6 * b,
    ];
    Some(Rgba {
        rgb: rgb.map(|one| encoded(one) * 255.0),
        a,
    })
}

fn color_text(text: &str) -> Option<Rgba> {
    let trimmed = text.trim();
    if trimmed.starts_with("color(") {
        return color_function(trimmed);
    }
    let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if !matches!(hex.len(), 3 | 4 | 6 | 8) || !hex.bytes().all(|one| one.is_ascii_hexdigit()) {
        return None;
    }
    let width = if hex.len() <= 4 { 1 } else { 2 };
    let channel = |at: usize| {
        let part = &hex[at * width..(at + 1) * width];
        let value = u8::from_str_radix(part, 16).unwrap_or(0);
        f64::from(value) * if width == 1 { 17.0 } else { 1.0 }
    };
    Some(Rgba {
        rgb: [channel(0), channel(1), channel(2)],
        a: if hex.len() == 4 || hex.len() == 8 {
            channel(3) / 255.0
        } else {
            1.0
        },
    })
}

fn color_of(value: Option<&Value>) -> Option<Rgba> {
    color_text(value?.as_str()?)
}

fn to_hex(rgb: [f64; 3]) -> String {
    color::rgb_hex(rgb.map(|one| one.round().clamp(0.0, 255.0)))
}

/// A translucent colour laid on its surface: a theme's colours are opaque.
fn flattened(color: Rgba, base: [f64; 3]) -> String {
    if color.a >= 1.0 {
        return to_hex(color.rgb);
    }
    to_hex(std::array::from_fn(|at| {
        color.rgb[at] * color.a + base[at] * (1.0 - color.a)
    }))
}

fn luminance([r, g, b]: [f64; 3]) -> f64 {
    let channel = |value: f64| {
        let ratio = value / 255.0;
        if ratio <= 0.03928 {
            ratio / 12.92
        } else {
            ((ratio + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b)
}

/// The sRGB of a hex or an `oklch()`.
fn rgb_of(value: &str) -> [f64; 3] {
    let hex = color::to_hex(value);
    color_text(hex.as_deref().unwrap_or(value)).map_or([0.0; 3], |one| one.rgb)
}

fn contrast(first: [f64; 3], second: [f64; 3]) -> f64 {
    let (a, b) = (luminance(first), luminance(second));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

fn stands_apart(first: &str, second: &str) -> bool {
    contrast(rgb_of(first), rgb_of(second)) >= 1.1
}

/// The kinds of code and the TextMate scopes that stand for them, tried in order.
const SCOPES: [(&str, &[&str]); 28] = [
    ("comment", &["comment"]),
    ("string", &["string"]),
    ("string.escape", &["constant.character.escape"]),
    ("string.regex", &["string.regexp"]),
    ("number", &["constant.numeric"]),
    (
        "boolean",
        &["constant.language.boolean", "constant.language"],
    ),
    ("constant", &["variable.other.constant", "constant"]),
    ("keyword", &["keyword.control", "keyword", "storage"]),
    ("keyword.declaration", &["storage.type", "storage"]),
    ("keyword.import", &["keyword.control.import"]),
    ("operator", &["keyword.operator"]),
    ("function", &["entity.name.function", "support.function"]),
    (
        "type",
        &["entity.name.type", "entity.name.class", "support.type"],
    ),
    ("variable", &["variable.other.readwrite", "variable"]),
    ("variable.parameter", &["variable.parameter"]),
    ("variable.special", &["variable.language"]),
    (
        "property",
        &["variable.other.property", "support.type.property-name"],
    ),
    ("punctuation", &["punctuation"]),
    ("tag", &["entity.name.tag"]),
    ("attribute", &["entity.other.attribute-name"]),
    ("namespace", &["entity.name.namespace"]),
    ("title", &["markup.heading"]),
    ("emphasis", &["markup.italic"]),
    ("emphasis.strong", &["markup.bold"]),
    ("link_uri", &["markup.underline.link"]),
    ("text.literal", &["markup.inline.raw"]),
    ("diff.plus", &["markup.inserted"]),
    ("diff.minus", &["markup.deleted"]),
];

struct Rule<'a> {
    selectors: Vec<&'a str>,
    settings: &'a Map<String, Value>,
}

/// No more rules than this are looked at (the web app takes as many from a package).
const MOST_RULES: usize = 2_000;
/// Nor more selectors of one rule.
const MOST_SELECTORS: usize = 64;

fn selector(text: &str) -> Option<&str> {
    let text = text.trim();
    let word = |one: u8| one.is_ascii_alphanumeric() || one == b'_';
    let ok = text.bytes().next().is_some_and(word)
        && text
            .bytes()
            .all(|one| word(one) || one == b'.' || one == b'-');
    ok.then_some(text)
}

fn rules(token_colors: &[Value]) -> Vec<Rule<'_>> {
    let rules = token_colors.iter().filter_map(|rule| {
        let settings = rule.as_object()?.get("settings")?.as_object()?;
        let scopes: Vec<&str> = match rule.get("scope") {
            Some(Value::String(all)) => all.split(',').collect(),
            Some(Value::Array(all)) => all.iter().filter_map(Value::as_str).collect(),
            _ => Vec::new(),
        };
        let selectors = scopes.into_iter().filter_map(selector);
        Some(Rule {
            selectors: selectors.take(MOST_SELECTORS).collect(),
            settings,
        })
    });
    rules.take(MOST_RULES).collect()
}

/// TextMate's order: the longest matching selector wins, then the later rule.
fn lookup<'a>(rules: &[Rule<'a>], scope: &str, key: &str) -> Option<&'a Value> {
    let mut value = None;
    let mut depth = 0;
    for rule in rules {
        let Some(set) = rule.settings.get(key) else {
            continue;
        };
        for selector in &rule.selectors {
            let under = scope
                .strip_prefix(selector)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'));
            // First, for a stranger's theme may have very many long selectors.
            if !under {
                continue;
            }
            let parts = selector.split('.').count();
            if parts >= depth {
                depth = parts;
                value = Some(set);
            }
        }
    }
    value
}

/// `parseTokenColors`: the colours of code.
fn syntax(token_colors: &[Value], canvas: [f64; 3], foreground: Option<String>) -> Option<Value> {
    let rules = rules(token_colors);
    let mut syntax = Map::new();
    for (token, scopes) in SCOPES {
        for scope in scopes {
            let color = color_of(lookup(&rules, scope, "foreground"));
            let font = lookup(&rules, scope, "fontStyle").and_then(Value::as_str);
            let mut style = Map::new();
            if let Some(color) = color {
                style.insert("color".to_owned(), json!(flattened(color, canvas)));
            }
            if font == Some("") {
                style.insert("font_style".to_owned(), json!("normal"));
                style.insert("font_weight".to_owned(), json!(400));
            }
            let has = |word: &str| {
                font.is_some_and(|font| font.split_whitespace().any(|one| one == word))
            };
            if has("italic") {
                style.insert("font_style".to_owned(), json!("italic"));
            }
            if has("bold") {
                style.insert("font_weight".to_owned(), json!(700));
            }
            if style.is_empty() {
                continue;
            }
            syntax.insert(token.to_owned(), Value::Object(style));
            break;
        }
    }
    if syntax.is_empty() {
        return None;
    }
    // Code no rule names takes the editor's colour of words.
    if let Some(color) = foreground {
        syntax.insert("foreground".to_owned(), json!({"color": color}));
    }
    Some(Value::Object(syntax))
}

fn name_of(file: &Map<String, Value>) -> String {
    ["displayName", "name"]
        .iter()
        .filter_map(|key| file.get(*key).and_then(Value::as_str))
        .map(|name| truncated_name(&humanized(name)).to_owned())
        .find(|name| !name.is_empty())
        .unwrap_or_else(|| "VS Code theme".to_owned())
}

/// `parseVsCodeThemeFile`.
pub(super) fn parse(value: &Value) -> Result<Theme, Refused> {
    let Some(file) = value.as_object() else {
        return refused("Theme files must contain a JSON object.");
    };
    let empty = Map::new();
    let colors = file
        .get("colors")
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    let pick = |keys: &[&str]| keys.iter().find_map(|key| color_of(colors.get(*key)));
    let over = |base: [f64; 3], keys: &[&str]| pick(keys).map(|one| flattened(one, base));

    let Some(canvas) = pick(&["editor.background", "editorPane.background"]) else {
        return refused(
            "That VS Code theme has no \"editor.background\" color, so there is nothing to build a palette from.",
        );
    };
    let canvas = canvas.rgb;
    let kind = file.get("type").and_then(Value::as_str);
    let appearance = match kind.map(str::to_lowercase).as_deref() {
        Some("light" | "hc-light") => Mode::Light,
        Some("dark" | "hc-black") => Mode::Dark,
        _ if luminance(canvas) < 0.179 => Mode::Dark,
        _ => Mode::Light,
    };
    let canvas_hex = to_hex(canvas);
    let raised = over(canvas, &["editorWidget.background", "dropdown.background"]);
    let visible = |candidate: &str| {
        stands_apart(candidate, &canvas_hex)
            && raised
                .as_deref()
                .is_none_or(|raised| stands_apart(candidate, raised))
    };

    let chosen = [
        "focusBorder",
        "button.background",
        "textLink.foreground",
        "activityBarBadge.background",
        "progressBar.background",
        "badge.background",
    ]
    .iter()
    .find_map(|key| {
        let candidate = color_of(colors.get(*key))?;
        let hex = flattened(candidate, canvas);
        visible(&hex).then_some((candidate, hex))
    });
    let (accent, accent_hex) = chosen.unwrap_or_else(|| {
        let standard = color::to_hex(stock(appearance).get("accent")).unwrap_or_default();
        let hex = [standard.as_str(), "#ffffff", "#000000"]
            .into_iter()
            .find(|one| visible(one))
            .unwrap_or(&standard)
            .to_owned();
        let color = color_text(&hex).unwrap_or(Rgba {
            rgb: canvas,
            a: 1.0,
        });
        (color, hex)
    });
    let muted_accent = flattened(Rgba { a: 0.2, ..accent }, canvas);
    let derived = vivid(appearance, &canvas_hex, &muted_accent);
    let own = |role: &str| derived.get(role).to_owned();
    let or_derived = |found: Option<String>, role: &str| found.unwrap_or_else(|| own(role));

    let sidebar_hex = or_derived(
        over(canvas, &["sideBar.background", "activityBar.background"]),
        "sidebar",
    );
    let sidebar = rgb_of(&sidebar_hex);
    let terminal_hex = or_derived(
        over(canvas, &["terminal.background", "panel.background"]),
        "terminalBackground",
    );
    let terminal = rgb_of(&terminal_hex);

    // What the file says where it can be read on the surface, else what was derived.
    let readable = |surface: &str, role: &str, keys: &[&str]| {
        let surface = rgb_of(surface);
        let reads = |candidate: &str| contrast(rgb_of(candidate), surface) >= 4.5;
        if let Some(said) = over(surface, keys).filter(|said| reads(said)) {
            return said;
        }
        let fallback = own(role);
        if reads(&fallback) {
            return fallback;
        }
        let other = if luminance(surface) < 0.179 {
            "#ffffff"
        } else {
            "#000000"
        };
        other.to_owned()
    };
    let status = |role: &str, keys: &[&str]| {
        let said = over(canvas, keys).filter(|said| stands_apart(said, &canvas_hex));
        let base = said.unwrap_or_else(|| own(role));
        super::derive::readable_on(&base, &canvas_hex, 4.5)
    };

    let surface_raised = or_derived(raised.clone(), "surfaceRaised");
    let action = over(canvas, &["button.background"])
        .filter(|hex| stands_apart(hex, &canvas_hex) && stands_apart(hex, &surface_raised))
        .unwrap_or_else(|| accent_hex.clone());
    let input_fits = |one: &str| stands_apart(one, &canvas_hex) && stands_apart(one, &action);
    let input = ["input.background", "input.border"]
        .iter()
        .filter_map(|key| over(canvas, &[key]))
        .find(|one| input_fits(one))
        .or_else(|| {
            [
                own("input"),
                own("surfaceRaised"),
                stock(appearance).get("input").to_owned(),
                "#000000".to_owned(),
                "#ffffff".to_owned(),
                "#808080".to_owned(),
            ]
            .into_iter()
            .find(|one| input_fits(one))
        })
        .unwrap_or_else(|| "#808080".to_owned());
    let found = or_derived(
        over(canvas, &["editor.findMatchHighlightBackground"]),
        "searchMatchBackground",
    );
    let active = or_derived(
        over(canvas, &["editor.findMatchBackground"]),
        "searchMatchActiveBackground",
    );

    let overrides: Vec<(&str, String)> = vec![
        ("canvas", canvas_hex.clone()),
        (
            "text",
            readable(&canvas_hex, "text", &["editor.foreground", "foreground"]),
        ),
        (
            "textMuted",
            readable(
                &canvas_hex,
                "textMuted",
                &["descriptionForeground", "disabledForeground"],
            ),
        ),
        (
            "surface",
            or_derived(over(canvas, &["editorWidget.background"]), "surface"),
        ),
        ("surfaceRaised", surface_raised.clone()),
        (
            "surfaceOverlay",
            or_derived(
                over(
                    canvas,
                    &[
                        "menu.background",
                        "quickInput.background",
                        "dropdown.background",
                    ],
                ),
                "surfaceOverlay",
            ),
        ),
        (
            "border",
            or_derived(
                over(
                    canvas,
                    &["panel.border", "editorGroup.border", "contrastBorder"],
                ),
                "border",
            ),
        ),
        ("input", input),
        (
            "placeholder",
            readable(
                &surface_raised,
                "placeholder",
                &["input.placeholderForeground"],
            ),
        ),
        (
            "error",
            status("error", &["editorError.foreground", "errorForeground"]),
        ),
        ("warning", status("warning", &["editorWarning.foreground"])),
        (
            "accentSurface",
            or_derived(
                over(
                    canvas,
                    &["list.activeSelectionBackground", "list.hoverBackground"],
                ),
                "accentSurface",
            ),
        ),
        (
            "codeBackground",
            or_derived(
                over(canvas, &["textCodeBlock.background"]),
                "codeBackground",
            ),
        ),
        ("searchMatchBackground", found.clone()),
        (
            "searchMatchForeground",
            readable(
                &found,
                "searchMatchForeground",
                &[
                    "editor.findMatchHighlightForeground",
                    "editor.foreground",
                    "foreground",
                ],
            ),
        ),
        ("searchMatchActiveBackground", active.clone()),
        (
            "searchMatchActiveForeground",
            readable(
                &active,
                "searchMatchActiveForeground",
                &[
                    "editor.findMatchForeground",
                    "editor.foreground",
                    "foreground",
                ],
            ),
        ),
        ("sidebar", sidebar_hex.clone()),
        (
            "sidebarForeground",
            readable(&sidebar_hex, "sidebarForeground", &["sideBar.foreground"]),
        ),
        (
            "sidebarBorder",
            or_derived(over(sidebar, &["sideBar.border"]), "sidebarBorder"),
        ),
        (
            "sidebarRowHover",
            or_derived(over(sidebar, &["list.hoverBackground"]), "sidebarRowHover"),
        ),
        (
            "sidebarRowActive",
            or_derived(
                over(
                    sidebar,
                    &["list.inactiveSelectionBackground", "list.hoverBackground"],
                ),
                "sidebarRowActive",
            ),
        ),
        (
            "sidebarRowSelected",
            or_derived(
                over(sidebar, &["list.activeSelectionBackground"]),
                "sidebarRowSelected",
            ),
        ),
        ("terminalBackground", terminal_hex.clone()),
        (
            "terminalForeground",
            readable(
                &terminal_hex,
                "terminalForeground",
                &["terminal.foreground"],
            ),
        ),
        (
            "terminalCursor",
            or_derived(
                over(
                    terminal,
                    &["terminalCursor.foreground", "editorCursor.foreground"],
                ),
                "terminalCursor",
            ),
        ),
        (
            "terminalSelection",
            or_derived(
                over(
                    terminal,
                    &["terminal.selectionBackground", "editor.selectionBackground"],
                ),
                "terminalSelection",
            ),
        ),
        (
            "terminalScrollbar",
            or_derived(
                over(terminal, &["scrollbarSlider.background"]),
                "terminalScrollbar",
            ),
        ),
        ("accent", accent_hex.clone()),
        ("focus", accent_hex.clone()),
        ("messageAction", action.clone()),
        (
            "messageActionForeground",
            readable(&action, "messageActionForeground", &["button.foreground"]),
        ),
        (
            "accentForeground",
            readable(&accent_hex, "accentForeground", &["button.foreground"]),
        ),
    ];
    let mut all = derived.clone();
    for (role, value) in overrides {
        all.set(role, value);
    }

    let name = name_of(file);
    let generated = id_from_name(&name);
    let foreground = over(canvas, &["editor.foreground", "foreground"]);
    let code = file
        .get("tokenColors")
        .and_then(Value::as_array)
        .and_then(|rules| syntax(rules, canvas, foreground));
    let mut theme = json!({
        "version": 1,
        "name": name,
        "appearance": appearance.name(),
        "colors": all.object(),
    });
    if let Some(object) = theme.as_object_mut() {
        if is_reserved(&generated) {
            object.insert("id".to_owned(), json!(format!("{generated}-vscode")));
        }
        if let Some(code) = code {
            let mut by_mode = Map::new();
            by_mode.insert(appearance.name().to_owned(), code);
            object.insert("syntax".to_owned(), Value::Object(by_mode));
        }
    }
    parse_value(&theme)
}
