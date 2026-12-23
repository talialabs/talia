//! PDF pages (`PdfDocumentNavigation.ts`): the headless shell cannot show a
//! PDF, so a document of one of the server's own files is committed as a
//! stand-in at its address. The client shows the file there, and Back and
//! Forward keep working.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use url::Url;

use super::tab::Tab;
use crate::cdp::CdpError;

/// Upstream's `pdfDocument.raw.html`.
const STAND_IN: &str = include_str!("../../data/pdf_document.html");

/// Which responses are held for this. The client's own fetch of the PDF is
/// no document and gets the file.
#[must_use]
pub fn pattern() -> Value {
    json!({ "urlPattern": "*/api/assets/*", "resourceType": "Document", "requestStage": "Response" })
}

/// The file's name, if `url` names a PDF among the server's assets
/// (`isPdfAssetUrl`); none as well where `decodeURIComponent` would throw.
fn pdf_asset(url: &str) -> Option<String> {
    let url = Url::parse(url).ok()?;
    let path = url.path();
    let extension = path.len().checked_sub(4)?;
    let pdf = path.as_bytes()[extension..].eq_ignore_ascii_case(b".pdf");
    if !path.starts_with("/api/assets/") || !pdf {
        return None;
    }
    decode(path.rsplit('/').next()?)
}

fn decode(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.bytes();
    let digit = |rest: &mut std::str::Bytes<'_>| char::from(rest.next()?).to_digit(16);
    while let Some(byte) = rest.next() {
        if byte != b'%' {
            bytes.push(byte);
            continue;
        }
        let value = digit(&mut rest)? * 16 + digit(&mut rest)?;
        bytes.push(u8::try_from(value).ok()?);
    }
    String::from_utf8(bytes).ok()
}

fn content_type(headers: &Value) -> Option<String> {
    let header = headers.as_array()?.iter().find(|header| {
        header["name"]
            .as_str()
            .is_some_and(|name| name.eq_ignore_ascii_case("content-type"))
    })?;
    let value = header["value"].as_str()?;
    let essence = value.split(';').next()?;
    Some(essence.trim().to_ascii_lowercase())
}

/// What a `Fetch.requestPaused` at the response stage is answered with, as
/// the method and its parameters.
#[must_use]
pub fn answer(event: &Value, main_frame: &str) -> (&'static str, Value) {
    let request = &event["requestId"];
    let goes = || ("Fetch.continueRequest", json!({ "requestId": request }));
    let asked = &event["request"];
    if asked["method"] != "GET" || event["frameId"] != main_frame {
        return goes();
    }
    let Some(name) = asked["url"].as_str().and_then(pdf_asset) else {
        return goes();
    };
    let Some(status) = event["responseStatusCode"].as_u64() else {
        return goes();
    };
    if (300..400).contains(&status) {
        return goes();
    }
    let kind = content_type(&event["responseHeaders"]);
    if !(200..300).contains(&status) || kind.as_deref() != Some("application/pdf") {
        // A failed load, not a PDF tab with nothing to show.
        let params = json!({ "requestId": request, "errorReason": "Failed" });
        return ("Fetch.failRequest", params);
    }
    let name = name
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;");
    let params = json!({
        "requestId": request,
        "responseCode": 200,
        "responseHeaders": [
            { "name": "Content-Type", "value": "text/html; charset=utf-8" },
            { "name": "Cache-Control", "value": "no-store" },
            { "name": "Content-Security-Policy", "value": "default-src 'none'; sandbox" },
            { "name": "X-Content-Type-Options", "value": "nosniff" },
        ],
        "body": STANDARD.encode(STAND_IN.replace("__name__", &name)),
    });
    ("Fetch.fulfillRequest", params)
}

impl Tab {
    /// [`pattern`], unless this browser shows PDFs itself.
    pub(super) async fn pdf_pattern(&self) -> Result<Option<Value>, CdpError> {
        let ask = json!({ "expression": "navigator.pdfViewerEnabled", "returnByValue": true });
        let said = self.call("Runtime.evaluate", ask).await?;
        Ok((said["result"]["value"] != true).then(pattern))
    }

    /// Answers a paused response, which only [`pattern`] asks for; false for
    /// a paused request.
    pub(crate) fn response_paused(&self, event: &Value) -> bool {
        let at_response =
            event["responseStatusCode"].is_u64() || event["responseErrorReason"].is_string();
        if at_response {
            let main = self.main_frame().unwrap_or_default();
            let (method, params) = answer(event, &main);
            self.tell(method, params);
        }
        at_response
    }
}
