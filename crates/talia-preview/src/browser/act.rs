//! What an agent does to a page and waits for (`preview_act` and
//! `preview_wait_for`: `click`, `type`, `select` and the others of
//! `ServerBrowserPage.ts`).

use std::collections::VecDeque;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use regex::Regex;
use serde::Deserialize;
use serde_json::{Value, json};
use talia_prims::timeout;

use super::engine::Engine;
use super::keys;
use super::recording;
use super::snapshot::iso;
use super::tab::Tab;
use crate::cdp::CdpError;
use crate::tools::broker::HostError;

const DEFAULT_TIMEOUT_MS: u64 = 15_000;
const POLL: Duration = Duration::from_millis(100);
/// How often a call under way looks for a dialog, which would hold it up.
const DIALOG_POLL: Duration = Duration::from_millis(20);
/// Viewers see the agent's pointer move and then click.
const CURSOR_MOVE: Duration = Duration::from_millis(160);
const CURSOR_CLICK_LEAD: Duration = Duration::from_millis(40);
const MAX_TARGET_CHARS: usize = 200;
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
const HIT: &str = "function(node, point) {
  const hit = this.expectHitTarget(point, node);
  return hit === 'done' ? null : `${hit.hitTargetDescription} intercepts pointer events`;
}";
const FILL: &str = "function(node, value) { return this.fill(node, value); }";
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

    /// How many elements the target matches now.
    async fn matching(&self, target: &Target) -> Result<u64, CdpError> {
        let engine = self.engine(&target.frame).await?;
        let count = self
            .ask(&engine, COUNT, &[target.selector.as_str().into()])
            .await?;
        Ok(count.as_u64().unwrap_or_default())
    }

    /// The one element the target names, if there is one now.
    async fn one(&self, target: &Target) -> Result<Option<(Engine, String)>, HostError> {
        let engine = self.engine(&target.frame).await.map_err(refused)?;
        let object = self
            .hold(&engine, ONE, &[target.selector.as_str().into()])
            .await
            .map_err(refused)?;
        Ok(object.map(|object| (engine, object)))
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
        let matches = match self.matching(target).await {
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

    /// The element once it is there and `states` hold.
    async fn ready(
        &self,
        action: &str,
        target: &Target,
        states: &[&str],
        deadline: Deadline,
    ) -> Result<(Engine, String), HostError> {
        loop {
            let reason = match self.one(target).await? {
                None => String::new(),
                Some((engine, object)) => {
                    let missing = self
                        .ask_about(&engine, STATES, &object, &[json!(states)])
                        .await
                        .map_err(refused)?;
                    match missing.as_str() {
                        None => return Ok((engine, object)),
                        Some("attached") => String::new(),
                        Some(state) => format!("element is not {state}"),
                    }
                }
            };
            if self.clock.monotonic() >= deadline.end {
                return Err(self.not_in_time(action, target, &reason, deadline).await);
            }
            self.clock.sleep(POLL).await;
        }
    }

    /// Where to point at the target: it is scrolled into view, and nothing
    /// else is over it.
    async fn point(
        &self,
        action: &str,
        target: &Target,
        deadline: Deadline,
    ) -> Result<(f64, f64), HostError> {
        let states: &[&str] = match action {
            "click" => &["visible", "enabled", "stable"],
            _ => &["visible", "stable"],
        };
        loop {
            let (engine, object) = self.ready(action, target, states, deadline).await?;
            let reason = match self.centre(&object).await {
                None => "element is not visible".to_owned(),
                Some((x, y)) => {
                    // The hit test reads the points of its own frame, which
                    // are the page's only in the main one.
                    let main = self.main_frame_id().await?;
                    let covered = if target.frame == main {
                        self.ask_about(&engine, HIT, &object, &[json!({ "x": x, "y": y })])
                            .await
                            .map_err(refused)?
                    } else {
                        Value::Null
                    };
                    match covered.as_str() {
                        None => return Ok((x, y)),
                        Some(covered) => covered.to_owned(),
                    }
                }
            };
            if self.clock.monotonic() >= deadline.end {
                return Err(self.not_in_time(action, target, &reason, deadline).await);
            }
            self.clock.sleep(POLL).await;
        }
    }

    /// The middle of an element in the page's viewport, after scrolling to it.
    async fn centre(&self, object: &str) -> Option<(f64, f64)> {
        let element = json!({ "objectId": object });
        self.call("DOM.scrollIntoViewIfNeeded", element.clone())
            .await
            .ok()?;
        let quads = self.call("DOM.getContentQuads", element).await.ok()?;
        let corners = quads["quads"][0].as_array()?;
        let mean = |first: usize| {
            let sum: f64 = corners
                .iter()
                .skip(first)
                .step_by(2)
                .filter_map(Value::as_f64)
                .sum();
            sum / 4.0
        };
        Some((mean(0), mean(1)))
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
        let encoder = self
            .recording()
            .as_ref()
            .map(|recording| recording.encoder.clone());
        if encoder.is_none() && !self.viewers().iter().any(|viewer| viewer.watching()) {
            return;
        }
        let show = |phase: &str| {
            let sequence = POINTED.fetch_add(1, Ordering::Relaxed) + 1;
            self.broadcast(&json!({
                "type": "pointer", "phase": phase, "x": x, "y": y, "sequence": sequence,
            }));
            if let Some(encoder) = &encoder {
                let clicked = phase == "click";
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
        let glide = if encoder.is_some() {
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

    async fn click(&self, input: &Input, deadline: Deadline) -> Result<(), HostError> {
        let target = self.target(asked(input)).await?;
        let (x, y) = match &target {
            Some(target) => self.point("click", target, deadline).await?,
            None => (input.x.unwrap_or_default(), input.y.unwrap_or_default()),
        };
        self.show_pointer((x, y), true).await;
        let button = input.button.as_deref().unwrap_or("left");
        let held = match button {
            "right" => 2,
            "middle" => 4,
            _ => 1,
        };
        self.mouse(json!({ "type": "mouseMoved", "x": x, "y": y }))
            .await?;
        for count in 1..=input.click_count.unwrap_or(1) {
            for (kind, buttons) in [("mousePressed", held), ("mouseReleased", 0)] {
                self.mouse(json!({
                    "type": kind, "x": x, "y": y,
                    "button": button, "buttons": buttons, "clickCount": count,
                }))
                .await?;
            }
        }
        Ok(())
    }

    async fn hover(&self, input: &Input, deadline: Deadline) -> Result<(), HostError> {
        let target = self.target(asked(input)).await?;
        let (x, y) = match &target {
            Some(target) => self.point("hover", target, deadline).await?,
            None => (input.x.unwrap_or_default(), input.y.unwrap_or_default()),
        };
        self.show_pointer((x, y), false).await;
        self.mouse(json!({ "type": "mouseMoved", "x": x, "y": y }))
            .await
    }

    /// The frame that has the focus, looking into the frames of frames.
    async fn focused_frame(&self) -> Result<String, HostError> {
        let mut frame = self.main_frame_id().await?;
        loop {
            let engine = self.engine(&frame).await.map_err(refused)?;
            let answer = self
                .call(
                    "Runtime.evaluate",
                    json!({ "contextId": engine.context, "expression": FOCUSED_FRAME }),
                )
                .await
                .map_err(refused)?;
            let Some(element) = answer["result"]["objectId"].as_str() else {
                return Ok(frame);
            };
            let node = self
                .call("DOM.describeNode", json!({ "objectId": element }))
                .await
                .map_err(HostError::execution)?;
            match node["node"]["frameId"].as_str() {
                // A frame of another site is out of reach.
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
        let (engine, params) = match target {
            Some(target) => {
                let (engine, object) = self.ready("fill", target, &[], deadline).await?;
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
        let answer = self
            .call("Runtime.callFunctionOn", params)
            .await
            .map_err(refused)?;
        match answer["result"]["objectId"].as_str() {
            Some(field) => Ok((engine, field.to_owned())),
            None => Err(not_editable(
                "The target is not an enabled text field, so no text was typed.",
            )),
        }
    }

    /// What `function`, called on the object, returns by value.
    async fn on(&self, object: &str, function: &str) -> Result<Value, HostError> {
        let mut answer = self
            .call(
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
                    &field,
                    "function() { return this.tagName === 'INPUT' && \
                     ['color', 'date', 'datetime-local', 'month', 'range', 'time', 'week']\
                     .includes(this.type); }",
                )
                .await?;
            if whole == true {
                self.ask_about(&engine, FILL, &field, &[text.into()])
                    .await
                    .map_err(refused)?;
                return Ok(());
            }
        }
        let left = deadline.end.saturating_sub(self.clock.monotonic());
        let guarding = json!({
            "objectId": field,
            "functionDeclaration": GUARD_TYPING,
            "arguments": [{ "value": u64::try_from(left.as_millis()).unwrap_or(deadline.ms).max(1) }],
        });
        let guard = self
            .call("Runtime.callFunctionOn", guarding)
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
        let stopped = self.on(&guard, "function() { return this.stop(); }").await;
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
        let require = async |sent| match self.on(guard, ready).await? {
            Value::Bool(true) => Ok(()),
            _ => Err(HostError::execution(lost_focus(text, sent))),
        };
        if let Some(named) = clear {
            require(0).await?;
            // Its keys select nothing on a Mac.
            if named || cfg!(target_os = "macos") {
                self.ask_about(engine, SELECT_TEXT, field, &[])
                    .await
                    .map_err(refused)?;
            } else {
                self.key_press("ControlOrMeta+A").await?;
                require(0).await?;
            }
            self.key_press("Delete").await?;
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
            Some(target) => {
                let (engine, object) = self.ready("evaluate", &target, &[], deadline).await?;
                self.ask_about(
                    &engine,
                    "function(node, x, y) { node.scrollBy(x, y); }",
                    &object,
                    &[x.into(), y.into()],
                )
                .await
                .map_err(refused)?;
            }
            None => {
                let expression = format!("scrollBy({x}, {y})");
                self.call("Runtime.evaluate", json!({ "expression": expression }))
                    .await
                    .map_err(refused)?;
            }
        }
        Ok(())
    }

    async fn select(&self, input: &Input, deadline: Deadline) -> Result<Value, HostError> {
        let Some(target) = self.target(asked(input)).await? else {
            return Err(HostError::execution(
                "Provide exactly one of selector or locator.",
            ));
        };
        let (engine, object) = self.ready("selectOption", &target, &[], deadline).await?;
        let options = self
            .on(
                &object,
                "function() { return this.tagName === 'SELECT' \
                 ? Array.from(this.options, ({ value, label }) => ({ value, label })) : null; }",
            )
            .await?;
        let Some(options) = options.as_array() else {
            return Err(not_editable(
                "This element is not a <select>. Click a custom dropdown, then click its option.",
            ));
        };
        let wanted: Vec<Value> = input
            .values
            .iter()
            .map(|entry| choice(options, entry))
            .collect();
        loop {
            let selected = self
                .ask_about(&engine, SELECT, &object, &[json!(wanted)])
                .await
                .map_err(refused)?;
            let reason = match selected.as_str() {
                None => return Ok(json!({ "selected": selected })),
                Some("error:optionnotenabled") => "option being selected is not enabled",
                Some(_) => "did not find some options",
            };
            if self.clock.monotonic() >= deadline.end {
                return Err(self
                    .not_in_time("selectOption", &target, reason, deadline)
                    .await);
            }
            self.clock.sleep(POLL).await;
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
            return Err(HostError::execution(
                "No file picker is open. Click the page's upload control first, or pass the file input's locator.",
            ));
        };
        let (_, object) = self.ready("setInputFiles", &target, &[], deadline).await?;
        self.call(
            "DOM.setFileInputFiles",
            json!({ "files": input.paths, "objectId": object }),
        )
        .await
        .map_err(refused)?;
        Ok(())
    }

    async fn drag(&self, input: &Input, deadline: Deadline) -> Result<(), HostError> {
        let from = self.target(input.source.as_deref()).await?;
        let to = self.target(input.target.as_deref()).await?;
        let (Some(from), Some(to)) = (from, to) else {
            return Err(HostError::execution("Provide a source and a target."));
        };
        let (x, y) = self.point("hover", &from, deadline).await?;
        self.show_pointer((x, y), false).await;
        self.mouse(json!({ "type": "mouseMoved", "x": x, "y": y }))
            .await?;
        // A drag of the page's own is handed to us, to drop it ourselves.
        self.take_drag();
        self.call("Input.setInterceptDrags", json!({ "enabled": true }))
            .await
            .map_err(HostError::execution)?;
        let dragged = self.drag_from((x, y), &to, deadline).await;
        let _ = self
            .call("Input.setInterceptDrags", json!({ "enabled": false }))
            .await;
        dragged
    }

    async fn drag_from(
        &self,
        (x, y): (f64, f64),
        to: &Target,
        deadline: Deadline,
    ) -> Result<(), HostError> {
        let left = |x, y, kind: &str| {
            json!({
                "type": kind, "x": x, "y": y,
                "button": "left", "buttons": 1, "clickCount": 1,
            })
        };
        self.mouse(left(x, y, "mousePressed")).await?;
        let (end_x, end_y) = self.point("hover", to, deadline).await?;
        self.show_pointer((end_x, end_y), false).await;
        // Moves on the way, so that the page sees the drag.
        for step in 1..=5 {
            let part = f64::from(step) / 5.0;
            let at = (x + (end_x - x) * part, y + (end_y - y) * part);
            self.mouse(left(at.0, at.1, "mouseMoved")).await?;
        }
        // The drag is told of a moment after the move that started it.
        self.clock.sleep(POLL).await;
        if let Some(data) = self.take_drag() {
            for kind in ["dragEnter", "dragOver", "drop"] {
                self.call(
                    "Input.dispatchDragEvent",
                    json!({ "type": kind, "x": end_x, "y": end_y, "data": data }),
                )
                .await
                .map_err(HostError::execution)?;
            }
        }
        let mut release = left(end_x, end_y, "mouseReleased");
        release["buttons"] = 0.into();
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
            let limit = Duration::from_millis(ms.saturating_add(1_000));
            match timeout(&*self.clock, limit, self.until_dialog(done)).await {
                Some(Some(done)) => done,
                // A dialog it opened is for `preview_dialog` to answer.
                Some(None) => Ok(Value::Object(serde_json::Map::new())),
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
        let target = self.target(asked(input)).await?;
        let holds = async {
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
