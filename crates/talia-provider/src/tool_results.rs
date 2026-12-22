//! What the server's own tools answered, kept for an adapter whose agent
//! reports only a summary of it: the pages and tool results of upstream's
//! `McpProviderSessions.ts`. Everything is per thread, and goes with the
//! thread's MCP session.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde_json::{Map, Value};
use sha2::{Digest as _, Sha256};
use talia_model::{ProviderInstanceId, ThreadId};
use talia_prims::js::{trim, utf16_len};

use crate::mcp::McpSessions;

/// `MAX_KEPT_HTML_RENDERS`: other providers may never ask for these.
const MAX_PAGES: usize = 64;
/// `MAX_KEPT_TOOL_RESULTS`
const MAX_RESULTS: usize = 64;
/// `MAX_KEPT_TOOL_RESULT_BYTES`: screenshots make results large.
const MAX_RESULT_UNITS: usize = 32 * 1024 * 1024;
/// Antigravity cuts long HTML arguments to a marked end of at most
/// [`KEPT_END`] units.
const CUT_MARKER: &str = "[Earlier output truncated]\n\n";
const KEPT_END: usize = 8_000;

type Hash = [u8; 32];

#[derive(Debug, Default)]
pub(crate) struct Kept(Mutex<State>);

#[derive(Debug, Default)]
struct State {
    results: HashMap<ThreadId, Vec<Answer>>,
    /// How often the results of a thread were cleared.
    cleared: HashMap<ThreadId, u64>,
    pages: HashMap<ThreadId, Vec<Page>>,
    /// The instances whose adapters can show the images of a result.
    images: HashSet<ProviderInstanceId>,
}

#[derive(Debug)]
struct Answer {
    tool: String,
    input: Hash,
    json: String,
    output: Value,
}

#[derive(Debug)]
struct Page {
    path: Option<String>,
    title: Option<Value>,
    height: Option<Value>,
    units: usize,
    hash: Hash,
    end: String,
    reference: Value,
}

/// A call of one of the server's own tools, as it was answered.
#[derive(Debug)]
pub struct ToolAnswer<'a> {
    pub thread_id: &'a ThreadId,
    /// The credential the call came with: an answer to a session that was
    /// replaced since is not kept.
    pub credential_id: &'a str,
    /// [`McpSessions::tool_result_epoch`] when the call began: an answer that
    /// comes after its turn is not kept.
    pub epoch: u64,
    pub tool: &'a str,
    pub input: &'a Map<String, Value>,
    pub output: Value,
}

/// `stableStringify`: `JSON.stringify` with the keys of each object in order.
fn stable(value: &Value, into: &mut String) {
    match value {
        Value::Array(items) => {
            into.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    into.push(',');
                }
                stable(item, into);
            }
            into.push(']');
        }
        Value::Object(fields) => stable_object(fields, into),
        other => into.push_str(&talia_json::stringify(other)),
    }
}

fn stable_object(fields: &Map<String, Value>, into: &mut String) {
    let mut keys: Vec<&String> = fields.keys().collect();
    keys.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    into.push('{');
    for (index, key) in keys.iter().enumerate() {
        if index > 0 {
            into.push(',');
        }
        into.push_str(&talia_json::stringify(&Value::from(key.as_str())));
        into.push(':');
        stable(&fields[*key], into);
    }
    into.push('}');
}

fn hash(text: &str) -> Hash {
    Sha256::digest(text.as_bytes()).into()
}

fn input_hash(input: &Map<String, Value>) -> Hash {
    let mut text = String::new();
    stable_object(input, &mut text);
    hash(&text)
}

/// The last [`KEPT_END`] units of a page.
fn end_of(html: &str) -> String {
    let mut units = 0;
    let start = html.char_indices().rev().find(|(_, c)| {
        units += c.len_utf16();
        units > KEPT_END
    });
    let start = start.map_or(0, |(at, c)| at + c.len_utf8());
    html[start..].to_owned()
}

