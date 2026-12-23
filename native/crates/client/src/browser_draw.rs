//! A drawing on a page of the preview browser, as the web app's annotation of one: what the message
//! says of it (`composerContextRecords.ts`), and the picture of the page with the drawing on it.
//!
//! The web app marks pages only in its desktop app (`previewBridge.pickElement`); here the page is
//! the server's, so what is drawn on is its last picture.

use crate::outside::link::visible;
use serde_json::{Value, json};

pub mod card;
pub mod picked;
pub mod place;
pub mod styles;

use crate::review::one_line;
use crate::send::Picture;

/// The longest words of a chip, in UTF-16 units (`PREVIEW_LABEL_MAX_CHARS`).
const LABEL_MAX: usize = 48;
/// The limits of the contract.
const COMMENT_MAX: usize = 8_000;
const PAGE_MAX: usize = 2_048;
const RECORDS_MAX: usize = 100;
const ELEMENTS_MAX: usize = 50;
pub const CHANGES_MAX: usize = 200;
const SHORT_MAX: usize = 2_048;
/// How much of an earlier font's name a change's line says: what it became must fit behind it.
const FONT_NAME_MAX: usize = 200;
const VALUE_MAX: usize = 8_000;
const TRUNCATED: &str = "\n… truncated …";
/// The web app's colour of a drawing, where its theme names none.
pub const INK: [u8; 3] = [0x25, 0x63, 0xeb];

/// One thing drawn, in the pixels of the picture.
#[derive(Clone, Debug, PartialEq)]
pub enum Mark {
    /// A line drawn by hand.
    Stroke(Vec<(f32, f32)>),
    /// A box around a part, from one corner to the other.
    Region((f32, f32), (f32, f32)),
}

/// What was marked on a page and said of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Annotation {
    /// Letters, digits, `-` and `_` only: it stands in a link.
    pub id: String,
    pub page_url: String,
    pub page_title: Option<String>,
    pub comment: String,
    pub regions: usize,
    pub strokes: usize,
    /// The selected elements, each by its id, as [`picked::element`] made them.
    pub elements: Vec<(String, Value)>,
    /// How many elements are selected, those the record cannot hold among them.
    pub selected: usize,
    pub changes: Vec<picked::StyleChange>,
}

/// `previewAnnotationContextId`.
#[must_use]
pub fn context_id(id: &str) -> String {
    format!("preview-annotation_{id}")
}

/// The name of an annotation's picture, by which a timeline finds it.
#[must_use]
pub fn picture_name(id: &str) -> String {
    format!("preview-annotation-{id}.png")
}

/// Whether a character is drawn with the one before it, as far as a chip's words need.
fn joins(c: char) -> bool {
    matches!(c, '\u{200d}' | '\u{fe00}'..='\u{fe0f}' | '\u{300}'..='\u{36f}' | '\u{1f3fb}'..='\u{1f3ff}')
}

/// `previewAnnotationContextLabel`: what was said, or the page's title.
#[must_use]
pub fn label(comment: &str, page_title: Option<&str>) -> String {
    let comment = comment.split_whitespace().collect::<Vec<_>>().join(" ");
    if comment.is_empty() {
        let title = page_title.map(str::trim).filter(|title| !title.is_empty());
        return title.unwrap_or("Preview annotation").to_owned();
    }
    if comment.encode_utf16().count() <= LABEL_MAX {
        return comment;
    }
    let characters: Vec<char> = comment.chars().collect();
    let (mut units, mut end) = (0, 0);
    while units + characters[end].len_utf16() < LABEL_MAX {
        units += characters[end].len_utf16();
        end += 1;
    }
    while end > 0 && (joins(characters[end]) || characters[end - 1] == '\u{200d}') {
        end -= 1;
    }
    let kept: String = characters[..end].iter().collect();
    format!("{}…", kept.trim_end())
}

fn summary(annotation: &Annotation) -> String {
    let count = |count: usize, noun: &str| {
        (count > 0).then(|| format!("{count} {noun}{}", if count == 1 { "" } else { "s" }))
    };
    let parts = [
        count(annotation.selected, "selected element"),
        count(annotation.regions, "marked region"),
        count(annotation.strokes, "drawing"),
    ];
    parts.into_iter().flatten().collect::<Vec<_>>().join(", ")
}

/// `clampContextText`: at most `max` UTF-16 units, with a mark where it was cut.
fn clamped(text: &str, max: usize) -> String {
    if text.encode_utf16().count() <= max {
        return text.to_owned();
    }
    let room = max - TRUNCATED.encode_utf16().count();
    let mut units = 0;
    let kept: String = (text.chars())
        .take_while(|c| {
            units += c.len_utf16();
            units <= room
        })
        .collect();
    format!("{kept}{TRUNCATED}")
}

