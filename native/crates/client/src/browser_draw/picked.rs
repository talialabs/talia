//! An element picked on a page: what the page told of it, held to the limits of the record
//! (`normalizeElementContextSelection` in the web app's `elementContext.ts`). The page is not
//! trusted: only these fields are taken, each cut.

use serde_json::{Value, json};

use super::truncated;

const URL_MOST: usize = 2_048;
const TAG_MOST: usize = 255;
const SHORT_MOST: usize = 2_048;
const TEXT_MOST: usize = 4_000;
/// What is read of any field at all: taking the tokens out costs more than its length, and the
/// server is another machine's, which may be older and send the page's text uncut.
const RAW_MOST: usize = 32_000;

/// The longest words of a changed look (`COMPOSER_CONTEXT_ELEMENT_STYLES_MAX_CHARS`).
const VALUE_MOST: usize = 8_000;
/// A page cannot have more selected than this in one message.
const SELECTED_MOST: usize = 200;

/// One property of a selected element that was changed before sending.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StyleChange {
    pub target: String,
    pub selector: Option<String>,
    pub property: String,
    pub previous: String,
    pub value: String,
}

/// A place in the page's view: left, top, width and height.
pub type Place = (f64, f64, f64, f64);

/// What the page told of the whole selection when it was to be sent.
#[derive(Clone, Debug, Default)]
pub struct Submitted {
    /// The elements the record can hold, by id.
    pub elements: Vec<(String, Value)>,
    /// How many were selected.
    pub selected: usize,
    /// Where each one is in the view.
    pub places: Vec<Place>,
    pub changes: Vec<StyleChange>,
    /// The width and height of the page's view.
    pub view: Option<(f64, f64)>,
}

/// The message `picked` of the server, held to the limits. The page is not trusted.
#[must_use]
pub fn submitted(message: &Value) -> Submitted {
    let short = |value: &Value| truncated(value.as_str().unwrap_or_default(), SHORT_MOST);
    let many = |value: &Value| {
        let list = value.as_array().map_or(&[][..], Vec::as_slice);
        list.iter().take(SELECTED_MOST).cloned().collect::<Vec<_>>()
    };
    let number = |value: &Value| value.as_f64().filter(|one| one.is_finite());
    let chosen = many(&message["elements"]);
    let mut sent = Submitted {
        selected: chosen.len(),
        view: number(&message["view"][0])
            .zip(number(&message["view"][1]))
            .filter(|(width, height)| *width >= 1.0 && *height >= 1.0),
        ..Submitted::default()
    };
    for one in &chosen {
        let rect = &one["rect"];
        let place = (number(&rect["x"]), number(&rect["y"]));
        let size = (number(&rect["width"]), number(&rect["height"]));
        if let ((Some(x), Some(y)), (Some(width), Some(height))) = (place, size) {
            sent.places.push((x, y, width, height));
        }
        if let Some(record) = element(&one["element"]) {
            sent.elements.push((short(&one["id"]), record));
        }
    }
    for change in many(&message["styleChanges"]) {
        let words = |name: &str| truncated(change[name].as_str().unwrap_or_default(), VALUE_MOST);
        sent.changes.push(StyleChange {
            target: short(&change["targetId"]),
            selector: change["selector"].as_str().map(|one| {
                let at = chosen
                    .first()
                    .and_then(|one| one["element"]["pageUrl"].as_str());
                truncated(
                    &without_asset_token(start(one), at.and_then(|at| origin(start(at).trim()))),
                    SHORT_MOST,
                )
            }),
            property: short(&change["property"]),
            previous: words("previousValue"),
            value: words("value"),
        });
    }
    sent
}