/// A height as the tool reads it: some agents report a number as text.
fn height_of(height: Option<&Value>) -> Option<Value> {
    let height = height?;
    let text = height.as_str().filter(|text| !trim(text).is_empty());
    let number = text.and_then(|text| trim(text).parse::<f64>().ok());
    Some(number.map_or_else(|| height.clone(), Value::from))
}

fn same_height(kept: Option<&Value>, asked: Option<&Value>) -> bool {
    match (kept.and_then(Value::as_f64), asked.and_then(Value::as_f64)) {
        (Some(kept), Some(asked)) => kept == asked,
        _ => kept == asked,
    }
}

/// `matchingPageIndex`
fn matching_page(kept: &[Page], input: &Map<String, Value>) -> Option<usize> {
    let title = input.get("title");
    let height = height_of(input.get("height"));
    let same_frame = |page: &Page| {
        page.title.as_ref() == title && same_height(page.height.as_ref(), height.as_ref())
    };
    let given = |key: &str| input.get(key).filter(|value| !value.is_null());
    let (path, html) = (given("path"), given("html"));
    // The tool refuses both, so such a call published nothing.
    if path.is_some() && html.is_some() {
        return None;
    }
    if let Some(path) = path.and_then(Value::as_str).filter(|path| !path.is_empty()) {
        // An edited file is published again under the same path, and calls
        // end in the order they published.
        let mut pages = kept.iter();
        return pages.position(|page| page.path.as_deref() == Some(path) && same_frame(page));
    }
    let html = html
        .and_then(Value::as_str)
        .filter(|html| !html.is_empty())?;
    let whole = hash(html);
    let tail = html
        .strip_prefix(CUT_MARKER)
        .filter(|tail| !tail.is_empty());
    let cut = |page: &Page| {
        tail.is_some_and(|tail| utf16_len(tail) < page.units && page.end.ends_with(tail))
    };
    let matches: Vec<usize> = (0..kept.len())
        .filter(|&at| {
            let page = &kept[at];
            page.path.is_none() && same_frame(page) && (page.hash == whole || cut(page))
        })
        .collect();
    // Identical pages are interchangeable.
    let identical = matches.iter().all(|&at| kept[at].hash == whole);
    match matches.as_slice() {
        [only] => Some(*only),
        [first, ..] if identical => Some(*first),
        _ => None,
    }
}

/// `matchingToolResultIndex`
fn matching_answer(
    kept: &[Answer],
    tool: &str,
    input: &Map<String, Value>,
    reported: Option<&Value>,
) -> Option<usize> {
    let input = input_hash(input);
    let of_call = |answer: &Answer| answer.tool == tool && answer.input == input;
    if let Some(reported) = reported {
        let mut json = String::new();
        stable(reported, &mut json);
        let mut answers = kept.iter();
        return answers.position(|answer| of_call(answer) && answer.json == json);
    }
    let mut matches = (0..kept.len()).filter(|&at| of_call(&kept[at]));
    let first = matches.next()?;
    // Equal answers are interchangeable; calls with the same input and
    // different answers are left alone, so that none gets another's.
    matches
        .all(|at| kept[at].json == kept[first].json)
        .then_some(first)
}

/// `withinLimits`: the oldest go first, and with each every answer to the same
/// input, so that no look by input alone can find a sibling's.
fn keep_within_limits(kept: &mut Vec<Answer>) {
    let mut units: usize = kept.iter().map(|answer| utf16_len(&answer.json)).sum();
    while kept.len() > MAX_RESULTS || units > MAX_RESULT_UNITS {
        let Some(oldest) = kept.first() else { return };
        let (tool, input) = (oldest.tool.clone(), oldest.input);
        kept.retain(|answer| {
            let goes = answer.tool == tool && answer.input == input;
            if goes {
                units -= utf16_len(&answer.json);
            }
            !goes
        });
    }
}

