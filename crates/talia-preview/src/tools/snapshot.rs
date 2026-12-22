//! How a snapshot reaches the agent (`previewSnapshot` of `McpHttpServer.ts`):
//! its text cut to what a model should read, the picture only when asked for,
//! and the file it can be saved to.

use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Map, Value, json};
use talia_mcp::{ToolError, ToolOutput};
use talia_prims::js;
use url::Url;

const MAX_TEXT_BYTES: usize = 20_000;
const MAX_VISIBLE_TEXT: usize = 8_000;
const MAX_TREE: usize = 20_000;
/// The page's text and its tree both shrink to this before either drops below.
const TEXT_FLOOR: usize = 2_000;
const MAX_LOG_ENTRIES: usize = 40;
const MAX_LOG_TEXT: usize = 500;
const MAX_IDENTIFIER: usize = 2_048;
const MAX_SLUG: usize = 40;
const LOGS: [(&str, &str); 3] = [
    ("consoleEntries", "console entries"),
    ("networkEntries", "network entries"),
    ("actionTimeline", "action timeline entries"),
];

/// `text` cut to `most` UTF-16 units and marked as cut, without half a
/// character.
fn cut(text: &str, most: usize) -> String {
    if js::utf16_len(text) <= most {
        return text.to_owned();
    }
    let mut units = 0;
    let kept: String = text
        .chars()
        .take_while(|char| {
            units += char.len_utf16();
            units <= most
        })
        .collect();
    format!("{kept}…")
}

fn word<'a>(value: &'a Value, name: &str) -> &'a str {
    value[name].as_str().unwrap_or_default()
}

fn long(entry: &Value) -> bool {
    let strings = entry.as_object().into_iter().flat_map(Map::values);
    strings
        .filter_map(Value::as_str)
        .any(|text| js::utf16_len(text) > MAX_LOG_TEXT)
}

fn cut_entry(entry: &Value) -> Value {
    let mut entry = entry.clone();
    if let Some(fields) = entry.as_object_mut() {
        for value in fields.values_mut() {
            if let Value::String(text) = value {
                *text = cut(text, MAX_LOG_TEXT);
            }
        }
    }
    entry
}

fn halve(chars: usize) -> usize {
    if chars > TEXT_FLOOR {
        TEXT_FLOOR.max(chars / 2)
    } else {
        chars / 2
    }
}

struct Bounded {
    value: Map<String, Value>,
    text: String,
    omitted: Vec<String>,
}

/// `boundSnapshotMetadata`: the newest log entries, and logs, page text and
/// tree cut until the whole is small enough.
fn bound(metadata: Map<String, Value>) -> Bounded {
    let mut omitted = Vec::new();
    let mut value = metadata;
    let tree = value.shift_remove("accessibilityTree");
    let tree = tree.as_ref().and_then(Value::as_str).unwrap_or_default();
    let visible = value["visibleText"].as_str().unwrap_or_default().to_owned();
    let mut lists: Vec<Vec<Value>> = Vec::new();
    for (key, label) in LOGS {
        let entries = value[key].as_array().cloned().unwrap_or_default();
        let older = entries.len().saturating_sub(MAX_LOG_ENTRIES);
        if older > 0 {
            omitted.push(format!("{older} older {label}"));
        }
        let kept = &entries[older..];
        if kept.iter().any(long) {
            omitted.push(format!("{label} text after {MAX_LOG_TEXT} characters"));
        }
        lists.push(kept.iter().map(cut_entry).collect());
    }
    let whole: Vec<usize> = lists.iter().map(Vec::len).collect();
    let too_long = |name: &str| js::utf16_len(value[name].as_str().unwrap_or_default());
    if too_long("url") > MAX_IDENTIFIER || too_long("title") > MAX_IDENTIFIER {
        omitted.push(format!("url or title after {MAX_IDENTIFIER} characters"));
    }
    for name in ["url", "title"] {
        let shorter = cut(value[name].as_str().unwrap_or_default(), MAX_IDENTIFIER);
        value[name] = shorter.into();
    }
    let mut visible_chars = js::utf16_len(&visible).min(MAX_VISIBLE_TEXT);
    let mut tree_chars = js::utf16_len(tree).min(MAX_TREE);
    // Oldest first: the order in which the logs shed.
    let shed = [2, 1, 0];
    let mut dropped = [0; 3];
    let text = loop {
        value.insert("accessibilityTree".to_owned(), cut(tree, tree_chars).into());
        value["visibleText"] = cut(&visible, visible_chars).into();
        for ((key, _), list) in LOGS.iter().zip(&lists) {
            value[*key] = list.clone().into();
        }
        let text = talia_json::stringify(&Value::Object(value.clone()));
        if text.len() <= MAX_TEXT_BYTES {
            break text;
        }
        if let Some(index) = shed.into_iter().find(|&index| !lists[index].is_empty()) {
            let keep = lists[index].len() / 2;
            let gone = lists[index].len() - keep;
            dropped[index] += gone;
            lists[index].drain(..gone);
        } else if visible_chars > TEXT_FLOOR {
            visible_chars = halve(visible_chars);
        } else if tree_chars > TEXT_FLOOR {
            tree_chars = halve(tree_chars);
        } else if visible_chars > 0 {
            visible_chars = halve(visible_chars);
        } else if tree_chars > 0 {
            tree_chars = halve(tree_chars);
        } else {
            break text;
        }
    };
    if visible_chars < js::utf16_len(&visible) {
        omitted.push(format!(
            "visibleText after {visible_chars} characters (use preview_evaluate for more)"
        ));
    }
    if tree_chars < js::utf16_len(tree) {
        omitted.push(format!("accessibilityTree after {tree_chars} characters"));
    }
    for index in shed {
        if dropped[index] > 0 {
            omitted.push(format!(
                "{} of {} {}",
                dropped[index], whole[index], LOGS[index].0
            ));
        }
    }
    Bounded {
        value,
        text,
        omitted,
    }
}

