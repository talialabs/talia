//! What an agent does to a page and waits for (`preview_act` and
//! `preview_wait_for`: `click`, `type`, `select` and the others of
//! `ServerBrowserPage.ts`).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use regex::Regex;
use serde::Deserialize;
use serde_json::{Value, json};
use talia_prims::timeout;

use super::engine::{Engine, gone};
use super::frames::{Above, Way};
use super::keys;
use super::recording;
use super::snapshot::iso;
use super::tab::Tab;
use crate::cdp::CdpError;
use crate::desktop::Phase;
use crate::tools::broker::HostError;

const DEFAULT_TIMEOUT_MS: u64 = 15_000;
const POLL: Duration = Duration::from_millis(100);
/// How often a call under way looks for a dialog, which would hold it up.
const DIALOG_POLL: Duration = Duration::from_millis(20);
/// Viewers see the agent's pointer move and then click.
const CURSOR_MOVE: Duration = Duration::from_millis(160);
const CURSOR_CLICK_LEAD: Duration = Duration::from_millis(40);
const MAX_TARGET_CHARS: usize = 200;
/// How long counting what a target still matches may take.
const COUNT_LIMIT: Duration = Duration::from_millis(250);
/// How many actions a tab's timeline keeps.
const TIMELINE_LIMIT: usize = 50;

const TEXT_TARGET: &str = include_str!("../../data/text_target.js");
const GUARD_TYPING: &str = include_str!("../../data/guard_typing.js");

const ONE: &str = "function(selector) {
  return this.querySelector(this.parseSelector(selector), this.document, true);
}";
const COUNT: &str = "function(selector) {
  return this.querySelectorAll(this.parseSelector(selector), this.document).length;
}";
// The last argument says the element's frame is visible, which the engine
// does not look into.
const STATES: &str = "async function(node, states) {
  const missing = await this.checkElementStates(node, states, true);
  return missing === undefined ? null : missing.missingState ?? 'attached';
}";
// What is over an element can be a password field with its value, so only
// whether something is leaves the page.
const HIT: &str = "function(node, point) { return this.expectHitTarget(point, node) === 'done'; }";
// Playwright's `fill`: the field has to be there to see, enabled and editable.
const FILL: &str = "async function(node, value) {
  const missing = await this.checkElementStates(node, ['visible', 'enabled', 'editable'], true);
  if (missing === 'error:notconnected') return missing;
  if (missing) return `element is not ${missing.missingState}`;
  return this.fill(node, value);
}";
// What Playwright checks before it gives a file input its files.
const FILE_INPUT: &str = "function(node, multiple, directory) {
  const element = this.retarget(node, 'follow-label');
  const refuse = (message) => { throw this.createStacklessError(message); };
  if (element?.tagName !== 'INPUT') refuse('Node is not an HTMLInputElement');
  if (multiple && !element.multiple && !element.webkitdirectory)
    refuse('Non-multiple file input can only accept single file');
  if (directory && !element.webkitdirectory)
    refuse('File input does not support directories, pass individual files instead');
  if (!directory && element.webkitdirectory)
    refuse('[webkitdirectory] input requires passing a path to a directory');
  return element;
}";
const FRAME_STYLE: &str = "function(node) { return this.describeIFrameStyle(node); }";
// Focusing a frame that has the focus would take it from what is in it.
const FOCUS_FRAME: &str = "function(node) {
  if (node.ownerDocument.activeElement !== node) node.focus();
}";
// Playwright's hit target interceptor: from now on the events of a press or a
// hover in this document are let through only if the first of them is on the
// node, and `stop` says whether it was. Null for something else at the point.
// It stops itself after `left` ms, when the action is over: one set up after the
// action was given up has nobody else to stop it, and `stop` leaves a later one
// alone. What Playwright says about an element in the way can quote a field's
// value, so it stays in the page.
const GUARD_PRESS: &str = "function(node, action, point, left) {
  const held = this.setupHitTargetInterceptor(node, action, point ?? undefined, false);
  if (typeof held === 'string') return null;
  setTimeout(() => held.stop(), left);
  return held;
}";
const STOP_GUARD: &str = "function() { return this.stop() === 'done'; }";
// How much longer than its time an action may take before it is cut off.
const GRACE: Duration = Duration::from_secs(1);
const SELECT_TEXT: &str = "function(node) { return this.selectText(node); }";
const SELECT: &str = "function(node, options) { return this.selectOptions(node, options); }";
const FOCUSED_FRAME: &str = "(() => {
  let element = document.activeElement;
  while (element?.shadowRoot?.activeElement) element = element.shadowRoot.activeElement;
  return ['IFRAME', 'FRAME'].includes(element?.tagName) ? element : null;
})()";

static QUOTED: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r#"\\.|"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|`(?:\\.|[^`\\])*`"#).ok()
});
static ARIA_ENGINE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?:^|>>)\s*\*?aria-ref\s*=").ok());
static ARIA_ONLY: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^\s*aria-ref\s*=\s*(\S+)\s*$").ok());

/// A step into a frame (`frameLocator`), which Playwright's server takes and
/// its page-side engine cannot. Quoted text is passed over.
static ENTER_FRAME: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r#""(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|(?<enter>>>\s*internal:control=enter-frame\s*>>)"#,
    )
    .ok()
});

/// The selectors of the frames on the way, and what is looked up in the last.
fn steps(selector: &str) -> (Vec<&str>, &str) {
    let mut frames = Vec::new();
    let mut start = 0;
    let found = ENTER_FRAME
        .as_ref()
        .map(|enter| enter.captures_iter(selector));
    for step in found
        .into_iter()
        .flatten()
        .filter_map(|found| found.name("enter"))
    {
        frames.push(selector[start..step.start()].trim());
        start = step.end();
    }
    (frames, selector[start..].trim())
}

static POINTED: AtomicU64 = AtomicU64::new(0);

/// One thing an agent did, as a snapshot lists it.
#[derive(Debug)]
struct Action {
    id: String,
    action: &'static str,
    started_at: i64,
    ended_at: Option<i64>,
    error: Option<String>,
}

/// The newest actions of a tab.
#[derive(Debug, Default)]
pub(crate) struct Actions(VecDeque<Action>);

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct Input {
    locator: Option<String>,
    selector: Option<String>,
    x: Option<f64>,
    y: Option<f64>,
    button: Option<String>,
    click_count: Option<u32>,
    text: Option<String>,
    clear: Option<bool>,
    values: Vec<String>,
    source: Option<String>,
    target: Option<String>,
    paths: Vec<String>,
    key: Option<String>,
    modifiers: Vec<String>,
    delta_x: Option<f64>,
    delta_y: Option<f64>,
    url_includes: Option<String>,
    pub(crate) timeout_ms: Option<u64>,
}

impl Input {
    fn limit(&self) -> u64 {
        self.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS)
    }
}