impl Kept {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The thread's MCP session is gone or another.
    pub(crate) fn forget(&self, thread_id: &ThreadId) {
        let mut state = self.state();
        state.pages.remove(thread_id);
        clear_results(&mut state, thread_id);
    }
}

fn clear_results(state: &mut State, thread_id: &ThreadId) {
    state.results.remove(thread_id);
    *state.cleared.entry(thread_id.clone()).or_default() += 1;
}

impl McpSessions {
    /// To be read when a tool call begins, for [`ToolAnswer::epoch`].
    pub fn tool_result_epoch(&self, thread_id: &ThreadId) -> u64 {
        let state = self.kept().state();
        state.cleared.get(thread_id).copied().unwrap_or(0)
    }

    pub fn record_tool_result(&self, answer: ToolAnswer<'_>) {
        let session = self.read(answer.thread_id);
        if session.is_some_and(|session| session.credential_id != answer.credential_id) {
            return;
        }
        let mut json = String::new();
        stable(&answer.output, &mut json);
        let kept = Answer {
            tool: answer.tool.to_owned(),
            input: input_hash(answer.input),
            json,
            output: answer.output,
        };
        let mut state = self.kept().state();
        if state.cleared.get(answer.thread_id).copied().unwrap_or(0) != answer.epoch {
            return;
        }
        let answers = state.results.entry(answer.thread_id.clone()).or_default();
        answers.push(kept);
        keep_within_limits(answers);
    }

    /// The answer to a call of the thread's agent, which only this thread can
    /// ask for. What the agent did report has to equal it; with nothing
    /// reported, the input alone has to leave no doubt.
    pub fn take_tool_result(
        &self,
        thread_id: &ThreadId,
        tool: &str,
        input: &Map<String, Value>,
        reported: Option<&Value>,
    ) -> Option<Value> {
        let mut state = self.kept().state();
        let answers = state.results.get_mut(thread_id)?;
        let at = matching_answer(answers, tool, input, reported)?;
        Some(answers.remove(at).output)
    }

    /// A turn of the thread is over.
    pub fn clear_tool_results(&self, thread_id: &ThreadId) {
        clear_results(&mut self.kept().state(), thread_id);
    }

    /// A page `html_render` stored: `input` is what the call named, `html`
    /// is read for a call that names no `path`.
    pub fn record_html_render(
        &self,
        thread_id: &ThreadId,
        input: &Map<String, Value>,
        reference: Value,
    ) {
        let text = |key: &str| input.get(key).and_then(Value::as_str);
        let html = text("html").unwrap_or_default();
        let page = Page {
            path: text("path").map(str::to_owned),
            title: input.get("title").cloned(),
            height: height_of(input.get("height")),
            units: utf16_len(html),
            hash: hash(html),
            end: end_of(html),
            reference,
        };
        let mut state = self.kept().state();
        let pages = state.pages.entry(thread_id.clone()).or_default();
        pages.push(page);
        let over = pages.len().saturating_sub(MAX_PAGES);
        pages.drain(..over);
    }

    /// The page a call published: by the attachment the agent reported, else
    /// by what it was asked to show.
    pub fn take_html_render(
        &self,
        thread_id: &ThreadId,
        input: &Map<String, Value>,
        reported: Option<&Value>,
    ) -> Option<Value> {
        let mut state = self.kept().state();
        let pages = state.pages.get_mut(thread_id)?;
        let at = match reported {
            Some(reported) => pages
                .iter()
                .position(|page| page.reference["attachmentId"] == reported["attachmentId"])?,
            None => matching_page(pages, input)?,
        };
        Some(pages.remove(at).reference)
    }

    /// The adapter of the instance shows the images of a result it is given.
    pub fn recovers_tool_result_images(&self, instance_id: &ProviderInstanceId) {
        self.kept().state().images.insert(instance_id.clone());
    }

    pub fn are_tool_result_images_recovered(&self, instance_id: &ProviderInstanceId) -> bool {
        self.kept().state().images.contains(instance_id)
    }
}
