//! What `preview_snapshot` reads of a page (`snapshot` of
//! `ServerBrowserPage.ts`): its text, its elements with refs to act on, a
//! picture, and what it logged.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use futures_util::future::join_all;
use regex::Regex;
use serde_json::{Map, Value, json};
use talia_prims::{DateTimeUtc, timeout};

use super::engine::Engine;
use super::frames::{FRAME_ANSWER, Framed};
use super::masking::{Hidden, without_tree_data_payloads};
use super::tab::Tab;
use super::text;
use crate::cdp::CdpError;
use crate::model::NavStatus;
use crate::tools::broker::HostError;

/// The page's state and, read in the same call, what it shows as dots: its
/// visible text can hold a value that is gone when the frames are read again.
const PAGE_STATE: &str = concat!(
    "(() => {\nconst page = ",
    include_str!("../../data/page_state.js"),
    "let hidden = [];\ntry { hidden = ",
    include_str!("../../data/masked_text.js"),
    "hidden = hidden.map((value) => value.toWellFormed());
} catch {}\nreturn { ...page, hidden };\n})()",
);
const MASKED_TEXT: &str = include_str!("../../data/masked_text.js");
pub(super) const SHRINK_IMAGE: &str = include_str!("../../data/shrink_image.js");

/// A frame's tree as text, the refs of the frames within it, and what it shows
/// as dots. The values are read in the same call as the tree, so one that is
/// filled in and cleared again between the two other readings is masked too
/// (upstream shows it). Half a character in a value would make the whole answer
/// unreadable, and the frame look empty: it is replaced, and the other readings
/// then fail the snapshot as before.
const TREE: &str = concat!(
    "function() {
  const hidden = () => ",
    include_str!("../../data/masked_text.js"),
    "  const whole = () => hidden().map((value) => value.toWellFormed());
  const root = this.document.body || this.document.documentElement;
  if (!root) return { text: '', iframes: [], hidden: whole() };
  const text = this.ariaSnapshot(root, { mode: 'ai', boxes: true });
  const { info, iframeRefs } = this._lastAriaSnapshotForQuery;
  return { text, refs: [...info.keys()], iframes: [...iframeRefs], hidden: whole() };
}",
);
const FRAME_ELEMENT: &str = "function(ref) {
  return this._lastAriaSnapshotForQuery.info.get(ref)?.element;
}";

/// The broker waits 15 s for the browser.
const TIMEOUT: Duration = Duration::from_secs(10);
const SCREENSHOT_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_TEXT: usize = 20_000;
/// A white picture, for a page that is not there.
const BLANK: &str = "iVBORw0KGgoAAAANSUhEUgAAAEAAAABACAAAAACPAi4CAAAAKUlEQVR42u3MQREAAAwCIPuX1hD77SAA6VEEAoFAIBAIBAKBQCAQfA8Gpwvw4qrwDDIAAAAASUVORK5CYII=";
const BLANK_SIDE: u32 = 64;
/// The widest picture an agent gets.
const MAX_WIDTH: f64 = 1280.0;

static REF: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\[ref=((?:f\d+)?e\d+)\]").ok());

/// Where a ref the newest snapshot gave out leads.
#[derive(Clone, Debug)]
pub(crate) struct Ref {
    pub frame: String,
    pub native: String,
}

/// The refs of the newest snapshot. They end with the next one, with a new
/// document and when control changes hands.
#[derive(Debug, Default)]
pub(crate) struct Refs {
    taken: u64,
    /// Raised by whatever ends the refs.
    ended: u64,
    /// Who held the tab when they were given out.
    control: u64,
    known: HashMap<String, Ref>,
}

impl Refs {
    pub(crate) fn end(&mut self) {
        self.ended += 1;
        self.known.clear();
    }
}