/// The element a ref or a selector names.
struct Target {
    frame: String,
    /// As Playwright's engine takes it.
    selector: String,
    /// As the agent wrote it.
    asked: String,
}

/// Calls that end what an action began, made even when it is given up.
struct Undo<'a> {
    tab: &'a Tab,
    calls: Vec<(&'static str, Value)>,
}

impl Drop for Undo<'_> {
    fn drop(&mut self) {
        let connection = &self.tab.browser.connection;
        for (method, params) in self.calls.drain(..).rev() {
            // Sent at once; nobody waits for the answers.
            drop(connection.send(&self.tab.session, method, params));
        }
    }
}

/// An element that is there, in the world of its frame.
struct Found {
    engine: Engine,
    frame: String,
    object: String,
}

/// Where to point at an element.
struct Place {
    found: Found,
    /// In the page.
    at: (f64, f64),
    /// In the element's frame; none where that cannot be worked out.
    within: Option<(f64, f64)>,
}

/// What is over an element at its place.
enum Hit {
    Covered,
    Clear,
    /// A frame on the way is turned or scaled: the browser is not asked.
    Unknown,
}

/// The interceptor in the target's document. While it is there it holds back
/// what misses the target, a person's clicks too, so it is stopped when the
/// action ends or is given up. One still on its way to the page then stops
/// itself.
struct Guard<'a> {
    tab: &'a Tab,
    session: Arc<str>,
    interceptor: String,
    stopped: bool,
}

impl Guard<'_> {
    /// Whether the events reached the target. A document that has gone cannot
    /// say, and they did, as Playwright takes it.
    async fn reached(mut self) -> bool {
        let answer = self
            .tab
            .on(&self.session, &self.interceptor, STOP_GUARD)
            .await;
        self.stopped = true;
        answer.map_or(true, |said| said == true)
    }
}

impl Drop for Guard<'_> {
    fn drop(&mut self) {
        let object = json!({ "objectId": self.interceptor });
        if !self.stopped {
            let stop = json!({ "objectId": self.interceptor, "functionDeclaration": STOP_GUARD });
            self.tab
                .tell_in(&self.session, "Runtime.callFunctionOn", stop);
        }
        self.tab
            .tell_in(&self.session, "Runtime.releaseObject", object);
    }
}

/// Why there is no place in the page to point an element out at.
enum Unplaced {
    Unseen,
    Covered,
    /// A frame apart that it is in is scaled or turned.
    Skewed,
}

const SKEWED: &str = "The frame this element is in is scaled or turned, and it runs in a process \
                      of its own, so the preview cannot point into it. Nothing was clicked.";

enum Chosen {
    Selected(Value),
    NotYet(&'static str),
    NotASelect,
}

/// How long an action may take.
#[derive(Clone, Copy)]
struct Deadline {
    end: Duration,
    ms: u64,
}

fn failure(tag: &str, message: impl Into<String>, detail: Option<Value>) -> HostError {
    HostError {
        tag: tag.to_owned(),
        message: message.into(),
        detail,
    }
}

fn not_editable(message: &str) -> HostError {
    failure("PreviewAutomationTargetNotEditableError", message, None)
}

fn too_late(message: String, ms: u64) -> HostError {
    HostError::timed_out(message, ms)
}

/// What `FILE_INPUT` asks of the input for these paths.
async fn input_kind(paths: &[String]) -> Result<[Value; 2], HostError> {
    // The browser would attach an empty file for one that is not there.
    let (mut files, mut directories) = (0, 0);
    for path in paths {
        let Ok(found) = tokio::fs::metadata(path).await else {
            return Err(HostError::execution(format!(
                "ENOENT: no such file or directory, stat '{path}'"
            )));
        };
        if found.is_dir() {
            directories += 1;
        } else {
            files += 1;
        }
    }
    if directories > 1 {
        return Err(HostError::execution(
            "Multiple directories are not supported",
        ));
    }
    if directories > 0 && files > 0 {
        return Err(HostError::execution(
            "File paths must be all files or a single directory",
        ));
    }
    Ok([(files > 1).into(), (directories > 0).into()])
}

/// What the page or its engine threw, as the agent reads it
/// (`toOperationError`).
fn refused(error: CdpError) -> HostError {
    let CdpError::Refused { message, .. } = error else {
        return HostError::execution(error);
    };
    let first = message.lines().next().unwrap_or_default();
    let first = first.strip_prefix("Error: ").unwrap_or(first);
    let lower = first.to_ascii_lowercase();
    let tag = if [
        "while parsing selector",
        "unknown engine",
        "unexpected token",
    ]
    .iter()
    .any(|sign| lower.contains(sign))
    {
        "PreviewAutomationInvalidSelectorError"
    } else if ["not an <input>", "not editable", "not an editable"]
        .iter()
        .any(|sign| lower.contains(sign))
    {
        "PreviewAutomationTargetNotEditableError"
    } else {
        "PreviewAutomationExecutionError"
    };
    failure(tag, first, None)
}

/// What upstream's engine says it saw last of a covered element. What covers
/// it stays in the page: it can be a password field with its value.
fn saw_covered(action: &str) -> &'static str {
    match action {
        "click" => "element is visible, enabled and stable",
        _ => "element is visible and stable",
    }
}

/// A target as a message names it, cut short.
fn named(asked: &str) -> String {
    let quoted = talia_json::stringify(&asked.into());
    if quoted.chars().count() <= MAX_TARGET_CHARS {
        return quoted;
    }
    let cut: String = quoted.chars().take(MAX_TARGET_CHARS).collect();
    format!("{cut}...")
}

impl Tab {
    async fn main_frame_id(&self) -> Result<String, HostError> {
        // Asking a page that is busy would wait for it.
        if let Some(known) = self.main_frame() {
            return Ok(known);
        }
        let tree = self.call("Page.getFrameTree", json!({})).await;
        let tree = tree.map_err(HostError::execution)?;
        Ok(tree["frameTree"]["frame"]["id"]
            .as_str()
            .unwrap_or_default()
            .to_owned())
    }

    async fn target(&self, asked: Option<&str>) -> Result<Option<Target>, HostError> {
        let Some(asked) = asked else { return Ok(None) };
        let bare = QUOTED
            .as_ref()
            .map_or_else(|| asked.into(), |quoted| quoted.replace_all(asked, " "));
        if ARIA_ENGINE
            .as_ref()
            .is_some_and(|aria| aria.is_match(&bare))
        {
            let found = ARIA_ONLY
                .as_ref()
                .and_then(|only| only.captures(asked))
                .and_then(|name| self.element_ref(name.get(1)?.as_str()));
            let Some(found) = found else {
                return Err(failure(
                    "PreviewAutomationInvalidSelectorError",
                    "This element ref is stale or belongs to another tab. Take a fresh snapshot and use its locator.",
                    Some(json!({ "staleRef": true })),
                ));
            };
            return Ok(Some(Target {
                frame: found.frame,
                selector: format!("aria-ref={}", found.native),
                asked: asked.to_owned(),
            }));
        }
        Ok(Some(Target {
            frame: self.main_frame_id().await?,
            selector: asked.to_owned(),
            asked: asked.to_owned(),
        }))
    }