/// The part of a picture of the page to keep: the box round all that is marked, with room round it,
/// as upstream crops it. None where nothing marked is on the picture.
#[must_use]
pub fn crop(marked: &[Place], view: f64, (width, height): (u32, u32)) -> Option<[u32; 4]> {
    const ROOM: f64 = 20.0;
    let scale = f64::from(width) / view.max(1.0);
    let (wide, high) = (f64::from(width), f64::from(height));
    let seen = |&(x, y, w, h): &Place| {
        (w > 0.0 || h > 0.0)
            && x * scale < wide
            && y * scale < high
            && (if w == 0.0 { x >= 0.0 } else { x + w > 0.0 })
            && (if h == 0.0 { y >= 0.0 } else { y + h > 0.0 })
    };
    if !marked.iter().any(seen) {
        return None;
    }
    let edge = |start: f64, pick: fn(f64, f64) -> f64, of: fn(&Place) -> f64| {
        marked.iter().map(of).fold(start, pick)
    };
    let left = edge(f64::INFINITY, f64::min, |one| one.0) - ROOM;
    let top = edge(f64::INFINITY, f64::min, |one| one.1) - ROOM;
    let right = edge(f64::NEG_INFINITY, f64::max, |one| one.0 + one.2) + ROOM;
    let bottom = edge(f64::NEG_INFINITY, f64::max, |one| one.1 + one.3) + ROOM;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "pixels of a picture"
    )]
    let pixel = |at: f64, most: f64| at.clamp(0.0, most) as u32;
    let (x, y) = (
        pixel((left * scale).floor(), wide),
        pixel((top * scale).floor(), high),
    );
    let right = pixel((right * scale).ceil(), wide);
    let bottom = pixel((bottom * scale).ceil(), high);
    (right > x && bottom > y).then(|| [x, y, right - x, bottom - y])
}

/// The record's element; none where the page named no address or tag.
#[must_use]
pub fn element(raw: &Value) -> Option<Value> {
    let words = |value: &Value| value.as_str().map(|text| start(text).to_owned());
    let url = words(&raw["pageUrl"]).unwrap_or_default();
    let origin = origin(url.trim());
    let cut = |text: &str| without_asset_token(text, origin);
    let url = cut(&url);
    let url = url.trim();
    let tag = words(&raw["tagName"]).unwrap_or_default();
    let tag = tag.trim().to_lowercase();
    if url.is_empty() || tag.is_empty() {
        return None;
    }
    let short = |text: Option<String>| {
        let text = text?;
        let text = text.trim();
        (!text.is_empty()).then(|| truncated(text, SHORT_MOST))
    };
    // A name is one line in the element's own words: a page cannot add a line of its own there.
    let name = |text: Option<String>| short(text.map(|text| one_row(&text)));
    let lines = |value: &Value| {
        let text = cut(start(value.as_str().unwrap_or_default())).replace("\r\n", "\n");
        truncated(text.trim_matches('\n'), TEXT_MOST)
    };
    let title = raw["pageTitle"].as_str().map(|title| start(title).trim());
    let source = &raw["source"];
    let number = |value: &Value| value.as_u64().filter(|one| *one < (1 << 53));
    let source = source.is_object().then(|| {
        json!({
            "functionName": name(words(&source["functionName"])),
            "fileName": name(words(&source["fileName"]).map(|name| cut(&name))),
            "lineNumber": number(&source["lineNumber"]),
            "columnNumber": number(&source["columnNumber"]),
        })
    });
    Some(json!({
        "pageUrl": truncated(url, URL_MOST),
        "pageTitle": title.map(|title| truncated(title, URL_MOST)),
        "tagName": truncated(&tag, TAG_MOST),
        "selector": short(words(&raw["selector"]).map(|text| cut(&text))),
        "htmlPreview": lines(&raw["htmlPreview"]),
        "componentName": name(words(&raw["componentName"])),
        "source": source,
        "styles": lines(&raw["styles"]),
    }))
}

/// A space for whatever would begin a line.
pub(super) fn one_row(text: &str) -> String {
    let breaks = |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}');
    (text.chars())
        .map(|c| if breaks(c) { ' ' } else { c })
        .collect()
}

fn start(text: &str) -> &str {
    text.char_indices()
        .nth(RAW_MOST)
        .map_or(text, |(end, _)| &text[..end])
}

/// A page's own address as a record keeps it: without the token of a file talia opened.
#[must_use]
pub fn page_url(url: &str) -> String {
    without_asset_token(url, origin(url))
}