/// The site's name as a file name has it.
fn slug(url: &str) -> String {
    let host = Url::parse(url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_ascii_lowercase))
        .unwrap_or_default();
    let words: Vec<&str> = host
        .split(|char: char| !(char.is_ascii_lowercase() || char.is_ascii_digit()))
        .filter(|word| !word.is_empty())
        .collect();
    let mut slug = words.join("-");
    slug.truncate(MAX_SLUG);
    let slug = slug.trim_end_matches('-');
    if slug.is_empty() {
        "site".to_owned()
    } else {
        slug.to_owned()
    }
}

fn base36(mut number: u64) -> String {
    let mut digits = Vec::new();
    loop {
        let digit = u32::try_from(number % 36).unwrap_or_default();
        digits.extend(char::from_digit(digit, 36));
        number /= 36;
        if number == 0 {
            break;
        }
    }
    digits.iter().rev().collect()
}

/// Where and under what name a saved picture goes.
pub(super) struct Saving<'a> {
    pub state_dir: &'a Path,
    pub now: u64,
    pub id: String,
}

async fn save(saving: &Saving<'_>, url: &str, png: Vec<u8>) -> Result<PathBuf, ToolError> {
    let folder = saving.state_dir.join("browser-artifacts");
    let unique = saving.id.get(..8).unwrap_or(&saving.id);
    let path = folder.join(format!(
        "browser-screenshot-{}-{}-{unique}.png",
        slug(url),
        base36(saving.now)
    ));
    let written = match tokio::fs::create_dir_all(&folder).await {
        Ok(()) => tokio::fs::write(&path, png).await,
        Err(error) => Err(error),
    };
    match written {
        Ok(()) => Ok(path),
        Err(error) => {
            tracing::warn!(%error, "a preview screenshot could not be saved");
            Err(ToolError::Failure {
                tag: "PreviewScreenshotSaveError".to_owned(),
                text: format!("Could not save preview screenshot to {}.", path.display()),
            })
        }
    }
}

fn pixels(picture: &Value) -> Option<Vec<u8>> {
    STANDARD.decode(picture["data"].as_str()?).ok()
}