    /// Where the target is looked up: the engine of its frame and the selector
    /// there. None while a frame on the way is not there.
    async fn scope<'a>(
        &self,
        target: &'a Target,
    ) -> Result<Option<(Engine, String, &'a str)>, CdpError> {
        let (frames, selector) = steps(&target.selector);
        let mut within = target.frame.clone();
        let mut engine = self.engine(&within).await?;
        for step in frames {
            let Some(element) = self.hold(&engine, ONE, &[step.into()]).await? else {
                return Ok(None);
            };
            let params = json!({ "objectId": element });
            let node = self
                .call_in(&engine.session, "DOM.describeNode", params)
                .await?;
            let Some(frame) = node["node"]["frameId"].as_str() else {
                return Err(CdpError::Refused {
                    method: "DOM.describeNode".to_owned(),
                    message: format!(
                        "Selector {} resolved to an element, <iframe> was expected",
                        named(step)
                    ),
                });
            };
            engine = self.engine(frame).await?;
            frame.clone_into(&mut within);
        }
        Ok(Some((engine, within, selector)))
    }

    /// How many elements the target matches now.
    async fn matching(&self, target: &Target) -> Result<u64, CdpError> {
        let Some((engine, _, selector)) = self.scope(target).await? else {
            return Ok(0);
        };
        let count = self.ask(&engine, COUNT, &[selector.into()]).await?;
        Ok(count.as_u64().unwrap_or_default())
    }

    /// Why an element could not be acted on in time.
    async fn not_in_time(
        &self,
        action: &str,
        target: &Target,
        reason: &str,
        deadline: Deadline,
    ) -> HostError {
        let saw = if reason.is_empty() {
            String::new()
        } else {
            format!(" Playwright last saw: {reason}.")
        };
        if action != "click" {
            let message = format!("locator.{action}: Timeout {}ms exceeded.{saw}", deadline.ms);
            return too_late(message, deadline.ms);
        }
        let asked = named(&target.asked);
        let count = timeout(&*self.clock, COUNT_LIMIT, self.matching(target)).await;
        let matches = match count.unwrap_or(Err(CdpError::Closed)) {
            Ok(0) => format!(
                "The click may have happened and removed its target or navigated; check the page before retrying. No element matches {asked} after the timeout; take a fresh snapshot and use its locator."
            ),
            Ok(_) => format!(
                "The click may have happened; check the page before retrying. {asked} still matches an element after the timeout."
            ),
            Err(_) => format!(
                "The click may have happened; check the page before retrying. Whether {asked} still matches an element is unknown."
            ),
        };
        let message = format!("{matches}{saw}");
        failure(
            "PreviewAutomationTimeoutError",
            message.clone(),
            Some(json!({ "reason": message })),
        )
    }

    /// The element as it is now: it, once `states` hold, or why not.
    async fn look(
        &self,
        target: &Target,
        states: &[&str],
    ) -> Result<Result<Found, String>, CdpError> {
        let Some((engine, frame, selector)) = self.scope(target).await? else {
            return Ok(Err(String::new()));
        };
        let Some(object) = self.hold(&engine, ONE, &[selector.into()]).await? else {
            return Ok(Err(String::new()));
        };
        let missing = self
            .ask_about(&engine, STATES, &object, &[json!(states)])
            .await?;
        Ok(match missing.as_str() {
            None => Ok(Found {
                engine,
                frame,
                object,
            }),
            Some("attached") => Err(String::new()),
            Some(state) => Err(format!("element is not {state}")),
        })
    }

    /// Waits a moment before another try, or says why there was no time left.
    async fn again(
        &self,
        action: &str,
        target: &Target,
        reason: &str,
        deadline: Deadline,
    ) -> Result<(), HostError> {
        if self.clock.monotonic() >= deadline.end {
            return Err(self.not_in_time(action, target, reason, deadline).await);
        }
        self.clock.sleep(POLL).await;
        Ok(())
    }

    /// The element once it is there and `states` hold. A navigation on the way
    /// means looking again in the new document.
    async fn ready(
        &self,
        action: &str,
        target: &Target,
        states: &[&str],
        deadline: Deadline,
    ) -> Result<Found, HostError> {
        loop {
            let reason = match self.look(target, states).await {
                Ok(Ok(found)) => return Ok(found),
                Ok(Err(reason)) => reason,
                Err(error) if gone(&error) => String::new(),
                Err(error) => return Err(refused(error)),
            };
            self.again(action, target, &reason, deadline).await?;
        }
    }

    /// Where to point at the target: it is scrolled into view, and nothing
    /// else is over it.
    async fn point(
        &self,
        action: &str,
        target: &Target,
        deadline: Deadline,
    ) -> Result<Place, HostError> {
        let states: &[&str] = match action {
            "click" => &["visible", "enabled", "stable"],
            _ => &["visible", "stable"],
        };
        loop {
            let found = self.ready(action, target, states, deadline).await?;
            let reason = match self.covered(&found).await {
                Ok(Ok((at, within))) => return Ok(Place { found, at, within }),
                Ok(Err(Unplaced::Unseen)) => "element is not visible",
                Ok(Err(Unplaced::Covered)) => saw_covered(action),
                // It may be a frame on its way in; else this is the reason,
                // not a click that may have happened.
                Ok(Err(Unplaced::Skewed)) if self.clock.monotonic() >= deadline.end => {
                    return Err(HostError::execution(SKEWED));
                }
                Ok(Err(Unplaced::Skewed)) => {
                    self.clock.sleep(POLL).await;
                    continue;
                }
                Err(error @ CdpError::Closed) => return Err(refused(error)),
                // A frame on the way may be coming or going.
                Err(CdpError::Refused { .. }) if found.frame != self.main_frame_id().await? => "",
                Err(error) if gone(&error) => "",
                Err(error) => return Err(refused(error)),
            };
            self.again(action, target, reason, deadline).await?;
        }
    }

    /// Where the middle of the element is, in the page and in its frame, once
    /// it is in view and nothing is over it, or over a frame it is in.
    async fn covered(
        &self,
        found: &Found,
    ) -> Result<Result<((f64, f64), Option<(f64, f64)>), Unplaced>, CdpError> {
        let session = &found.engine.session;
        let element = json!({ "objectId": found.object });
        let scrolled = self
            .call_in(session, "DOM.scrollIntoViewIfNeeded", element.clone())
            .await;
        if scrolled.is_err() {
            return Ok(Err(Unplaced::Unseen));
        }
        let way = self.way_to(&found.frame).await?;
        if way.skewed {
            return Ok(Err(Unplaced::Skewed));
        }
        let Ok(quads) = self.call_in(session, "DOM.getContentQuads", element).await else {
            return Ok(Err(Unplaced::Unseen));
        };
        let Some(corners) = quads["quads"][0].as_array() else {
            return Ok(Err(Unplaced::Unseen));
        };
        let mean = |first: usize| {
            let sum: f64 = corners
                .iter()
                .skip(first)
                .step_by(2)
                .filter_map(Value::as_f64)
                .sum();
            sum / 4.0
        };
        let at = (mean(0) + way.root.0, mean(1) + way.root.1);
        Ok(match self.hit(&way, found, at).await? {
            Hit::Clear => Ok((at, Some((at.0 - way.at.0, at.1 - way.at.1)))),
            Hit::Unknown => Ok((at, None)),
            Hit::Covered => Err(Unplaced::Covered),
        })
    }

    /// The element above the frame below, in the parent's world.
    async fn owner(&self, above: &Above) -> Result<(Engine, String), CdpError> {
        let session = Arc::clone(&above.parent.session);
        let engine = self.engine_in(&above.parent.id, session).await?;
        let params = json!({ "backendNodeId": above.owner, "executionContextId": engine.context });
        let node = self
            .call_in(&engine.session, "DOM.resolveNode", params)
            .await?;
        let object = node["object"]["objectId"].as_str().unwrap_or_default();
        let object = object.to_owned();
        Ok((engine, object))
    }

    /// Whether a click at the element's place in the page would reach it: in
    /// each frame on the way, nothing is over the next one.
    async fn hit(&self, way: &Way, found: &Found, at: (f64, f64)) -> Result<Hit, CdpError> {
        let mut owners = Vec::new();
        for above in &way.above {
            let (engine, owner) = self.owner(above).await?;
            let style = self.ask_about(&engine, FRAME_STYLE, &owner, &[]).await?;
            // Places in a turned or scaled frame are not ours to work out
            // (upstream then asks only as it clicks).
            if style == "transformed" {
                return Ok(Hit::Unknown);
            }
            owners.push((engine, owner, above.at));
        }
        let element = (found.engine.clone(), found.object.clone(), way.at);
        for (engine, node, from) in owners.into_iter().chain([element]) {
            let point = [json!({ "x": at.0 - from.0, "y": at.1 - from.1 })];
            if self.ask_about(&engine, HIT, &node, &point).await? != true {
                return Ok(Hit::Covered);
            }
        }
        Ok(Hit::Clear)
    }

    /// Guards the next press or hover at `place`; none if something else is
    /// there now, or the element or its document has gone.
    async fn guard(
        &self,
        place: &Place,
        action: &str,
        deadline: Deadline,
    ) -> Result<Option<Guard<'_>>, HostError> {
        let point = place.within.map(|(x, y)| json!({ "x": x, "y": y }));
        let engine = &place.found.engine;
        let left = deadline.end.saturating_sub(self.clock.monotonic()) + GRACE;
        // A page's timer takes no more than this.
        let left = left.as_millis().min(i32::MAX as u128) as u64;
        let arguments = [action.into(), point.into(), left.into()];
        let held = self.hold_about(engine, GUARD_PRESS, &place.found.object, &arguments);
        match held.await {
            Ok(interceptor) => Ok(interceptor.map(|interceptor| Guard {
                tab: self,
                session: Arc::clone(&engine.session),
                interceptor,
                stopped: false,
            })),
            Err(error) if gone(&error) => Ok(None),
            Err(error) => Err(refused(error)),
        }
    }

    /// Gives the frames above the frame the focus, from the top, so that keys
    /// reach what is focused in it (`focusFrameChain`).
    async fn focus_frames(&self, frame: &str) -> Result<(), CdpError> {
        for above in self.way_to(frame).await?.above {
            let (engine, owner) = self.owner(&above).await?;
            self.ask_about(&engine, FOCUS_FRAME, &owner, &[]).await?;
        }
        Ok(())
    }

    /// Runs `work`, but not past a dialog it opened, which holds it up until
    /// somebody answers.
    async fn until_dialog<T>(&self, work: impl Future<Output = T>) -> Option<T> {
        tokio::pin!(work);
        loop {
            tokio::select! {
                biased;
                done = &mut work => return Some(done),
                () = self.clock.sleep(DIALOG_POLL) => {
                    if self.dialog().is_some() {
                        return None;
                    }
                }
            }
        }
    }

    /// Shows those who watch, and a recording, where the agent points.
    async fn show_pointer(&self, (x, y): (f64, f64), click: bool) {
        let (is_recorded, encoder) = {
            let recording = self.recording();
            let encoder = recording.as_ref().and_then(|one| one.encoder());
            (recording.is_some(), encoder.map(str::to_owned))
        };
        let drawn = self.drawn();
        let is_watched = drawn.is_some() || self.viewers().iter().any(|viewer| viewer.watching());
        if !is_recorded && !is_watched {
            return;
        }
        let show = |phase: &str| {
            let sequence = POINTED.fetch_add(1, Ordering::Relaxed) + 1;
            self.broadcast(&json!({
                "type": "pointer", "phase": phase, "x": x, "y": y, "sequence": sequence,
            }));
            let clicked = phase == "click";
            if let Some(drawn) = drawn {
                drawn.pointer(if clicked { Phase::Click } else { Phase::Move }, x, y);
            }
            if let Some(encoder) = &encoder {
                let expression = format!("__t3Recorder.cursor({x}, {y}, {clicked})");
                // The answer says nothing.
                drop(self.browser.connection.send(
                    encoder,
                    "Runtime.evaluate",
                    json!({ "expression": expression }),
                ));
            }
        };
        show("move");
        // A recording acts once its cursor got there, so that the video and
        // the page agree.
        let glide = if is_recorded {
            recording::GLIDE
        } else {
            CURSOR_MOVE
        };
        self.clock.sleep(glide).await;
        if click {
            show("click");
            self.clock.sleep(CURSOR_CLICK_LEAD).await;
        }
    }

    async fn mouse(&self, event: Value) -> Result<(), HostError> {
        self.call("Input.dispatchMouseEvent", event)
            .await
            .map_err(HostError::execution)?;
        Ok(())
    }

    async fn move_to(&self, (x, y): (f64, f64)) -> Result<(), HostError> {
        self.mouse(json!({ "type": "mouseMoved", "x": x, "y": y }))
            .await
    }

    /// Moves the pointer to the target, and again while that changes where the
    /// target is: showing the pointer to watchers takes a while, and a page
    /// can answer a pointer over it.
    async fn move_onto(
        &self,
        action: &str,
        target: &Target,
        mut place: Place,
        deadline: Deadline,
    ) -> Result<Place, HostError> {
        loop {
            self.move_to(place.at).await?;
            let now = self.point(action, target, deadline).await?;
            if now.at == place.at {
                return Ok(now);
            }
            place = now;
            self.again(action, target, "element is not stable", deadline)
                .await?;
        }
    }

    /// Waits for a navigation that was just asked for to get there.
    async fn arrived(&self) -> Result<(), HostError> {
        // The answer comes after the events sent before it, which then are
        // read.
        self.call("Page.enable", json!({}))
            .await
            .map_err(HostError::execution)?;
        self.heard().await;
        self.until_still().await;
        Ok(())
    }

    async fn click(&self, input: &Input, deadline: Deadline) -> Result<(), HostError> {
        let target = self.target(asked(input)).await?;
        let button = input.button.as_deref().unwrap_or("left");
        let count = input.click_count.unwrap_or(1);
        let Some(target) = target else {
            let at = (input.x.unwrap_or_default(), input.y.unwrap_or_default());
            self.show_pointer(at, true).await;
            self.move_to(at).await?;
            self.press_buttons(None, at, button, count, deadline)
                .await?;
            return Ok(());
        };
        let mut place = self.point("click", &target, deadline).await?;
        self.show_pointer(place.at, true).await;
        loop {
            place = self.move_onto("click", &target, place, deadline).await?;
            // The page can move things between the last look and the press.
            if let Some(guard) = self.guard(&place, "mouse", deadline).await? {
                let pressed = Some((&target, guard));
                if self
                    .press_buttons(pressed, place.at, button, count, deadline)
                    .await?
                {
                    return Ok(());
                }
            }
            self.again("click", &target, saw_covered("click"), deadline)
                .await?;
            place = self.point("click", &target, deadline).await?;
        }
    }

    /// Presses and lets go at `(x, y)`, and waits for what that does. False
    /// when the guard of the target held the press back.
    async fn press_buttons(
        &self,
        guarded: Option<(&Target, Guard<'_>)>,
        (x, y): (f64, f64),
        button: &str,
        clicks: u32,
        deadline: Deadline,
    ) -> Result<bool, HostError> {
        let held = match button {
            "right" => 2,
            "middle" => 4,
            _ => 1,
        };
        let mut events = Vec::new();
        for count in 1..=clicks {
            for (kind, buttons) in [("mousePressed", held), ("mouseReleased", 0)] {
                events.push(json!({
                    "type": kind, "x": x, "y": y,
                    "button": button, "buttons": buttons, "clickCount": count,
                }));
            }
        }
        let target = guarded.as_ref().map(|(target, _)| *target);
        // Too late to wait for, so nothing is pressed.
        if self.clock.monotonic() >= deadline.end {
            drop(guarded);
            return Err(self.press_too_late(target, deadline).await);
        }
        self.expect_navigation();
        // All of them are on their way before the first wait, so that no release
        // can follow once the guard is gone, and none waits for a dialog.
        let sent: Vec<_> = events
            .into_iter()
            .map(|event| {
                let connection = &self.browser.connection;
                connection.send(&self.session, "Input.dispatchMouseEvent", event)
            })
            .collect();
        let clicked = async {
            for answer in sent {
                answer.await.map_err(HostError::execution)?;
            }
            if let Some((_, guard)) = guarded {
                if !guard.reached().await {
                    return Ok(false);
                }
                self.arrived().await?;
            }
            Ok(true)
        };
        let left = deadline.end.saturating_sub(self.clock.monotonic());
        match timeout(&*self.clock, left, self.until_dialog(clicked)).await {
            Some(done) => done.unwrap_or(Ok(true)),
            None => Err(self.press_too_late(target, deadline).await),
        }
    }

    /// The failure of a click whose time ran out at the press.
    async fn press_too_late(&self, target: Option<&Target>, deadline: Deadline) -> HostError {
        match target {
            Some(target) => self.not_in_time("click", target, "", deadline).await,
            None => too_late(
                format!("The page did not answer within {}ms.", deadline.ms),
                deadline.ms,
            ),
        }
    }

    async fn hover(&self, input: &Input, deadline: Deadline) -> Result<(), HostError> {
        let Some(target) = self.target(asked(input)).await? else {
            let at = (input.x.unwrap_or_default(), input.y.unwrap_or_default());
            self.show_pointer(at, false).await;
            return self.move_to(at).await;
        };
        let mut place = self.point("hover", &target, deadline).await?;
        self.show_pointer(place.at, false).await;
        loop {
            place = self.move_onto("hover", &target, place, deadline).await?;
            if let Some(guard) = self.guard(&place, "hover", deadline).await? {
                self.move_to(place.at).await?;
                if self.until_dialog(guard.reached()).await.unwrap_or(true) {
                    return Ok(());
                }
            }
            self.again("hover", &target, saw_covered("hover"), deadline)
                .await?;
            place = self.point("hover", &target, deadline).await?;
        }
    }

    /// The frame that has the focus, looking into the frames of frames.
    async fn focused_frame(&self) -> Result<String, HostError> {
        let mut frame = self.main_frame_id().await?;
        loop {
            let engine = self.engine(&frame).await.map_err(refused)?;
            let answer = self
                .call_in(
                    &engine.session,
                    "Runtime.evaluate",
                    json!({ "contextId": engine.context, "expression": FOCUSED_FRAME }),
                )
                .await
                .map_err(refused)?;
            let Some(element) = answer["result"]["objectId"].as_str() else {
                return Ok(frame);
            };
            let node = self
                .call_in(
                    &engine.session,
                    "DOM.describeNode",
                    json!({ "objectId": element }),
                )
                .await
                .map_err(HostError::execution)?;
            match node["node"]["frameId"].as_str() {
                // A frame that does not answer is out of reach.
                Some(child) if child != frame && self.engine(child).await.is_ok() => {
                    frame = child.to_owned();
                }
                _ => return Ok(frame),
            }
        }
    }

    /// The field that typing goes to, focused: the target's, or the focused
    /// one.
    async fn field(
        &self,
        target: Option<&Target>,
        clear: bool,
        deadline: Deadline,
    ) -> Result<(Engine, String), HostError> {
        loop {
            let (engine, params) = match target {
                Some(target) => {
                    let found = self.ready("fill", target, &[], deadline).await?;
                    match self.focus_frames(&found.frame).await {
                        Ok(()) => {}
                        Err(error @ CdpError::Closed) => return Err(refused(error)),
                        // Only frames below the main one are asked, and one
                        // may be coming or going, as when pointing.
                        Err(CdpError::Refused { .. }) => {
                            self.again("fill", target, "", deadline).await?;
                            continue;
                        }
                    }
                    let (engine, object) = (found.engine, found.object);
                    let params = json!({
                        "objectId": object,
                        "functionDeclaration": TEXT_TARGET,
                        "arguments": [{ "value": clear }],
                    });
                    (engine, params)
                }
                None => {
                    let frame = self.focused_frame().await?;
                    let engine = self.engine(&frame).await.map_err(refused)?;
                    let params = json!({
                        "executionContextId": engine.context,
                        "functionDeclaration": TEXT_TARGET,
                        "arguments": [{ "value": false }],
                    });
                    (engine, params)
                }
            };
            let calling = self.call_in(&engine.session, "Runtime.callFunctionOn", params);
            match calling.await {
                Ok(answer) => {
                    return match answer["result"]["objectId"].as_str() {
                        Some(field) => Ok((engine, field.to_owned())),
                        None => Err(not_editable(
                            "The target is not an enabled text field, so no text was typed.",
                        )),
                    };
                }
                Err(error) if gone(&error) => match target {
                    Some(target) => self.again("fill", target, "", deadline).await?,
                    None => return Err(refused(error)),
                },
                Err(error) => return Err(refused(error)),
            }
        }
    }

    /// Playwright's `fill`: puts `value` into the field once it takes one.
    async fn fill(
        &self,
        engine: &Engine,
        field: &str,
        value: &str,
        deadline: Deadline,
    ) -> Result<(), HostError> {
        loop {
            let answer = self
                .ask_about(engine, FILL, field, &[value.into()])
                .await
                .map_err(refused)?;
            let reason = match answer.as_str() {
                Some("done") => return Ok(()),
                // The field is selected and focused; the keys do the rest.
                Some("needsinput") if value.is_empty() => return self.key_press("Delete").await,
                Some("needsinput") => {
                    return self.insert_text(value).await.map_err(HostError::execution);
                }
                Some("error:notconnected") | None => {
                    return Err(HostError::execution("Element is not attached to the DOM"));
                }
                Some(reason) => reason,
            };
            if self.clock.monotonic() >= deadline.end {
                let message = format!(
                    "elementHandle.fill: Timeout {}ms exceeded. Playwright last saw: {reason}.",
                    deadline.ms
                );
                return Err(too_late(message, deadline.ms));
            }
            self.clock.sleep(POLL).await;
        }
    }

    /// What `function`, called on the object of `session`, returns by value.
    async fn on(&self, session: &str, object: &str, function: &str) -> Result<Value, HostError> {
        let mut answer = self
            .call_in(
                session,
                "Runtime.callFunctionOn",
                json!({
                    "objectId": object,
                    "functionDeclaration": function,
                    "returnByValue": true,
                }),
            )
            .await
            .map_err(refused)?;
        Ok(answer["result"]["value"].take())
    }

    async fn type_text(&self, input: &Input, deadline: Deadline) -> Result<(), HostError> {
        let text = input.text.clone().unwrap_or_default();
        let clear = input.clear == Some(true);
        let target = self.target(asked(input)).await?;
        let (engine, field) = self.field(target.as_ref(), clear, deadline).await?;
        if clear && target.is_some() {
            // Pickers and sliders take a value such as 2026-01-31 only whole.
            let whole = self
                .on(
                    &engine.session,
                    &field,
                    "function() { return this.tagName === 'INPUT' && \
                     ['color', 'date', 'datetime-local', 'month', 'range', 'time', 'week']\
                     .includes(this.type); }",
                )
                .await?;
            if whole == true {
                return self.fill(&engine, &field, &text, deadline).await;
            }
        }
        let left = deadline.end.saturating_sub(self.clock.monotonic());
        let guarding = json!({
            "objectId": field,
            "functionDeclaration": GUARD_TYPING,
            "arguments": [{ "value": u64::try_from(left.as_millis()).unwrap_or(deadline.ms).max(1) }],
        });
        let guard = self
            .call_in(&engine.session, "Runtime.callFunctionOn", guarding)
            .await
            .map_err(refused)?;
        let guard = guard["result"]["objectId"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let target = target.is_some();
        let typed = self
            .keys_into(
                &engine,
                &field,
                &guard,
                &text,
                clear.then_some(target),
                deadline,
            )
            .await;
        let stopped = self
            .on(
                &engine.session,
                &guard,
                "function() { return this.stop(); }",
            )
            .await;
        typed?;
        if stopped? == true {
            return Err(HostError::execution(lost_focus(&text, text.len())));
        }
        Ok(())
    }

    async fn keys_into(
        &self,
        engine: &Engine,
        field: &str,
        guard: &str,
        text: &str,
        // Whether to empty the field first, and whether it was named.
        clear: Option<bool>,
        deadline: Deadline,
    ) -> Result<(), HostError> {
        let ready = "function() { return this.ready(); }";
        let require = async |sent| match self.on(&engine.session, guard, ready).await? {
            Value::Bool(true) => Ok(()),
            _ => Err(HostError::execution(lost_focus(text, sent))),
        };
        match clear {
            // A named field is emptied as it is, focused or not.
            Some(true) => self.fill(engine, field, "", deadline).await?,
            Some(false) => {
                require(0).await?;
                // Its keys select nothing on a Mac.
                if cfg!(target_os = "macos") {
                    self.ask_about(engine, SELECT_TEXT, field, &[])
                        .await
                        .map_err(refused)?;
                } else {
                    self.key_press("ControlOrMeta+A").await?;
                    require(0).await?;
                }
                self.key_press("Delete").await?;
            }
            None => {}
        }
        let mut sent = 0;
        let mut rest = text;
        while let Some(first) = rest.chars().next() {
            // Line breaks go in together, as upstream sends them.
            let length = if matches!(first, '\r' | '\n') {
                rest.len() - rest.trim_start_matches(['\r', '\n']).len()
            } else {
                first.len_utf8()
            };
            let (part, after) = rest.split_at(length);
            if self.clock.monotonic() >= deadline.end {
                let progress = progress(text, sent);
                return Err(failure(
                    "PreviewAutomationTimeoutError",
                    progress.clone(),
                    Some(json!({ "timeoutMs": deadline.ms, "reason": progress })),
                ));
            }
            require(sent).await?;
            if matches!(first, '\r' | '\n') || !keys::has(part) {
                self.insert_text(part).await.map_err(HostError::execution)?;
            } else {
                self.key_press(part).await?;
            }
            sent += part.len();
            rest = after;
        }
        Ok(())
    }

    async fn key_press(&self, combination: &str) -> Result<(), HostError> {
        match self.press(combination).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(unknown)) => Err(HostError::execution(format!("Unknown key: \"{unknown}\""))),
            Err(error) => Err(HostError::execution(error)),
        }
    }

    async fn press_key(&self, input: &Input) -> Result<(), HostError> {
        let mut names = input.modifiers.clone();
        names.push(input.key.clone().unwrap_or_default());
        self.key_press(&names.join("+")).await
    }

    async fn scroll(&self, input: &Input, deadline: Deadline) -> Result<(), HostError> {
        let (x, y) = (
            input.delta_x.unwrap_or_default(),
            input.delta_y.unwrap_or_default(),
        );
        match self.target(asked(input)).await? {
            Some(target) => loop {
                let Found { engine, object, .. } =
                    self.ready("evaluate", &target, &[], deadline).await?;
                let by = [x.into(), y.into()];
                let scrolling = self.ask_about(
                    &engine,
                    "function(node, x, y) { node.scrollBy(x, y); }",
                    &object,
                    &by,
                );
                match scrolling.await {
                    Ok(_) => break,
                    Err(error) if gone(&error) => {
                        self.again("evaluate", &target, "", deadline).await?;
                    }
                    Err(error) => return Err(refused(error)),
                }
            },
            None => {
                let expression = format!("scrollBy({x}, {y})");
                self.call("Runtime.evaluate", json!({ "expression": expression }))
                    .await
                    .map_err(refused)?;
            }
        }
        Ok(())
    }

    async fn choose(
        &self,
        engine: &Engine,
        object: &str,
        values: &[String],
    ) -> Result<Chosen, CdpError> {
        let options = self
            .ask_about(
                engine,
                "function(node) { return node.tagName === 'SELECT' \
                 ? Array.from(node.options, ({ value, label }) => ({ value, label })) : null; }",
                object,
                &[],
            )
            .await?;
        let Some(options) = options.as_array() else {
            return Ok(Chosen::NotASelect);
        };
        let wanted: Vec<Value> = values.iter().map(|entry| choice(options, entry)).collect();
        let selected = self
            .ask_about(engine, SELECT, object, &[json!(wanted)])
            .await?;
        Ok(match selected.as_str() {
            None => Chosen::Selected(selected),
            Some("error:optionnotenabled") => {
                Chosen::NotYet("option being selected is not enabled")
            }
            Some(_) => Chosen::NotYet("did not find some options"),
        })
    }

    async fn select(&self, input: &Input, deadline: Deadline) -> Result<Value, HostError> {
        let Some(target) = self.target(asked(input)).await? else {
            return Err(HostError::execution(
                "Provide exactly one of selector or locator.",
            ));
        };
        loop {
            let Found { engine, object, .. } =
                self.ready("selectOption", &target, &[], deadline).await?;
            self.expect_navigation();
            let reason = match self.choose(&engine, &object, &input.values).await {
                Ok(Chosen::Selected(selected)) => {
                    self.arrived().await?;
                    return Ok(json!({ "selected": selected }));
                }
                Ok(Chosen::NotASelect) => {
                    return Err(not_editable(
                        "This element is not a <select>. Click a custom dropdown, then click its option.",
                    ));
                }
                Ok(Chosen::NotYet(reason)) => reason,
                Err(error) if gone(&error) => "",
                Err(error) => return Err(refused(error)),
            };
            self.again("selectOption", &target, reason, deadline)
                .await?;
        }
    }

    async fn upload(&self, input: &Input, deadline: Deadline) -> Result<(), HostError> {
        let relative = input
            .paths
            .iter()
            .find(|path| !std::path::Path::new(path).is_absolute());
        if let Some(path) = relative {
            return Err(HostError::execution(format!(
                "Upload paths must be absolute: {path}"
            )));
        }
        let Some(target) = self.target(asked(input)).await? else {
            return self.upload_to_chooser(&input.paths).await;
        };
        let kind = input_kind(&input.paths).await?;
        loop {
            let Found { engine, object, .. } =
                self.ready("setInputFiles", &target, &[], deadline).await?;
            match self.set_paths(&engine, &object, &kind, &input.paths).await {
                Ok(()) => return Ok(()),
                Err(error) if gone(&error) => {
                    self.again("setInputFiles", &target, "", deadline).await?;
                }
                Err(error) => return Err(refused(error)),
            }
        }
    }

    /// The agent's answer to the open file picker (`uploadFiles`); no paths
    /// cancels it.
    async fn upload_to_chooser(&self, paths: &[String]) -> Result<(), HostError> {
        let Some(open) = self.chooser() else {
            return Err(HostError::execution(
                "No file picker is open. Click the page's upload control first, or pass the file input's locator.",
            ));
        };
        if paths.len() > 1 && !open.multiple {
            return Err(HostError::execution("This file picker accepts one file."));
        }
        if !paths.is_empty() {
            let kind = input_kind(paths).await?;
            self.set_paths(&open.engine, &open.input, &kind, paths)
                .await
                .map_err(refused)?;
        }
        self.close_answered(open.number);
        Ok(())
    }

    /// Gives a file input the server's files, after Playwright's checks of it.
    async fn set_paths(
        &self,
        engine: &Engine,
        node: &str,
        kind: &[Value],
        paths: &[String],
    ) -> Result<(), CdpError> {
        let input = self.hold_about(engine, FILE_INPUT, node, kind).await?;
        let params = json!({ "files": paths, "objectId": input });
        self.call_in(&engine.session, "DOM.setFileInputFiles", params)
            .await
            .map(drop)
    }

    async fn drag(&self, input: &Input, deadline: Deadline) -> Result<(), HostError> {
        let from = self.target(input.source.as_deref()).await?;
        let to = self.target(input.target.as_deref()).await?;
        let (Some(from), Some(to)) = (from, to) else {
            return Err(HostError::execution("Provide a source and a target."));
        };
        let mut place = self.point("hover", &from, deadline).await?;
        self.show_pointer(place.at, false).await;
        let mut undo = Undo {
            tab: self,
            calls: Vec::new(),
        };
        // A drag of the page's own is handed to us, to drop it ourselves.
        self.take_drag();
        self.call("Input.setInterceptDrags", json!({ "enabled": true }))
            .await
            .map_err(HostError::execution)?;
        undo.calls
            .push(("Input.setInterceptDrags", json!({ "enabled": false })));
        let left = |(x, y): (f64, f64), kind: &str| {
            json!({
                "type": kind, "x": x, "y": y,
                "button": "left", "buttons": 1, "clickCount": 1,
            })
        };
        // Given up, the button is let go outside the page: what the browser
        // clicks for that is what holds both places, not the source.
        let mut outside = left((-1.0, -1.0), "mouseReleased");
        outside["buttons"] = 0.into();
        let at = loop {
            place = self.move_onto("hover", &from, place, deadline).await?;
            if let Some(guard) = self.guard(&place, "mouse", deadline).await? {
                // Before the press: given up with it on its way, the button
                // is let go too.
                undo.calls
                    .push(("Input.dispatchMouseEvent", outside.clone()));
                self.mouse(left(place.at, "mousePressed")).await?;
                if self.until_dialog(guard.reached()).await.unwrap_or(true) {
                    break place.at;
                }
                undo.calls.pop();
                self.mouse(outside.clone()).await?;
            }
            self.again("hover", &from, saw_covered("hover"), deadline)
                .await?;
            place = self.point("hover", &from, deadline).await?;
        };
        let end = self.point("hover", &to, deadline).await?.at;
        self.show_pointer(end, false).await;
        // Moves on the way, so that the page sees the drag.
        for step in 1..=5 {
            let part = f64::from(step) / 5.0;
            let on_the_way = (at.0 + (end.0 - at.0) * part, at.1 + (end.1 - at.1) * part);
            self.mouse(left(on_the_way, "mouseMoved")).await?;
        }
        // The drag is told of a moment after the move that started it.
        self.clock.sleep(POLL).await;
        if let Some(data) = self.take_drag() {
            for kind in ["dragEnter", "dragOver", "drop"] {
                self.call(
                    "Input.dispatchDragEvent",
                    json!({ "type": kind, "x": end.0, "y": end.1, "data": data }),
                )
                .await
                .map_err(HostError::execution)?;
            }
        }
        let mut release = left(end, "mouseReleased");
        release["buttons"] = 0.into();
        undo.calls.pop();
        self.mouse(release).await
    }

    /// Notes `work` in the timeline, with how it ended.
    pub(crate) async fn recorded<T>(
        &self,
        action: &'static str,
        work: impl Future<Output = Result<T, HostError>>,
    ) -> Result<T, HostError> {
        let id = self.uuids.v4();
        {
            let mut actions = self.actions();
            if actions.0.len() == TIMELINE_LIMIT {
                actions.0.pop_front();
            }
            actions.0.push_back(Action {
                id: id.clone(),
                action,
                started_at: self.clock.now_millis(),
                ended_at: None,
                error: None,
            });
        }
        let done = work.await;
        let ended_at = self.clock.now_millis();
        if let Some(action) = self.actions().0.iter_mut().find(|action| action.id == id) {
            action.ended_at = Some(ended_at);
            action.error = done.as_ref().err().map(|error| {
                error
                    .message
                    .split('\n')
                    .next()
                    .unwrap_or_default()
                    .to_owned()
            });
        }
        done
    }

    /// The `actionTimeline` of a snapshot.
    pub(crate) fn timeline(&self) -> Value {
        self.actions()
            .0
            .iter()
            .map(|action| {
                let status = match (&action.ended_at, &action.error) {
                    (None, _) => "running",
                    (Some(_), None) => "succeeded",
                    (Some(_), Some(_)) => "failed",
                };
                let mut entry = json!({
                    "id": action.id,
                    "action": action.action,
                    "status": status,
                    "startedAt": iso(action.started_at),
                });
                if let Some(at) = action.ended_at {
                    entry["completedAt"] = iso(at).into();
                }
                if let Some(error) = &action.error {
                    entry["error"] = error.as_str().into();
                }
                entry
            })
            .collect()
    }

    /// One `preview_act`; the values of a `select` come back.
    pub(crate) async fn action(
        &self,
        action: &'static str,
        input: &Input,
    ) -> Result<Value, HostError> {
        let ms = input.limit();
        let deadline = Deadline {
            end: self.clock.monotonic() + Duration::from_millis(ms),
            ms,
        };
        let done = async {
            let done = Value::Object(serde_json::Map::new());
            match action {
                "click" => self.click(input, deadline).await?,
                "hover" => self.hover(input, deadline).await?,
                "type" => self.type_text(input, deadline).await?,
                "press" => self.press_key(input).await?,
                "scroll" => self.scroll(input, deadline).await?,
                "upload" => self.upload(input, deadline).await?,
                "drag" => self.drag(input, deadline).await?,
                "select" => return self.select(input, deadline).await,
                other => {
                    return Err(HostError::execution(format!("The preview cannot {other}.")));
                }
            }
            Ok(done)
        };
        self.recorded(action, async {
            // A page that stops answering must not hold the tab.
            let limit = Duration::from_millis(ms).saturating_add(GRACE);
            match timeout(&*self.clock, limit, done).await {
                Some(done) => done,
                None => Err(too_late(
                    format!("The page did not answer within {ms}ms."),
                    ms,
                )),
            }
        })
        .await
    }

    /// Waits until every condition of a `preview_wait_for` holds.
    pub(crate) async fn wait_until(&self, input: &Input) -> Result<Value, HostError> {
        let ms = input.limit();
        let holds = async {
            let target = self.target(asked(input)).await?;
            loop {
                let mut all = true;
                if let Some(target) = &target {
                    match self.matching(target).await {
                        Ok(count) => all &= count > 0,
                        Err(error @ CdpError::Refused { .. }) => {
                            let error = refused(error);
                            // A navigation can take the frame away mid-check.
                            if error.tag == "PreviewAutomationInvalidSelectorError" {
                                return Err(error);
                            }
                            all = false;
                        }
                        Err(error) => return Err(HostError::execution(error)),
                    }
                }
                if let Some(text) = &input.text {
                    let expression = format!(
                        "(document.body?.innerText ?? \"\").includes({})",
                        talia_json::stringify(&text.as_str().into())
                    );
                    let found = self
                        .call(
                            "Runtime.evaluate",
                            json!({ "expression": expression, "returnByValue": true }),
                        )
                        .await;
                    all &= found.is_ok_and(|found| found["result"]["value"] == true);
                }
                if let Some(part) = &input.url_includes {
                    all &= self.url().contains(part.as_str());
                }
                if all {
                    return Ok(Value::Object(serde_json::Map::new()));
                }
                self.clock.sleep(POLL).await;
            }
        };
        match timeout(&*self.clock, Duration::from_millis(ms), holds).await {
            Some(held) => held,
            None => Err(too_late(
                format!("Waited {ms}ms without every condition holding."),
                ms,
            )),
        }
    }
}

/// The element an input names, if it names one.
fn asked(input: &Input) -> Option<&str> {
    input.locator.as_deref().or(input.selector.as_deref())
}

fn progress(text: &str, sent: usize) -> String {
    let units = |text: &str| text.encode_utf16().count();
    format!(
        "Sent {} of {} UTF-16 code units. Check the field before retrying.",
        units(&text[..sent]),
        units(text)
    )
}

fn lost_focus(text: &str, sent: usize) -> String {
    format!("The target lost focus. {}", progress(text, sent))
}

/// What to select for one wanted value: by value, else by label.
fn choice(options: &[Value], entry: &str) -> Value {
    if options.iter().any(|option| option["value"] == entry) {
        return json!({ "value": entry });
    }
    let labelled = |trimmed: bool| {
        options.iter().find(|option| {
            let label = option["label"].as_str().unwrap_or_default();
            if trimmed {
                label.trim() == entry.trim()
            } else {
                label == entry
            }
        })
    };
    match labelled(false).or_else(|| labelled(true)) {
        Some(option) => json!({ "value": option["value"], "label": option["label"] }),
        // An option not loaded yet is looked for as either.
        None => json!({ "valueOrLabel": entry }),
    }
}