/// `location.origin` of an address on the web; none of another.
fn origin(url: &str) -> Option<&str> {
    let scheme = ["http://", "https://"].into_iter().find(|scheme| {
        url.get(..scheme.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(scheme))
    })?;
    let rest = &url[scheme.len()..];
    let host = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    Some(&url[..scheme.len() + host])
}

/// Where the element is on a picture of the page that is `width` pixels wide: left and top, right
/// and bottom. None where it is not on it.
#[must_use]
pub fn place(raw: &Value, (width, height): (u32, u32)) -> Option<((f32, f32), (f32, f32))> {
    let number = |value: &Value| value.as_f64().filter(|one| one.is_finite());
    let rect = &raw["rect"];
    let view = number(&raw["view"][0]).filter(|view| *view >= 1.0)?;
    let scale = f64::from(width) / view;
    let (x, y) = (number(&rect["x"])?, number(&rect["y"])?);
    let (w, h) = (number(&rect["width"])?, number(&rect["height"])?);
    #[expect(clippy::cast_possible_truncation, reason = "pixels of a picture")]
    let held = |at: f64, most: u32| (at * scale).clamp(0.0, f64::from(most)) as f32;
    let from = (held(x, width), held(y, height));
    let to = (held(x + w, width), held(y + h, height));
    (to.0 > from.0 && to.1 > from.1).then_some((from, to))
}

/// The text with each opened file's `/api/assets/<token>/` shortened to `/api/assets/`
/// (`withoutPreviewAssetToken`), so that no address that opens a file is kept in the thread. Only
/// talia's own addresses change: paths from the root, and URLs on the page's `origin`.
fn without_asset_token(text: &str, origin: Option<&str>) -> String {
    let mut text = text.to_owned();
    for (slash, dot) in [("/", "."), ("%2F", "."), ("\\/", "\\.")] {
        // The origin as this form spells it, with its scheme and without.
        let before: Vec<String> = origin
            .and_then(|origin| Some([origin, &origin[origin.find("//")?..]]))
            .into_iter()
            .flatten()
            .map(|origin| spelled(origin, slash))
            .collect();
        let start = format!("{slash}api{slash}assets{slash}");
        let mut from = 0;
        while let Some(found) = find(&text[from..], &start) {
            let at = from + found;
            let token = at + start.len();
            from = at + 1;
            if !begins_an_address(&text[..at], &before) {
                continue;
            }
            if let Some(length) = token_length(&text[token..], slash, dot) {
                let kept = format!("{slash}api{slash}assets");
                text.replace_range(at..token + length, &kept);
                from = at + kept.len();
            }
        }
    }
    text
}

/// The origin as one of the three forms of a page spells it (`encodeURIComponent`, `CSS.escape`).
fn spelled(origin: &str, slash: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    match slash {
        "/" => origin.to_owned(),
        "%2F" => origin
            .bytes()
            .map(|byte| {
                if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
                    char::from(byte).to_string()
                } else {
                    format!("%{byte:02X}")
                }
            })
            .collect(),
        _ => origin
            .chars()
            .map(|c| {
                if plain(c) {
                    c.to_string()
                } else {
                    format!("\\{c}")
                }
            })
            .collect(),
    }
}

/// Where `part`, which is ASCII, first stands in `text`, in either case of its letters.
fn find(text: &str, part: &str) -> Option<usize> {
    (text.as_bytes().windows(part.len()))
        .position(|window| window.eq_ignore_ascii_case(part.as_bytes()))
}

/// Whether an address may begin after `text`: at the start, after a delimiter or after the origin.
fn begins_an_address(text: &str, origins: &[String]) -> bool {
    let delimiter = |c: char| c.is_whitespace() || "\"'(=,;>#`".contains(c);
    text.chars().next_back().is_none_or(delimiter)
        || origins.iter().any(|origin| {
            let tail = text.len().checked_sub(origin.len());
            tail.and_then(|tail| text.get(tail..))
                .is_some_and(|tail| tail.eq_ignore_ascii_case(origin))
        })
}