/// The step a capture is at, under the name upstream's timeout gives it.
struct Stage(Mutex<&'static str>);

impl Stage {
    fn at(&self, name: &'static str) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = name;
    }

    fn timed_out(&self) -> HostError {
        let name = *self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let mut error = HostError::timed_out(
            "Snapshot capture timed out after 10000ms. Try the snapshot again.".to_owned(),
            10_000,
        );
        error.detail = Some(json!({ "timeoutMs": 10_000, "pendingStages": [name] }));
        error
    }
}

enum Failed {
    /// The page was not the same from the start to the end.
    Changed,
    /// A frame whose content is in the tree did not say what it hides.
    Unanswered,
    Host(HostError),
}

impl From<CdpError> for Failed {
    fn from(error: CdpError) -> Self {
        Self::Host(HostError::execution(error))
    }
}

const CHANGED: &str = "The page changed while capturing its snapshot. Take another snapshot.";
const NO_FRAMES: &str = "The browser is not producing screenshot frames. For a desktop tab, show \
                         or restore the T3 Code window and try again.";

/// A frame as a capture reads it. All of it is read in one world, so that the
/// tree shows the document whose hidden values were read, or nothing.
struct Read {
    frame: Framed,
    /// None for a frame kept apart that does not answer.
    engine: Option<Engine>,
    /// The values it shows as dots; none when it did not say.
    hidden: Option<Vec<String>>,
}

fn unanswered() -> HostError {
    let mut error = HostError::timed_out(
        "A frame on the page didn't answer within 1000ms, so its content couldn't be checked \
         for hidden values. Try the snapshot again."
            .to_owned(),
        1_000,
    );
    error.detail = Some(json!({ "timeoutMs": 1_000, "pendingStages": ["frames"] }));
    error
}

/// The width and height a PNG's header says.
fn png_size(data: &str) -> Option<(u32, u32)> {
    let header = STANDARD.decode(data.get(..32)?).ok()?;
    let number = |at: usize| Some(u32::from_be_bytes(header.get(at..at + 4)?.try_into().ok()?));
    Some((number(16)?, number(20)?))
}

pub(crate) fn iso(at: i64) -> String {
    DateTimeUtc::from_millis(at).map_or_else(String::new, DateTimeUtc::format_iso)
}

fn scaled(side: u32, scale: f64) -> u32 {
    // Both are small and positive.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let side = (f64::from(side) * scale).round() as u32;
    side
}

/// One frame's tree with the trees of its frames in it.
struct Tree {
    text: String,
    refs: Vec<String>,
    /// What the frame showed as dots as its tree was read.
    hidden: Vec<String>,
}

/// The strings of a list; none for what is no list.
fn strings(list: &Value) -> Option<Vec<String>> {
    let list = list.as_array()?.iter().filter_map(Value::as_str);
    Some(list.map(str::to_owned).collect())
}

/// Puts `child` under the line of the frame element `of`.
fn splice(tree: &mut String, of: &str, child: &str) {
    let marker = format!("[ref={of}]");
    let mut at = 0;
    for line in tree.split_inclusive('\n') {
        at += line.len();
        let trimmed = line.trim_start();
        let frame = trimmed.starts_with("- iframe") || trimmed.starts_with("- 'iframe");
        if frame && line.contains(&marker) {
            let indent = " ".repeat(line.len() - trimmed.len() + 2);
            let own = line.trim_end_matches('\n').len();
            let start = at - line.len();
            let inner: String = child
                .lines()
                .map(|line| format!("\n{indent}{line}"))
                .collect();
            tree.insert_str(start + own, &format!(":{inner}"));
            return;
        }
    }
}

impl Tab {
    /// Where the ref of the newest snapshot leads, unless it has ended.
    pub(crate) fn element_ref(&self, name: &str) -> Option<Ref> {
        let refs = self.refs();
        (refs.control == self.control.generation())
            .then(|| refs.known.get(name).cloned())
            .flatten()
    }

    /// What `work` of a frame kept apart comes to in time; of one of the
    /// tab's own session, as long as the capture has.
    async fn of_frame<T>(&self, frame: &Framed, work: impl Future<Output = T>) -> Option<T> {
        if *frame.session == *self.session {
            return Some(work.await);
        }
        timeout(&*self.clock, FRAME_ANSWER, work).await
    }

    /// The tree of a frame and of the frames in it, with each tree's own refs.
    async fn tree(&self, at: &Read, reads: &[Read]) -> Result<Vec<(String, Tree)>, Failed> {
        let Some(engine) = &at.engine else {
            return Ok(Vec::new());
        };
        let Some(answer) = self.of_frame(&at.frame, self.ask(engine, TREE, &[])).await else {
            return Ok(Vec::new());
        };
        let mut answer = answer?;
        let text = match answer["text"].take() {
            Value::String(text) => text,
            _ => String::new(),
        };
        // Its passwords were not read: nothing of it may be shown.
        if at.hidden.is_none() && !text.trim().is_empty() {
            return Err(Failed::Unanswered);
        }
        let refs = strings(&answer["refs"]).unwrap_or_default();
        let Some(hidden) = strings(&answer["hidden"]) else {
            return Err(Failed::Unanswered);
        };
        let tree = Tree { text, refs, hidden };
        let mut trees = vec![(at.frame.id.clone(), tree)];
        let iframes = answer["iframes"].as_array().cloned().unwrap_or_default();
        for of in iframes.iter().filter_map(Value::as_str) {
            let shown = async {
                let Some(object) = self.hold(engine, FRAME_ELEMENT, &[of.into()]).await? else {
                    return Ok(None);
                };
                let node = self
                    .call_in(
                        &engine.session,
                        "DOM.describeNode",
                        json!({ "objectId": object }),
                    )
                    .await?;
                Ok::<_, CdpError>(node["node"]["frameId"].as_str().map(str::to_owned))
            };
            let Some(shown) = self.of_frame(&at.frame, shown).await else {
                continue;
            };
            // A frame that was not there when the capture began stays empty.
            let child = shown?.and_then(|child| reads.iter().find(|read| read.frame.id == child));
            let Some(child) = child else {
                continue;
            };
            let mut inner = match Box::pin(self.tree(child, reads)).await {
                Ok(inner) => inner,
                Err(Failed::Unanswered) => return Err(Failed::Unanswered),
                // It has gone: it is left empty.
                Err(_) => continue,
            };
            if let (Some((_, outer)), Some((_, first))) = (trees.first_mut(), inner.first()) {
                splice(&mut outer.text, of, &first.text);
            }
            if let Some((_, first)) = inner.first_mut() {
                first.text.clear();
            }
            // The child's text is in the parent's now; its refs stay its own.
            trees.append(&mut inner);
        }
        Ok(trees)
    }

    /// The values a frame shows as dots, asked through the engine's object as
    /// the tree is: a world's number may name another one in another process.
    async fn hidden_in(&self, engine: &Engine) -> Result<Vec<String>, CdpError> {
        let script = MASKED_TEXT.trim_end().trim_end_matches(';');
        let function = format!("function() {{ return (\n{script}\n); }}");
        let found = self.ask(engine, &function, &[]).await?;
        strings(&found).ok_or_else(|| CdpError::Refused {
            method: "Runtime.callFunctionOn".to_owned(),
            message: "The page did not say what it hides.".to_owned(),
        })
    }

    /// Begins to read a frame: its world and what it hides. A frame of the
    /// tab's own session that cannot be read fails the capture.
    async fn open_frame(&self, frame: Framed) -> Result<Read, CdpError> {
        let session = Arc::clone(&frame.session);
        if *session == *self.session {
            let engine = self.engine_in(&frame.id, session).await?;
            let hidden = self.hidden_in(&engine).await?;
            return Ok(Read {
                frame,
                engine: Some(engine),
                hidden: Some(hidden),
            });
        }
        let engine = self.engine_in(&frame.id, session);
        let engine = timeout(&*self.clock, FRAME_ANSWER, engine)
            .await
            .and_then(Result::ok);
        let hidden = match &engine {
            Some(engine) => timeout(&*self.clock, FRAME_ANSWER, self.hidden_in(engine))
                .await
                .and_then(Result::ok),
            None => None,
        };
        Ok(Read {
            frame,
            engine,
            hidden,
        })
    }

    /// Fails unless every frame whose content is in the tree hides what it did
    /// before the tree was read.
    async fn reread(&self, reads: &[Read], shown: &[(String, Tree)]) -> Result<(), Failed> {
        let again = join_all(reads.iter().map(async |read| {
            let (Some(engine), Some(before)) = (&read.engine, &read.hidden) else {
                return None;
            };
            let after = self.of_frame(&read.frame, self.hidden_in(engine)).await;
            Some((read, before, after))
        }))
        .await;
        for (read, before, after) in again.into_iter().flatten() {
            match after {
                Some(Ok(after)) if after == *before => {}
                Some(Ok(_)) => return Err(Failed::Changed),
                Some(Err(error)) if *read.frame.session == *self.session => {
                    return Err(error.into());
                }
                _ => {
                    if shown.iter().any(|(frame, _)| *frame == read.frame.id) {
                        return Err(Failed::Unanswered);
                    }
                }
            }
        }
        Ok(())
    }

    /// The viewport as PNG, or as a small JPEG whose pixels nobody reads.
    async fn shot(&self, format: Value) -> Result<String, CdpError> {
        let mut shot = self.call("Page.captureScreenshot", format).await?;
        Ok(match shot["data"].take() {
            Value::String(data) => data,
            _ => String::new(),
        })
    }

    async fn shrink(
        &self,
        engine: &Engine,
        data: &str,
        width: u32,
        height: u32,
    ) -> Result<String, CdpError> {
        let mut answer = self
            .call(
                "Runtime.callFunctionOn",
                json!({
                    "functionDeclaration": SHRINK_IMAGE,
                    "executionContextId": engine.context,
                    "arguments": [
                        { "value": data }, { "value": "image/png" },
                        { "value": width }, { "value": height },
                    ],
                    "awaitPromise": true,
                    "returnByValue": true,
                }),
            )
            .await?;
        match answer["result"]["value"].take() {
            Value::String(small) => Ok(small),
            _ => Err(CdpError::Refused {
                method: "Runtime.callFunctionOn".to_owned(),
                message: "The snapshot could not shrink its screenshot.".to_owned(),
            }),
        }
    }

    /// The picture for the answer, and the one at full size when that was asked
    /// for and is larger.
    async fn picture(
        &self,
        engine: &Engine,
        full: bool,
        pixels: bool,
    ) -> Result<(Value, Option<Value>), Failed> {
        let fits = |width: f64| (MAX_WIDTH / width).min(1.0);
        let (width, _) = self.layout_size();
        let mut scale = fits(f64::from(width) * self.device_scale());
        if !pixels {
            let (width, height) = self.layout_size();
            let device = scale * self.device_scale();
            let size = json!({ "width": scaled(width, device), "height": scaled(height, device) });
            return Ok((size, None));
        }
        let shot = self.shot(json!({ "format": "png" }));
        let Some(data) = timeout(&*self.clock, SCREENSHOT_TIMEOUT, shot).await else {
            return Err(Failed::Host(HostError::execution(NO_FRAMES)));
        };
        let data = data?;
        let size = png_size(&data).unwrap_or_default();
        if self.drawn().is_some() {
            // The app's screen has the scale it has.
            scale = fits(f64::from(size.0).max(1.0));
        }
        let picture = |data: &str, (width, height): (u32, u32)| json!({ "mimeType": "image/png", "data": data, "width": width, "height": height });
        if scale >= 1.0 {
            return Ok((picture(&data, size), None));
        }
        let wanted = (scaled(size.0, scale), scaled(size.1, scale));
        let small = self.shrink(engine, &data, wanted.0, wanted.1).await?;
        let small = picture(&small, png_size(&small).unwrap_or(wanted));
        let whole = full.then(|| json!({ "data": data, "width": size.0, "height": size.1 }));
        Ok((small, whole))
    }

    async fn capture(&self, full: bool, pixels: bool, stage: &Stage) -> Result<Value, Failed> {
        stage.at("frames");
        let frames = self.page_frames().await?;
        if frames.is_empty() {
            return Err(Failed::Changed);
        }
        let (ended, control) = {
            let mut refs = self.refs();
            refs.end();
            (refs.ended, self.control.generation())
        };
        let reads = join_all(frames.iter().map(|frame| self.open_frame(frame.clone()))).await;
        let reads = reads.into_iter().collect::<Result<Vec<_>, _>>()?;
        let Some((main, engine)) = reads
            .first()
            .and_then(|main| Some((main, main.engine.clone()?)))
        else {
            return Err(Failed::Changed);
        };
        stage.at("page state");
        let mut page = self
            .call(
                "Runtime.evaluate",
                json!({ "expression": PAGE_STATE, "returnByValue": true }),
            )
            .await?;
        let page = page["result"]["value"].take();
        stage.at("screenshot");
        let (screenshot, whole) = self.picture(&engine, full, pixels).await?;
        stage.at("accessibility tree");
        let trees = self.tree(main, &reads).await?;
        stage.at("frames");
        self.reread(&reads, &trees).await?;
        // Last: the same documents before and after mean that both readings
        // were of them.
        if self.page_frames().await? != frames || self.refs().ended != ended {
            return Err(Failed::Changed);
        }
        let hidden: Vec<String> = reads
            .iter()
            .filter_map(|read| read.hidden.as_ref())
            .chain(trees.iter().map(|(_, tree)| &tree.hidden))
            .flatten()
            .cloned()
            .chain(strings(&page["hidden"]).unwrap_or_default())
            .collect();
        let hidden = Hidden::new(&hidden);
        let outer = trees.first().map_or("", |(_, tree)| tree.text.as_str());
        let outer = hidden.mask_tree(&without_tree_data_payloads(outer));
        let outer = text::cut(outer.trim_end_matches('\n'), MAX_TEXT);
        let generation = {
            let mut refs = self.refs();
            refs.taken += 1;
            refs.control = control;
            let id = self.uuids.v4();
            format!("{}-{}", id.get(..8).unwrap_or(&id), refs.taken)
        };
        let mut known = HashMap::new();
        for (frame, tree) in &trees {
            for native in &tree.refs {
                known.insert(
                    format!("t3-{generation}-{native}"),
                    Ref {
                        frame: frame.clone(),
                        native: native.clone(),
                    },
                );
            }
        }
        let tree = REF.as_ref().map_or_else(
            || outer.to_owned(),
            |regex| {
                regex
                    .replace_all(outer, format!("[ref=t3-{generation}-${{1}}]").as_str())
                    .into_owned()
            },
        );
        self.refs().known = known;
        let word = |name: &str| page[name].as_str().unwrap_or_default();
        let visible = hidden.mask(word("visibleText"));
        let mut answer = Map::new();
        answer.insert(
            "url".to_owned(),
            text::without_data_payload(word("url")).into(),
        );
        answer.insert("title".to_owned(), word("title").into());
        answer.insert("loading".to_owned(), page["loading"].clone());
        // The page shown then is the browser's own, so the address is the one
        // that failed.
        if let Some(NavStatus::LoadFailed {
            url,
            code,
            description,
            ..
        }) = self.load_error()
        {
            let url = text::without_data_payload(&url);
            answer.insert("url".to_owned(), url.clone().into());
            answer.insert(
                "loadError".to_owned(),
                json!({ "url": url, "code": code, "description": description }),
            );
        }
        answer.insert(
            "visibleText".to_owned(),
            text::cut(&visible, MAX_TEXT).into(),
        );
        answer.insert("accessibilityTree".to_owned(), tree.into());
        answer.insert("consoleEntries".to_owned(), self.logged());
        answer.insert("networkEntries".to_owned(), self.requested());
        answer.insert("actionTimeline".to_owned(), self.timeline());
        answer.insert("screenshot".to_owned(), screenshot);
        if let Some(whole) = whole {
            answer.insert("fullScreenshot".to_owned(), whole);
        }
        Ok(answer.into())
    }

    /// What there is of a page in the app that did not load: why, and no page.
    fn without_page(&self, pixels: bool) -> Value {
        self.refs().end();
        let (mut at, mut why) = (json!({ "url": self.url() }), String::new());
        if let Some(NavStatus::LoadFailed {
            url,
            code,
            description,
            ..
        }) = self.load_error()
        {
            let url = text::without_data_payload(&url);
            why = format!("This page did not load: {description}");
            at = json!({ "url": url, "code": code, "description": description });
        }
        let mut answer = json!({
            "url": at["url"],
            "title": "",
            "loading": self.is_loading(),
            "loadError": at,
            "visibleText": why,
            "accessibilityTree": "",
            "consoleEntries": self.logged(),
            "networkEntries": self.requested(),
            "actionTimeline": self.timeline(),
            "screenshot": { "width": BLANK_SIDE, "height": BLANK_SIDE },
        });
        if pixels {
            answer["screenshot"]["mimeType"] = "image/png".into();
            answer["screenshot"]["data"] = BLANK.into();
        }
        answer
    }

    fn logged(&self) -> Value {
        self.console_entries()
            .into_iter()
            .map(|entry| {
                json!({ "level": entry.level, "text": entry.text, "timestamp": iso(entry.at) })
            })
            .collect()
    }

    fn requested(&self) -> Value {
        self.network_entries()
            .into_iter()
            .map(|entry| {
                let mut told = json!({
                    "url": entry.url,
                    "method": entry.method,
                    "status": entry.status,
                    "failed": entry.failed,
                });
                if let Some(error) = entry.error_text {
                    told["errorText"] = error.into();
                }
                told["timestamp"] = iso(entry.at).into();
                told
            })
            .collect()
    }

    /// What the page holds now; `full` keeps the picture at its full size too,
    /// and without `pixels` there is only its size.
    pub(crate) async fn snapshot(&self, full: bool, pixels: bool) -> Result<Value, HostError> {
        let _turn = self.capture.lock().await;
        if self.has_failed() {
            return Ok(self.without_page(pixels));
        }
        let stage = Stage(Mutex::new("frames"));
        let captured = async {
            match self.capture(full, pixels, &stage).await {
                // Once more, while nothing has been given out: a navigation
                // can fail any step.
                Err(_) => self.capture(full, pixels, &stage).await,
                captured => captured,
            }
        };
        match timeout(&*self.clock, TIMEOUT, captured).await {
            Some(Ok(snapshot)) => Ok(snapshot),
            Some(Err(Failed::Changed)) => Err(HostError::execution(CHANGED)),
            Some(Err(Failed::Unanswered)) => Err(unanswered()),
            Some(Err(Failed::Host(error))) => Err(error),
            None => Err(stage.timed_out()),
        }
    }
}
