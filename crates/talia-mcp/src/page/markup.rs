//! Reading a page's markup: viewport heights, where the bootstrap goes and
//! which local images it names. The patterns are upstream's, run by an engine
//! with JavaScript's regular expressions. One thing differs: a lazy "any
//! character" is written `(?:\s|\S)*?`, because the engine looks ahead to the
//! end of the page every time it meets `(?:\s|\S)*?`.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::LazyLock;

use regress::{Match, Regex};
use serde::Deserialize;

use super::PageError;

fn pattern(source: &str, flags: &str) -> Regex {
    Regex::with_flags(source, flags).expect("the pattern is fixed")
}

fn matches<'r, 't>(regex: &'r Regex, text: &'t str) -> impl Iterator<Item = Match> + use<'r, 't> {
    regex.find_iter(text)
}

fn first(regex: &Regex, text: &str, from: usize) -> Option<Match> {
    regex.find_from(text, from).next()
}

/// The first of the groups that matched.
fn group(found: &Match, groups: &[usize]) -> Option<Range<usize>> {
    groups.iter().find_map(|&number| found.group(number))
}

fn found(regex: &Regex, text: &str) -> bool {
    first(regex, text, 0).is_some()
}

/// Spaces in place of a part, byte for byte, so that offsets stay.
fn blank(text: &mut [u8], keep: impl Fn(u8) -> bool) {
    for byte in text {
        if !keep(*byte) {
            *byte = b' ';
        }
    }
}

fn blanked(text: Vec<u8>) -> String {
    String::from_utf8(text).expect("whole characters became spaces")
}

// ---- viewport heights -----------------------------------------------------

const TAG_BODY: &str = r#"(?:=[\t\n\f\r ]*(?:"[^"]*(?:"|$)|'[^']*(?:'|$)|[^\s>]*)|[^>])*"#;

/// vb and vmax follow the frame height too; vmin stays, as the width caps it.
const LENGTH: &str = r"[+-]?(?:\d+(?:\.\d+)?|\.\d+)(?:e[+-]?\d+)?[sld]?v(?:h|b|max)(?![\w-])";

/// Comments whole, then scripts, style sheets and tags.
static CSS_SOURCES: LazyLock<Regex> = LazyLock::new(|| {
    let source = [
        r"<!--(?:-?>|(?:\s|\S)*?(?:--!?>|$))|<script(?=[\s/>])(",
        TAG_BODY,
        r")(?:>|$)((?:\s|\S)*?)(?:<\/script\s*>|$)|<style(?=[\s/>])",
        TAG_BODY,
        r"(?:>|$)((?:\s|\S)*?)(?:<\/style\s*>|$)|<[a-z](",
        TAG_BODY,
        ")",
    ]
    .concat();
    pattern(&source, "i")
});

/// A tag's `style` attribute, past the quoted values of the others.
static TAG_STYLE: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r#"\sstyle\s*=\s*(?:"([^"]*)(?:"|$)|'([^']*)(?:'|$)|([^\s>]+))|=\s*(?:"[^"]*(?:"|$)|'[^']*(?:'|$)|[^\s>]*)"#,
        "i",
    )
});

/// A script is not markup, so any style block or attribute it spells out.
static SCRIPT_STYLE: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r#"<!--(?:\s|\S)*?(?:-->|$)|<style(?=[\s/>])[^>]*(?:>|$)((?:\s|\S)*?)(?:<\/style\s*>|$)|\sstyle\s*=\s*(?:"([^"]*)(?:"|$)|'([^']*)(?:'|$)|([^\s>]+))"#,
        "i",
    )
});

static HEIGHT_IN_SCRIPT: LazyLock<Regex> =
    LazyLock::new(|| pattern(&[r"(?<![\w.+/\\-])", LENGTH].concat(), "i"));

/// In CSS, past escapes, `url()` bodies, comments and strings.
static HEIGHT_IN_CSS: LazyLock<Regex> = LazyLock::new(|| {
    let source = [
        r#"\\[\s\S][\w-]*|url\((?!\s*["'])[^)]*\)?|\/\*(?:\s|\S)*?(?:\*\/|$)|"(?:\\(?:\r\n|[\s\S])|[^"\\\r\n\f])*"?|'(?:\\(?:\r\n|[\s\S])|[^'\\\r\n\f])*'?|((?<![\w.+\\-])"#,
        LENGTH,
        ")",
    ]
    .concat();
    pattern(&source, "i")
});

