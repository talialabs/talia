//! An element picked on a page: what the page told of it, held to the limits of the record
//! (`normalizeElementContextSelection` in the web app's `elementContext.ts`). The page is not
//! trusted: only these fields are taken, each cut.

use serde_json::{Value, json};

use super::truncated;

const URL_MOST: usize = 2_048;
const TAG_MOST: usize = 256;
const SHORT_MOST: usize = 1_000;
const TEXT_MOST: usize = 4_000;

/// The record's element; none where the page named no address or tag.
#[must_use]
pub fn element(raw: &Value) -> Option<Value> {
    let words = |name: &str| raw[name].as_str().unwrap_or_default();
    let url = without_asset_token(words("pageUrl").trim());
    let tag = words("tagName").trim().to_lowercase();
    if url.is_empty() || tag.is_empty() {
        return None;
    }
    let short = |text: &str| {
        let text = text.trim();
        (!text.is_empty()).then(|| truncated(text, SHORT_MOST))
    };
    let lines = |name: &str| {
        let text = without_asset_token(&words(name).replace("\r\n", "\n"));
        truncated(text.trim_matches('\n'), TEXT_MOST)
    };
    let title = raw["pageTitle"].as_str().map(str::trim);
    Some(json!({
        "pageUrl": truncated(&url, URL_MOST),
        "pageTitle": title.map(|title| truncated(title, URL_MOST)),
        "tagName": truncated(&tag, TAG_MOST),
        "selector": short(&without_asset_token(words("selector"))),
        "htmlPreview": lines("htmlPreview"),
        "componentName": null,
        "source": null,
        "styles": lines("styles"),
    }))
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
/// (`withoutPreviewAssetToken`), so that no address that opens a file is kept in the thread.
fn without_asset_token(text: &str) -> String {
    let mut text = text.to_owned();
    for (slash, dot) in [("/", "."), ("%2F", "."), ("\\/", "\\.")] {
        let start = format!("{slash}api{slash}assets{slash}");
        let mut from = 0;
        while let Some(found) = text[from..].find(&start) {
            let token = from + found + start.len();
            match token_length(&text[token..], dot) {
                // With the separator that stood before it.
                Some(length) => text.replace_range(token - slash.len()..token + length, ""),
                None => {}
            }
            from = token - slash.len();
        }
    }
    text
}

/// The length of a token at the start of `text`: a payload, a dot and 43 characters of its seal.
fn token_length(text: &str, dot: &str) -> Option<usize> {
    let of_token = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    let run = |text: &str| text.find(|c| !of_token(c)).unwrap_or(text.len());
    let payload = run(text);
    let sealed = text[payload..].strip_prefix(dot)?;
    (payload > 0 && run(sealed) == 43).then_some(payload + dot.len() + 43)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_page_tells_is_cut_and_loses_the_tokens_of_files() {
        let token = format!("abc.{}", "s".repeat(43));
        let raw = json!({
            "pageUrl": format!("http://here/api/assets/{token}/page.html"),
            "pageTitle": "  A page  ",
            "tagName": "BUTTON",
            "selector": "#go",
            "htmlPreview": "<button>".to_owned() + &"x".repeat(5_000),
            "styles": format!("background: url(/api/assets/{token}/a.png);"),
            "cookie": "not taken",
            "rect": {"x": 10, "y": 20, "width": 30, "height": 40},
            "view": [100, 200],
        });
        let element = element(&raw).unwrap();
        assert_eq!(element["pageUrl"], "http://here/api/assets/page.html");
        assert_eq!(element["styles"], "background: url(/api/assets/a.png);");
        assert_eq!(element["tagName"], "button");
        assert_eq!(element["pageTitle"], "A page");
        assert_eq!(
            element["htmlPreview"].as_str().unwrap().chars().count(),
            4_000
        );
        assert_eq!(element.get("cookie"), None);
        assert_eq!(place(&raw, (200, 400)), Some(((20.0, 40.0), (80.0, 120.0))));
        assert_eq!(place(&json!({}), (200, 400)), None);
    }

    #[test]
    fn an_address_without_a_token_stays() {
        let plain = "http://here/api/assets/logo.png";
        assert_eq!(without_asset_token(plain), plain);
    }
}