/// What the agent gets back of the browser's `snapshot`.
pub(super) async fn answer(
    snapshot: Value,
    include_image: bool,
    keep: bool,
    saving: Saving<'_>,
) -> Result<ToolOutput, ToolError> {
    let Value::Object(mut page) = snapshot else {
        return Ok(snapshot.into());
    };
    let screenshot = page.shift_remove("screenshot").unwrap_or_default();
    let full = page.shift_remove("fullScreenshot");
    page.shift_remove("toolIcon");
    let png = if include_image || keep {
        let Some(png) = pixels(&screenshot) else {
            return Err(ToolError::orchestrator(
                "invalid_request",
                "Preview snapshot did not contain requested PNG pixels.",
            ));
        };
        Some(png)
    } else {
        None
    };
    let url = word(&Value::Object(page.clone()), "url").to_owned();
    let path = match &png {
        Some(png) if keep => {
            let kept = full.as_ref().and_then(pixels);
            let kept = kept.unwrap_or_else(|| png.clone());
            Some(save(&saving, &url, kept).await?)
        }
        _ => None,
    };
    let path = path.map(|path| path.display().to_string());
    if let Some(path) = path.as_ref().filter(|_| !include_image) {
        let saved = json!({ "url": cut(&url, MAX_IDENTIFIER), "screenshotPath": path });
        return Ok(saved.into());
    }
    let tree = page.shift_remove("accessibilityTree").unwrap_or_default();
    page.insert(
        "screenshot".to_owned(),
        json!({
            "mimeType": "image/png",
            "width": screenshot["width"],
            "height": screenshot["height"],
        }),
    );
    if let Some(path) = path {
        page.insert("screenshotPath".to_owned(), path.into());
    }
    page.insert("accessibilityTree".to_owned(), tree);
    let Bounded {
        mut value,
        text,
        omitted,
    } = bound(page);
    let written = |text: String| json!({ "type": "text", "text": text });
    let mut content = vec![
        written(talia_json::stringify(
            &json!({ "url": cut(&url, MAX_IDENTIFIER) }),
        )),
        written(text),
    ];
    if !omitted.is_empty() {
        content.push(written(format!(
            "Snapshot text was bounded. Omitted: {}.",
            omitted.join("; ")
        )));
        value.insert("omitted".to_owned(), omitted.into());
    }
    if let Some(data) = screenshot["data"].as_str().filter(|_| include_image) {
        content.push(json!({ "type": "image", "data": data, "mimeType": "image/png" }));
    }
    Ok(ToolOutput {
        content,
        structured: Some(value.into()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What upstream's own function made of the same pages
    /// (`tests/upstream/snapshot.record.ts`).
    #[test]
    fn a_large_page_is_cut_as_upstream_cuts_it() {
        let recorded: Value =
            serde_json::from_str(include_str!("../../tests/fixtures/snapshot.json"))
                .unwrap_or_default();
        let cases = recorded["bounds"].as_array().cloned().unwrap_or_default();
        assert!(!cases.is_empty());
        for case in cases {
            let size = |name: &str| {
                usize::try_from(case["shape"][name].as_u64().unwrap_or_default())
                    .unwrap_or_default()
            };
            let entry =
                json!({ "level": "log", "text": "x".repeat(size("length")), "timestamp": "t" });
            let page = json!({
                "url": "http://localhost/",
                "title": "é".repeat(size("title")),
                "loading": false,
                "visibleText": "😀".repeat(size("visible") / 2),
                "consoleEntries": vec![entry.clone(); size("logs")],
                "networkEntries": vec![entry; size("logs")],
                "actionTimeline": [],
                "screenshot": { "mimeType": "image/png", "width": 1, "height": 1 },
                "accessibilityTree": "a".repeat(size("tree")),
            });
            let bounded = bound(page.as_object().cloned().unwrap_or_default());
            let length =
                |name: &str| js::utf16_len(bounded.value[name].as_str().unwrap_or_default());
            let got = json!({
                "shape": case["shape"],
                "omitted": bounded.omitted,
                "bytes": bounded.text.len(),
                "keys": bounded.value.keys().collect::<Vec<_>>(),
                "visible": length("visibleText"),
                "tree": length("accessibilityTree"),
                "logs": [
                    bounded.value["consoleEntries"].as_array().map(Vec::len),
                    bounded.value["networkEntries"].as_array().map(Vec::len),
                ],
            });
            assert_eq!(got, case);
        }
    }

    #[test]
    fn a_saved_picture_is_named_after_its_site() {
        assert_eq!(
            slug("http://My.Example--site.test:3/x"),
            "my-example-site-test"
        );
        assert_eq!(slug("about:blank"), "site");
        assert_eq!(base36(36 * 36 + 35), "10z");
    }
}
