//! The pages `html_render` showed each thread (`McpProviderSessions`'
//! `htmlRenders`), for an adapter whose agent leaves a tool's result out of
//! what it reports.

use serde_json::{Map, Value};
use sha2::{Digest as _, Sha256};
use talia_model::ThreadId;

use crate::mcp::McpSessions;

/// How many pages of a thread are kept.
const KEPT: usize = 64;
/// What stands before the end of a text that was cut.
const CUT: &str = "[Earlier output truncated]\n\n";
/// How much of a page's end is kept to know a cut one by, in UTF-16 units.
const END: usize = 8_000;

/// A shown page, known again by what `html_render` was given.
#[derive(Debug)]
pub(crate) struct KeptPage {
    path: Option<String>,
    title: Option<String>,
    height: Option<f64>,
    /// In UTF-16 units.
    length: usize,
    hash: [u8; 32],
    end: String,
    reference: Value,
}

fn hash(text: &str) -> [u8; 32] {
    Sha256::digest(text.as_bytes()).into()
}

fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

/// The last [`END`] units, without halving a character.
fn end_of(text: &str) -> &str {
    let mut left = END;
    let start = text.char_indices().rev().find_map(|(at, character)| {
        match left.checked_sub(character.len_utf16()) {
            Some(rest) => {
                left = rest;
                None
            }
            None => Some(at + character.len_utf8()),
        }
    });
    &text[start.unwrap_or(0)..]
}

/// `matchingPageIndex`: the page a call with this input has shown.
fn matching(kept: &[KeptPage], input: &Map<String, Value>) -> Option<usize> {
    let given = |key: &str| input.get(key).filter(|value| !value.is_null());
    let height = match input.get("height") {
        Some(Value::String(text)) => Some(text.trim().parse::<f64>().ok()?),
        other => other.and_then(Value::as_f64),
    };
    let title = input.get("title").and_then(Value::as_str);
    let same_frame = |page: &KeptPage| page.title.as_deref() == title && page.height == height;
    let path = given("path");
    // A call with both is refused, so it showed nothing.
    if path.is_some() && given("html").is_some() {
        return None;
    }
    if let Some(path) = path.and_then(Value::as_str).filter(|path| !path.is_empty()) {
        // An edited file is shown again under the same path, and results come
        // in the order the pages were shown in.
        return kept
            .iter()
            .position(|page| page.path.as_deref() == Some(path) && same_frame(page));
    }
    let html = given("html").and_then(Value::as_str);
    let html = html.filter(|html| !html.is_empty())?;
    let wanted = hash(html);
    let tail = html.strip_prefix(CUT).filter(|tail| !tail.is_empty());
    let matches: Vec<usize> = kept
        .iter()
        .enumerate()
        .filter(|(_, page)| {
            page.path.is_none()
                && same_frame(page)
                && (page.hash == wanted
                    || tail
                        .is_some_and(|tail| units(tail) < page.length && page.end.ends_with(tail)))
        })
        .map(|(index, _)| index)
        .collect();
    match matches[..] {
        [only] => Some(only),
        // Identical pages can stand for each other.
        [first, _, ..] if matches.iter().all(|&index| kept[index].hash == wanted) => Some(first),
        _ => None,
    }
}

impl McpSessions {
    /// Keeps a page `html_render` showed the thread (`recordHtmlRender`):
    /// `input` is what the call was given, `html` the page before anything was
    /// done to it and `reference` what the result says about it.
    pub fn record_page(
        &self,
        thread_id: &ThreadId,
        input: &Map<String, Value>,
        html: &str,
        reference: Value,
    ) {
        let text = |key: &str| input.get(key).and_then(Value::as_str).map(str::to_owned);
        let page = KeptPage {
            path: text("path"),
            title: text("title"),
            height: input.get("height").and_then(Value::as_f64),
            length: units(html),
            hash: hash(html),
            end: end_of(html).to_owned(),
            reference,
        };
        let mut pages = self.pages();
        let kept = pages.entry(thread_id.clone()).or_default();
        kept.push(page);
        let over = kept.len().saturating_sub(KEPT);
        kept.drain(..over);
    }

    /// Takes the reference of a kept page out (`takeHtmlRender`): the one of
    /// the `reported` attachment, or else the one `input` means.
    pub fn take_page(
        &self,
        thread_id: &ThreadId,
        input: &Map<String, Value>,
        reported: Option<&Value>,
    ) -> Option<Value> {
        let mut pages = self.pages();
        let kept = pages.get_mut(thread_id)?;
        let index = match reported {
            Some(reported) => kept
                .iter()
                .position(|page| page.reference["attachmentId"] == reported["attachmentId"]),
            None => matching(kept, input),
        }?;
        let page = kept.remove(index);
        if kept.is_empty() {
            pages.remove(thread_id);
        }
        Some(page.reference)
    }
}