fn in_css(css: &str) -> Option<String> {
    matches(&HEIGHT_IN_CSS, css)
        .find_map(|one| one.group(1))
        .map(|range| css[range].to_owned())
}

/// A `style` attribute is CSS once its character references are decoded.
fn in_style_attributes(tag: &str) -> Option<String> {
    matches(&TAG_STYLE, tag)
        .filter_map(|one| group(&one, &[1, 2, 3]))
        .find_map(|range| in_css(&decode_attribute(&tag[range])))
}

fn in_script(script: &str) -> Option<String> {
    matches(&SCRIPT_STYLE, script)
        .filter_map(|one| group(&one, &[1, 2, 3, 4]))
        .find_map(|range| {
            let css = &script[range];
            first(&HEIGHT_IN_SCRIPT, css, 0).map(|one| css[one.range()].to_owned())
        })
}

/// The frame grows to fit the page, so a page may not size itself by it.
pub(super) fn reject_viewport_height(html: &str) -> Result<(), PageError> {
    for one in matches(&CSS_SOURCES, html) {
        let part = |number: usize| one.group(number).map(|range| &html[range]);
        let height = match (part(2), part(4)) {
            (Some(script), _) => {
                in_style_attributes(part(1).unwrap_or_default()).or_else(|| in_script(script))
            }
            (None, Some(tag)) => in_style_attributes(tag),
            (None, None) => in_css(part(3).unwrap_or_default()),
        };
        if let Some(height) = height {
            return Err(PageError::ViewportHeight(height));
        }
    }
    Ok(())
}

// ---- character references -------------------------------------------------

#[derive(Deserialize)]
struct Entities {
    all: HashMap<String, String>,
    legacy: Vec<String>,
}

static ENTITIES: LazyLock<Entities> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../data/entities.json")).expect("the file is generated")
});

static REFERENCE: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"&(?:([a-z][a-z\d]*)([;=]?)|#(?:(\d+)|x([a-f\d]+));?)", "i"));

/// What the HTML standard reads the numbers 0x80 to 0x9F as.
const WINDOWS_1252: [(u32, u32); 27] = [
    (0x80, 0x20ac),
    (0x82, 0x201a),
    (0x83, 0x0192),
    (0x84, 0x201e),
    (0x85, 0x2026),
    (0x86, 0x2020),
    (0x87, 0x2021),
    (0x88, 0x02c6),
    (0x89, 0x2030),
    (0x8a, 0x0160),
    (0x8b, 0x2039),
    (0x8c, 0x0152),
    (0x8e, 0x017d),
    (0x91, 0x2018),
    (0x92, 0x2019),
    (0x93, 0x201c),
    (0x94, 0x201d),
    (0x95, 0x2022),
    (0x96, 0x2013),
    (0x97, 0x2014),
    (0x98, 0x02dc),
    (0x99, 0x2122),
    (0x9a, 0x0161),
    (0x9b, 0x203a),
    (0x9c, 0x0153),
    (0x9e, 0x017e),
    (0x9f, 0x0178),
];

fn numbered(digits: &str, radix: u32) -> String {
    // Too many digits for the number are far past the last character.
    let code = u32::from_str_radix(digits, radix).unwrap_or(u32::MAX);
    let code = WINDOWS_1252
        .iter()
        .find(|(from, _)| *from == code)
        .map_or(code, |(_, to)| *to);
    match char::from_u32(code) {
        Some(found) if code != 0 => found.to_string(),
        _ => "\u{fffd}".to_owned(),
    }
}