/// `truncateString`: at most `max` UTF-16 units, with an ellipsis where it was cut.
fn truncated(text: &str, max: usize) -> String {
    if text.encode_utf16().count() <= max {
        return text.to_owned();
    }
    let mut units = 0;
    let kept: String = (text.chars())
        .take_while(|c| {
            units += c.len_utf16();
            units < max
        })
        .collect();
    format!("{kept}…")
}

/// `previewAnnotationContextRecord`, without its picture, which the server has not stored yet.
#[must_use]
pub fn record(annotation: &Annotation) -> Value {
    // The title is the page's own words, and a chip with no comment is named by it.
    let title = annotation.page_title.as_deref().map(visible);
    let title = title.as_deref();
    let label = label(&annotation.comment, title);
    let changes: Vec<&picked::StyleChange> = annotation.changes.iter().take(CHANGES_MAX).collect();
    let said = |change: &&picked::StyleChange| {
        let before = Some(change.previous.as_str()).filter(|one| !one.is_empty());
        // A font's name is the page's own words: quoted, they stay a value.
        let before = match before {
            Some(words) if change.property == "font-family" => {
                Value::from(truncated(&picked::one_row(words), FONT_NAME_MAX)).to_string()
            }
            words => words.unwrap_or("(unset)").to_owned(),
        };
        let line = format!("{}: {before} → {}", change.property, change.value);
        truncated(&line, SHORT_MAX)
    };
    let details = |change: &&picked::StyleChange| {
        json!({
            "targetId": change.target,
            "selector": change.selector.as_deref().map(|one| truncated(one, SHORT_MAX)),
            "property": change.property,
            "previousValue": truncated(&change.previous, VALUE_MAX),
            "value": truncated(&change.value, VALUE_MAX),
        })
    };
    let mut record = json!({
        "version": 1,
        "contextId": context_id(&annotation.id),
        "kind": "preview-annotation",
        "label": one_line(&label, "preview-annotation"),
        "annotationId": annotation.id,
        "pageUrl": truncated(&annotation.page_url, PAGE_MAX),
        "pageTitle": title.map(|title| truncated(title, PAGE_MAX)),
        "comment": clamped(annotation.comment.trim(), COMMENT_MAX),
        "targetSummary": summary(annotation),
        "styleChanges": changes.iter().map(said).collect::<Vec<_>>(),
        "styleChangeDetails": changes.iter().map(details).collect::<Vec<_>>(),
    });
    let elements: Vec<&(String, Value)> = annotation.elements.iter().take(ELEMENTS_MAX).collect();
    if !elements.is_empty() {
        record["elements"] = elements.iter().map(|one| one.1.clone()).collect();
        record["elementIds"] = elements.iter().map(|one| one.0.clone()).collect();
    }
    if annotation.regions > 0 {
        record["regionCount"] = annotation.regions.into();
    }
    if annotation.strokes > 0 {
        record["strokeCount"] = annotation.strokes.into();
    }
    // All but the comment comes from the page: nobody sees there what shows as nothing.
    let comment = record["comment"].take();
    unseen(&mut record);
    record["comment"] = comment;
    record
}

/// Takes the letters that show as nothing out of every string of `value`.
fn unseen(value: &mut Value) {
    match value {
        Value::String(text) => *text = visible(text),
        Value::Array(all) => all.iter_mut().for_each(unseen),
        Value::Object(all) => all.values_mut().for_each(unseen),
        _ => {}
    }
}

fn href(record: &Value) -> Option<String> {
    let kind = record["kind"].as_str()?;
    let id = record["contextId"].as_str()?;
    Some(format!("t3-context://v1/{kind}/{id}"))
}

/// The link that stands for it in the words of a message.
#[must_use]
pub fn link(record: &Value) -> String {
    let label = record["label"].as_str().unwrap_or_default();
    format!("[{label}]({})", href(record).unwrap_or_default())
}

