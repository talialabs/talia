//! The pure helpers against what upstream's answer on the same inputs
//! (`tests/upstream/functions.mjs`).

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

use crate::{assets, images, serve, store};

/// A recorded input with a lone surrogate cannot be a Rust string, so it is
/// read as U+FFFD, which `toWellFormed` would make of it too.
fn recorded() -> Value {
    let text = include_str!("../tests/upstream/expected/functions.json");
    serde_json::from_str(&text.replace("\\ud800", "\\ufffd")).expect("the recording parses")
}

fn check(name: &str, apply: impl Fn(&Value) -> Value) {
    let recorded = recorded();
    let cases = recorded[name].as_array().expect("a recorded function");
    assert!(!cases.is_empty());
    for case in cases {
        assert_eq!(
            apply(&case["input"]),
            case["output"],
            "{name}({})",
            case["input"]
        );
    }
}

fn text(value: &Value) -> &str {
    value.as_str().expect("a string input")
}

#[test]
fn file_extension() {
    check("fileExtension", |name| {
        json!(store::file_extension(text(name)))
    });
}

#[test]
fn thread_segment() {
    check("threadSegment", |id| json!(store::thread_segment(text(id))));
}

#[test]
fn attachment_ids() {
    check("idThreadSegment", |id| {
        json!(store::parse_id(text(id)).map(|p| p.segment))
    });
    check("idExtension", |id| {
        json!(store::parse_id(text(id)).and_then(|p| p.extension))
    });
    check("idUuid", |id| {
        json!(store::parse_id(text(id)).map(|p| p.uuid))
    });
}

#[test]
fn content_disposition() {
    check("contentDisposition", |name| {
        json!(assets::content_disposition(name.as_str()))
    });
}

#[test]
fn image_extension() {
    check("imageExtension", |input| {
        json!(store::image_extension(
            text(&input["mimeType"]),
            input["fileName"].as_str()
        ))
    });
}

#[test]
fn data_url() {
    check("dataUrl", |url| {
        images::parse_data_url(text(url)).map_or(
            Value::Null,
            |data| json!({ "mimeType": data.mime_type, "base64": data.base64 }),
        )
    });
}

#[test]
fn image_dimensions() {
    check("imageDimensions", |encoded| {
        let bytes = STANDARD.decode(text(encoded)).expect("base64 input");
        talia_rules::image_dimensions(&bytes).map_or(
            Value::Null,
            |(width, height)| json!({ "width": width, "height": height }),
        )
    });
}

#[test]
fn tool_output_images() {
    check("toolOutputImages", |output| {
        assets::output_images(output)
            .into_iter()
            .map(|(mime_type, data)| match data {
                Some(data) => json!({ "mimeType": mime_type, "data": data }),
                None => json!({ "mimeType": mime_type }),
            })
            .collect()
    });
}

#[test]
fn page_scripts() {
    check("pageScripts", |name| {
        json!(if name == "scroll" {
            serve::SCROLL_SCRIPT
        } else {
            serve::ESCAPE_SCRIPT
        })
    });
}