/// `decodeHtmlAttribute` for HTML: old names count without their `;` unless a
/// `=` or a letter follows.
fn decode_attribute(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut taken = 0;
    for one in matches(&REFERENCE, value) {
        let part = |number: usize| one.group(number).map(|range| &value[range]);
        let decoded = if let Some(name) = part(1) {
            let counts = match part(2).unwrap_or_default() {
                ";" => true,
                "" => ENTITIES.legacy.iter().any(|old| old == name),
                _ => false,
            };
            counts.then(|| ENTITIES.all.get(name).cloned()).flatten()
        } else if let Some(decimal) = part(3) {
            Some(numbered(decimal, 10))
        } else {
            part(4).map(|hex| numbered(hex, 16))
        };
        if let Some(decoded) = decoded {
            out.push_str(&value[taken..one.start()]);
            out.push_str(&decoded);
            taken = one.end();
        }
    }
    out.push_str(&value[taken..]);
    out
}

// ---- the bootstrap --------------------------------------------------------

/// What upstream puts in every page: the theme, the base style and the script
/// that talks to the host. Upstream's own, under its licence
/// (`data/LICENSE.upstream`).
const BOOTSTRAP: &str = include_str!("../../data/html_bootstrap.html");

/// Comments and the elements whose content is not markup.
static NOT_MARKUP: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"<!--(?:-?>|(?:\s|\S)*?(?:--!?>|$))|<(script|style|textarea|title|xmp|iframe|noembed|noframes|noscript)\b(?:\s|\S)*?(?:<\/\1\s*>|$)|<plaintext\b[\s\S]*$",
        "i",
    )
});
static TEMPLATE: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r#"<(\/?)template(?:\s(?:[^"'<>]|"[^"]*"|'[^']*')*)?\/?>"#,
        "i",
    )
});
static CHARSET: LazyLock<Regex> = LazyLock::new(|| pattern(r"<meta\s[^<>]*charset", "i"));
static META: LazyLock<Regex> =
    LazyLock::new(|| pattern(r#"<meta(?=[\s/])((?:[^"'<>]|"[^"]*"|'[^']*')*)>"#, "i"));
static META_ATTRIBUTE: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r#"([^\s"'/<=>]+)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+)))?"#,
        "",
    )
});
static HEAD_OPEN: LazyLock<Regex> =
    LazyLock::new(|| pattern(r#"<head(?:\s(?:[^"'<>]|"[^"]*"|'[^']*')*)?>"#, "i"));
static HTML_OPEN: LazyLock<Regex> =
    LazyLock::new(|| pattern(r#"<html(?:\s(?:[^"'<>]|"[^"]*"|'[^']*')*)?>"#, "i"));
static DOCTYPE: LazyLock<Regex> = LazyLock::new(|| pattern(r"^\s*<!doctype[^>]*>", "i"));

/// The page with all that is not markup blanked, at the same offsets.
fn blank_non_markup(html: &str) -> String {
    let mut scan = html.as_bytes().to_vec();
    for one in matches(&NOT_MARKUP, html) {
        blank(&mut scan[one.range()], |_| false);
    }
    let mut scan = blanked(scan).into_bytes();
    let mut templates = Vec::new();
    let (mut depth, mut start) = (0_usize, 0);
    let text = String::from_utf8_lossy(&scan);
    for one in matches(&TEMPLATE, &text) {
        if one.group(1).is_none_or(|slash| slash.is_empty()) {
            if depth == 0 {
                start = one.start();
            }
            depth += 1;
        } else if depth > 0 {
            depth -= 1;
            if depth == 0 {
                templates.push(start..one.end());
            }
        }
    }
    drop(text);
    if depth > 0 {
        templates.push(start..scan.len());
    }
    for range in templates {
        blank(&mut scan[range], |_| false);
    }
    blanked(scan)
}

fn has_viewport_meta(markup: &str) -> bool {
    matches(&META, markup).any(|meta| {
        let attributes = meta.group(1).map_or("", |range| &markup[range]);
        matches(&META_ATTRIBUTE, attributes)
            .find(|one| {
                let name = one.group(1).map(|range| &attributes[range]);
                name.is_some_and(|name| name.eq_ignore_ascii_case("name"))
            })
            .is_some_and(|one| {
                let value = group(&one, &[2, 3, 4]).map(|range| &attributes[range]);
                value.is_some_and(|value| value.eq_ignore_ascii_case("viewport"))
            })
    })
}

/// Where the first `count` UTF-16 code units of the page end: what JavaScript
/// means by a length.
fn units(html: &str, count: usize) -> usize {
    let mut taken = 0;
    for (at, c) in html.char_indices() {
        taken += c.len_utf16();
        if taken > count {
            return at;
        }
    }
    html.len()
}

/// `injectHtmlRenderBootstrap`: into the head, or a head made for it.
pub(super) fn inject_bootstrap(html: &str) -> String {
    let scan = blank_non_markup(html);
    let mut added = String::new();
    // The blanked page has the offsets of the page itself.
    let start = String::from_utf8_lossy(&scan.as_bytes()[..units(html, 4096)]);
    if !found(&CHARSET, &start) {
        added.push_str(r#"<meta charset="utf-8">"#);
    }
    if !has_viewport_meta(&scan) {
        added.push_str(r#"<meta name="viewport" content="width=device-width, initial-scale=1">"#);
    }
    added.push_str(BOOTSTRAP);
    let insert = |at: usize, head: bool| {
        let (open, close) = if head {
            ("<head>", "</head>")
        } else {
            ("", "")
        };
        [&html[..at], open, &added, close, &html[at..]].concat()
    };
    if let Some(head) = first(&HEAD_OPEN, &scan, 0) {
        return insert(head.end(), false);
    }
    if let Some(open) = first(&HTML_OPEN, &scan, 0) {
        return insert(open.end(), true);
    }
    if let Some(doctype) = first(&DOCTYPE, html, 0) {
        return insert(doctype.end(), true);
    }
    ["<!doctype html><head>", &added, "</head>", html].concat()
}

// ---- local images ---------------------------------------------------------

const EXTENSIONS: &str = "png|jpg|jpeg|gif|webp|avif|svg|bmp|ico";
const ABSOLUTE: &str =
    r"(?:file:\/\/(?=\/(?![\\/]))|file:\/\/\/(?=[a-z]:[\\/]))?(?:/(?![\\/])|[a-z]:[\\/])";

static LOCAL_IMAGE: LazyLock<Regex> = LazyLock::new(|| {
    let source = [
        r#"(["'\x60])("#,
        ABSOLUTE,
        r"(?:(?!\1)[^\r\n]){0,2048}?\.(?:",
        EXTENSIONS,
        r"))(?:(?<=\.svg)#(?:(?!\1)[^\r\n]){0,2048})?\1",
        r"|url\(\s*(",
        ABSOLUTE,
        r#"[^\r\n"'\x60()]{0,2048}?\.(?:"#,
        EXTENSIONS,
        r#"))(?:(?<=\.svg)#[^\s"'\x60()]{0,2048})?\s*\)"#,
    ]
    .concat();
    pattern(&source, "i")
});

const TAG_END: &str = r#"(?:[^"'<>]|"[^"]*(?:"|$)|'[^']*(?:'|$))*(?:>|$)"#;

static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    let source = [
        r#"<!--(?:-?>|(?:\s|\S)*?(?:--!?>|$))|<(\/?)(?=([a-z][^\s"'<>/=]*))\2"#,
        TAG_END,
        r"|<[!/?]",
        TAG_END,
    ]
    .concat();
    pattern(&source, "i")
});

static ATTRIBUTE: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r#"([^\s"'<>/=]+)(?:\s*=\s*("[^"]*(?:"|$)|'[^']*(?:'|$)|[^\s>]*))?"#,
        "",
    )
});

const CODE: [&str; 2] = ["script", "style"];
const TEXT: [&str; 7] = [
    "textarea", "title", "xmp", "iframe", "noembed", "noframes", "noscript",
];
const FOREIGN: [&str; 2] = ["svg", "math"];

/// The end tag of an element with raw content, alone or also that of the
/// surrounding SVG or MathML.
static CLOSES: LazyLock<HashMap<(&str, bool), Regex>> = LazyLock::new(|| {
    CODE.iter()
        .chain(&TEXT)
        .flat_map(|&name| [(name, false), (name, true)])
        .map(|(name, or_foreign)| {
            let others = if or_foreign { "|svg|math" } else { "" };
            let source = [r"</(", name, others, r")(?=[\s/>])", TAG_END].concat();
            ((name, or_foreign), pattern(&source, "i"))
        })
        .collect()
});

/// A path in a page: where it is and what it says.
pub(super) struct Reference {
    pub range: Range<usize>,
    pub path: String,
}

/// `isNetworkPath`: opening one on Windows signs in to its host.
pub(super) fn is_network_path(path: &str) -> bool {
    let mut chars = path.chars();
    let slash = |c: Option<char>| matches!(c, Some('/' | '\\'));
    slash(chars.next()) && slash(chars.next())
}

/// Text attributes like `title` are shown, never loaded.
fn blank_text_attributes(tag: &str) -> String {
    let mut result = tag.as_bytes().to_vec();
    for one in matches(&ATTRIBUTE, tag) {
        let (Some(name), Some(value)) = (one.group(1), one.group(2)) else {
            continue;
        };
        let name = tag[name].to_ascii_lowercase();
        if [
            "title",
            "alt",
            "placeholder",
            "aria-label",
            "aria-description",
        ]
        .contains(&name.as_str())
        {
            blank(&mut result[value], |byte| byte == b'\r' || byte == b'\n');
        }
    }
    blanked(result)
}

fn is_self_closing(tag: &str) -> bool {
    // Unquoted values keep a trailing `/`, so the attributes go first.
    let mut rest = String::new();
    let mut taken = 0;
    for one in matches(&ATTRIBUTE, tag) {
        rest.push_str(&tag[taken..one.start()]);
        taken = one.end();
    }
    rest.push_str(&tag[taken..]);
    rest.ends_with("/>")
}

/// The images a page loads from this machine, in the order it names them.
/// Text, comments and text attributes are not image references.
pub(super) fn local_images(html: &str) -> Vec<Reference> {
    let mut images = Vec::new();
    let mut scan = |offset: usize, source: &str, in_tag: bool| {
        for one in matches(&LOCAL_IMAGE, source) {
            let Some(span) = group(&one, &[2, 3]) else {
                continue;
            };
            let range = offset + span.start..offset + span.end;
            let raw = &html[range.clone()];
            let path = if in_tag {
                decode_attribute(raw)
            } else {
                raw.to_owned()
            };
            if path == raw || !is_network_path(&path) {
                images.push(Reference { range, path });
            }
        }
    };
    // Inside SVG or MathML `<x/>` closes itself and `</svg>` ends an unclosed
    // `title`. Scripts and styles still end only at their own close tag.
    let mut foreign = 0_usize;
    let mut at = 0;
    while let Some(token) = first(&TOKEN, html, at) {
        let start = token.start();
        let source = &html[token.range()];
        at = token.end();
        let Some(name) = token.group(2) else {
            continue;
        };
        let name = html[name].to_ascii_lowercase();
        if token.group(1).is_some_and(|slash| !slash.is_empty()) {
            if foreign > 0 && FOREIGN.contains(&name.as_str()) {
                foreign -= 1;
            }
            continue;
        }
        scan(start, &blank_text_attributes(source), true);
        let self_closing = is_self_closing(source);
        if FOREIGN.contains(&name.as_str()) {
            if !self_closing {
                foreign += 1;
            }
            continue;
        }
        if foreign == 0 && name == "plaintext" {
            break;
        }
        let code = CODE.contains(&name.as_str());
        if (!code && !TEXT.contains(&name.as_str())) || (foreign > 0 && self_closing) {
            continue;
        }
        let body = at;
        let Some(close) = CLOSES.get(&(name.as_str(), foreign > 0 && !code)) else {
            continue;
        };
        let end = first(close, html, body);
        let body_end = end.as_ref().map_or(html.len(), Match::start);
        if code {
            scan(body, &html[body..body_end], false);
        }
        // The end of the surrounding SVG is read again, as a tag.
        at = match end {
            Some(end)
                if end
                    .group(1)
                    .is_some_and(|it| html[it].eq_ignore_ascii_case(&name)) =>
            {
                end.end()
            }
            _ => body_end,
        };
    }
    images
}