/// Once the server has the pictures: each drawing's record names its own, and a record of the
/// picture goes with it (`buildMessageContext`, `attachmentContextRecord`).
pub fn bind_pictures(context: &mut Value, pictures: &[Picture], stored: &Value) {
    let Some(records) = context["records"].as_array_mut() else {
        return;
    };
    let mut images = Vec::new();
    for record in records.iter_mut() {
        if record["kind"] != "preview-annotation" {
            continue;
        }
        let Some(id) = record["annotationId"].as_str().map(str::to_owned) else {
            continue;
        };
        let name = picture_name(&id);
        let Some(at) = pictures.iter().position(|picture| picture.name == name) else {
            continue;
        };
        let Some(attachment) = stored[at]["id"].as_str() else {
            continue;
        };
        let image = format!("image_{id}");
        record["screenshotContextId"] = image.clone().into();
        images.push(json!({
            "version": 1,
            "contextId": image,
            "label": name,
            "attachmentId": attachment,
            "name": name,
            "mimeType": pictures[at].mime,
            "sizeBytes": pictures[at].bytes.len(),
            "kind": "image",
        }));
    }
    let room = RECORDS_MAX.saturating_sub(records.len());
    records.extend(images.into_iter().take(room));
}

/// Puts the ink of a round dot of `radius` on the pixels around a point.
fn dot(rgba: &mut [u8], (width, height): (u32, u32), (x, y): (f32, f32), radius: f32) {
    let reach = |centre: f32, most: u32| {
        let from = (centre - radius - 1.0).floor().max(0.0) as u32;
        let to = ((centre + radius + 2.0).ceil().max(0.0) as u32).min(most);
        from..to
    };
    for row in reach(y, height) {
        for column in reach(x, width) {
            let away = (column as f32 + 0.5 - x).hypot(row as f32 + 0.5 - y);
            let cover = (radius - away + 0.5).clamp(0.0, 1.0);
            if cover <= 0.0 {
                continue;
            }
            let at = (row as usize * width as usize + column as usize) * 4;
            let Some(pixel) = rgba.get_mut(at..at + 3) else {
                continue;
            };
            for (channel, ink) in pixel.iter_mut().zip(INK) {
                let mixed = f32::from(*channel) * (1.0 - cover) + f32::from(ink) * cover;
                // A colour that an earlier dot covered wholly stays.
                *channel = mixed.round() as u8;
            }
        }
    }
}

fn segment(rgba: &mut [u8], size: (u32, u32), from: (f32, f32), to: (f32, f32), radius: f32) {
    let length = (to.0 - from.0).hypot(to.1 - from.1);
    let steps = (length / (radius / 2.0).max(0.5)).ceil().max(1.0) as u32;
    for step in 0..=steps {
        let along = step as f32 / steps as f32;
        let at = (
            from.0 + (to.0 - from.0) * along,
            from.1 + (to.1 - from.1) * along,
        );
        dot(rgba, size, at, radius);
    }
}

/// The straight parts a mark is made of.
#[must_use]
pub fn lines(mark: &Mark) -> Vec<((f32, f32), (f32, f32))> {
    match mark {
        Mark::Stroke(points) => match points.as_slice() {
            [only] => vec![(*only, *only)],
            points => points.windows(2).map(|two| (two[0], two[1])).collect(),
        },
        &Mark::Region(a, b) => vec![
            (a, (b.0, a.1)),
            ((b.0, a.1), b),
            (b, (a.0, b.1)),
            ((a.0, b.1), a),
        ],
    }
}

/// How much ink the inside of a marked box has, as upstream fills it.
const FILL: f32 = 0.06;

/// Lays a little ink on all of a box.
fn tint(rgba: &mut [u8], (width, height): (u32, u32), a: (f32, f32), b: (f32, f32)) {
    let held = |at: f32, most: u32| (at.round().max(0.0) as u32).min(most);
    for row in held(a.1.min(b.1), height)..held(a.1.max(b.1), height) {
        for column in held(a.0.min(b.0), width)..held(a.0.max(b.0), width) {
            let at = (row as usize * width as usize + column as usize) * 4;
            let Some(pixel) = rgba.get_mut(at..at + 3) else {
                continue;
            };
            for (channel, ink) in pixel.iter_mut().zip(INK) {
                let mixed = f32::from(*channel) * (1.0 - FILL) + f32::from(ink) * FILL;
                *channel = mixed.round() as u8;
            }
        }
    }
}

/// Draws the marks into the picture of the page: a line `width` pixels wide, and a box with an edge
/// half as wide and a little ink inside, as upstream draws them.
pub fn paint(rgba: &mut [u8], size: (u32, u32), marks: &[Mark], width: f32) {
    for mark in marks {
        let edge = match mark {
            &Mark::Region(a, b) => {
                tint(rgba, size, a, b);
                width / 2.0
            }
            Mark::Stroke(_) => width,
        };
        for (from, to) in lines(mark) {
            segment(rgba, size, from, to, edge / 2.0);
        }
    }
}

#[cfg(test)]
mod tests;