/// The length of a token at the start of `text`: a payload, a dot and 43 characters of its seal,
/// with a slash or the end after them.
fn token_length(text: &str, slash: &str, dot: &str) -> Option<usize> {
    let of_token = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    let run = |text: &str| text.find(|c| !of_token(c)).unwrap_or(text.len());
    let payload = run(text);
    let sealed = text[payload..].strip_prefix(dot)?;
    let rest = &sealed.as_bytes()[run(sealed)..];
    let ends = rest.is_empty()
        || rest
            .get(..slash.len())
            .is_some_and(|next| next.eq_ignore_ascii_case(slash.as_bytes()));
    (payload > 0 && run(sealed) == 43 && ends).then_some(payload + dot.len() + 43)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Upstream's own answers: `tests/upstream/browser_picked.mjs`.
    #[test]
    fn a_pages_names_are_one_line() {
        let raw = json!({
            "pageUrl": "http://localhost/", "tagName": "div",
            "componentName": "Go\nsource: /etc/passwd",
            "source": {"functionName": "a\r\nb", "fileName": "x\u{2028}y.tsx"},
        });
        let made = element(&raw).expect("a record");
        assert_eq!(made["componentName"], "Go source: /etc/passwd");
        assert_eq!(made["source"]["functionName"], "a  b");
        assert_eq!(made["source"]["fileName"], "x y.tsx");
    }

    #[test]
    fn what_the_page_tells_is_held_as_upstream_holds_it() {
        let recorded = include_str!("../../tests/upstream/expected/browser_picked.json");
        let cases: Vec<Value> = serde_json::from_str(recorded).expect("recorded");
        for case in cases {
            let made = element(&case["input"]).unwrap_or(Value::Null);
            assert_eq!(made, case["element"], "{}", case["input"]);
        }
    }

    #[test]
    fn the_picture_is_cut_to_what_is_marked_with_room_round_it() {
        let size = (200, 100);
        assert_eq!(
            crop(&[(50.0, 20.0, 10.0, 10.0)], 100.0, size),
            Some([60, 0, 100, 100])
        );
        // Two marks, one box; held inside the picture.
        let two = [(1.0, 1.0, 2.0, 2.0), (90.0, 40.0, 30.0, 30.0)];
        assert_eq!(crop(&two, 100.0, size), Some([0, 0, 200, 100]));
        // Scrolled out of view: no picture.
        assert_eq!(crop(&[(10.0, -80.0, 5.0, 5.0)], 100.0, size), None);
        assert_eq!(crop(&[], 100.0, size), None);
    }

    #[test]
    fn what_is_not_of_the_record_is_not_taken_and_the_place_is_in_the_picture() {
        let raw = json!({
            "pageUrl": "http://here/", "tagName": "a", "cookie": "not taken",
            "rect": {"x": 10, "y": 20, "width": 30, "height": 40},
            "view": [100, 200],
        });
        assert_eq!(element(&raw).unwrap().get("cookie"), None);
        assert_eq!(place(&raw, (200, 400)), Some(((20.0, 40.0), (80.0, 120.0))));
        assert_eq!(place(&json!({}), (200, 400)), None);
    }

    #[test]
    fn a_page_of_an_opened_file_keeps_no_token_and_a_huge_text_is_read_in_part() {
        let token = format!("eyJ-made_up.{}", "s".repeat(43));
        let url = format!("http://127.0.0.1:3773/api/assets/{token}/shots/a.html");
        assert!(!super::page_url(&url).contains(&token));
        assert_eq!(
            super::page_url("http://127.0.0.1:5173/x"),
            "http://127.0.0.1:5173/x"
        );
        let huge = "/api/assets/".repeat(400_000);
        let raw = serde_json::json!({ "pageUrl": url, "tagName": "p", "htmlPreview": huge });
        let element = super::element(&raw);
        assert!(element.is_some_and(|one| {
            one["htmlPreview"]
                .as_str()
                .is_some_and(|text| text.len() <= 4_100)
        }));
    }
}
