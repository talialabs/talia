//! One page of the drawing browser, over its DevTools pipe
//! (`headlessChrome.ts`). Security-relevant: the request interception here
//! keeps the picture on the agent's page.

use std::sync::Arc;

use serde_json::{Value, json};
use talia_kernel::PageMessage;
use tokio::sync::mpsc::UnboundedReceiver;

use crate::cdp::{BROWSER, CdpError, Connection, Event};

/// An origin that is nowhere: `.localhost` is a secure context, and only this
/// browser is ever asked for it.
const ORIGIN: &str = "http://t3-page.localhost";
const URL: &str = "http://t3-page.localhost/page.html";
const NAME: &str = "page.html";
const VIEWPORT_HEIGHT: u32 = 800;
const CONSOLE_MESSAGES: usize = 20;
/// In UTF-16 units.
const MESSAGE_LENGTH: usize = 500;
/// Fonts, then two painted frames, for layout that comes late.
const SETTLE: &str = "document.fonts.ready.then(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(() => resolve(true)))))";
/// `scrollHeight` is never less than the viewport, so a shorter page is
/// measured by its root box.
const MEASURE: &str = "(() => { const root = document.documentElement; return root.scrollHeight > root.clientHeight ? root.scrollHeight : root.getBoundingClientRect().height; })()";
/// WebRTC can make the browser resolve names past the proxy.
const NO_WEBRTC: &str = "delete window.RTCPeerConnection; delete window.webkitRTCPeerConnection;";

/// Why the browser did not do its part.
#[derive(Debug, thiserror::Error)]
pub(super) enum PageError {
    #[error("the browser exited unexpectedly")]
    Gone,
    #[error("{0} failed")]
    Refused(&'static str),
    #[error("{0} returned an unexpected result")]
    Unexpected(&'static str),
    #[error("the page could not be opened")]
    NotOpened,
}

async fn answer(
    reply: impl Future<Output = Result<Value, CdpError>>,
    method: &'static str,
) -> Result<Value, PageError> {
    reply.await.map_err(|error| match error {
        CdpError::Closed => PageError::Gone,
        CdpError::Refused { .. } => PageError::Refused(method),
    })
}

fn text(value: &Value, key: &str, method: &'static str) -> Result<String, PageError> {
    let found = value[key].as_str().map(str::to_owned);
    found.ok_or(PageError::Unexpected(method))
}

/// A context of its own for the pages. Chrome's default one can stall the
/// request interception during a navigation. Nothing a page offers to save is
/// written anywhere.
pub(super) async fn context(connection: &Connection) -> Result<String, PageError> {
    let method = "Target.createBrowserContext";
    let made = answer(connection.send(BROWSER, method, json!({})), method).await?;
    let context = text(&made, "browserContextId", method)?;
    let method = "Browser.setDownloadBehavior";
    let deny = json!({ "behavior": "deny", "browserContextId": context });
    answer(connection.send(BROWSER, method, deny), method).await?;
    Ok(context)
}

/// At most 500 UTF-16 units, without halving a character.
fn clip(text: String) -> String {
    let mut units = 0;
    let end = text.char_indices().find(|(_, character)| {
        units += character.len_utf16();
        units > MESSAGE_LENGTH
    });
    match end {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text,
    }
}

pub(super) fn warning(text: String) -> PageMessage {
    PageMessage {
        level: "warning",
        text: clip(text),
    }
}

/// How a value a page logged reads.
fn logged(value: &Value) -> String {
    if let Some(text) = value["value"].as_str() {
        return text.to_owned();
    }
    if let Some(description) = value["description"].as_str() {
        return description.to_owned();
    }
    match value.get("value") {
        Some(other) => other.to_string(),
        None => value["type"].as_str().unwrap_or_default().to_owned(),
    }
}

/// What an event of the console, the runtime or the browser's log says.
fn said(method: &str, params: &Value) -> Option<(&'static str, String)> {
    match method {
        "Runtime.consoleAPICalled" => {
            let level = match params["type"].as_str()? {
                "log" | "debug" | "dir" | "dirxml" | "table" | "trace" => "log",
                "info" => "info",
                "warning" => "warning",
                "error" | "assert" => "error",
                _ => return None,
            };
            let parts: Vec<String> = params["args"].as_array()?.iter().map(logged).collect();
            Some((level, parts.join(" ")))
        }
        "Runtime.exceptionThrown" => {
            let details = &params["exceptionDetails"];
            let thrown = details["exception"]["description"].as_str();
            let text = thrown.or(details["text"].as_str())?;
            Some(("error", text.to_owned()))
        }
        "Log.entryAdded" => {
            let entry = &params["entry"];
            let level = match entry["level"].as_str()? {
                "error" => "error",
                "warning" => "warning",
                _ => return None,
            };
            let text = entry["text"].as_str()?;
            match entry["url"].as_str() {
                Some(url) if !url.is_empty() => Some((level, format!("{text} {url}"))),
                _ => Some((level, text.to_owned())),
            }
        }
        _ => None,
    }
}

#[derive(Default)]
struct Console {
    messages: Vec<PageMessage>,
    omitted: usize,
}

impl Console {
    fn hear(&mut self, method: &str, params: &Value) {
        let Some((level, text)) = said(method, params) else {
            return;
        };
        if self.messages.len() >= CONSOLE_MESSAGES {
            self.omitted += 1;
            return;
        }
        let text = clip(text.replace(URL, NAME));
        self.messages.push(PageMessage { level, text });
    }

    fn into_messages(mut self) -> Vec<PageMessage> {
        if self.omitted > 0 {
            let omitted = self.omitted;
            self.messages.push(warning(format!(
                "{omitted} more console messages were omitted."
            )));
        }
        self.messages
    }
}

pub(super) struct Page {
    connection: Connection,
    target: String,
    session: String,
    events: UnboundedReceiver<Event>,
    /// The page in base64.
    body: Arc<str>,
    loaded: bool,
    console: Console,
}

impl Page {
    pub async fn open(
        connection: &Connection,
        context: &str,
        body: Arc<str>,
        width: u32,
        appearance: &str,
    ) -> Result<Self, PageError> {
        let method = "Target.createTarget";
        let asked = json!({ "url": "about:blank", "browserContextId": context });
        let made = answer(connection.send(BROWSER, method, asked), method).await?;
        let target = text(&made, "targetId", method)?;
        let method = "Target.attachToTarget";
        let asked = json!({ "targetId": target, "flatten": true });
        let attached = answer(connection.send(BROWSER, method, asked), method).await?;
        let session = text(&attached, "sessionId", method)?;
        let mut page = Self {
            events: connection.events(&session),
            connection: connection.clone(),
            target,
            session,
            body,
            loaded: false,
            console: Console::default(),
        };
        page.call("Page.enable", json!({})).await?;
        page.call("Runtime.enable", json!({})).await?;
        page.call("Log.enable", json!({})).await?;
        let scheme = json!({ "name": "prefers-color-scheme", "value": appearance });
        page.call(
            "Emulation.setEmulatedMedia",
            json!({ "features": [scheme] }),
        )
        .await?;
        // Before the page's own scripts, in every frame.
        page.call(
            "Page.addScriptToEvaluateOnNewDocument",
            json!({ "source": NO_WEBRTC, "runImmediately": true }),
        )
        .await?;
        // T3's page, and every navigation to anywhere.
        let patterns = json!([
            { "urlPattern": format!("{ORIGIN}/*") },
            { "urlPattern": "*", "resourceType": "Document" },
        ]);
        page.call("Fetch.enable", json!({ "patterns": patterns }))
            .await?;
        page.call(
            "Emulation.setDeviceMetricsOverride",
            json!({
                "width": width, "height": VIEWPORT_HEIGHT,
                "deviceScaleFactor": 1, "mobile": false,
            }),
        )
        .await?;
        Ok(page)
    }

    /// The page itself is served; other sites may fill frames, which the proxy
    /// and Chrome's own checks confine; the main frame goes nowhere else.
    fn paused(&self, params: &Value) {
        let Some(request) = params["requestId"].as_str() else {
            return;
        };
        let url = params["request"]["url"].as_str().unwrap_or_default();
        let url = url.split('#').next().unwrap_or_default();
        let (method, asked) = if url == URL {
            let header = json!({ "name": "Content-Type", "value": "text/html; charset=utf-8" });
            (
                "Fetch.fulfillRequest",
                json!({
                    "requestId": request, "responseCode": 200,
                    "responseHeaders": [header], "body": &*self.body,
                }),
            )
        } else {
            let frame = params["frameId"].as_str();
            let other_site_in_a_frame = params["resourceType"] == "Document"
                && frame.is_some_and(|frame| frame != self.target)
                && url
                    .strip_prefix(ORIGIN)
                    .is_none_or(|rest| !rest.starts_with('/'));
            if other_site_in_a_frame {
                ("Fetch.continueRequest", json!({ "requestId": request }))
            } else {
                (
                    "Fetch.failRequest",
                    json!({ "requestId": request, "errorReason": "AccessDenied" }),
                )
            }
        };
        // Sent at once; nothing to learn from the answer.
        drop(self.connection.send(&self.session, method, asked));
    }

    fn heard(&mut self, event: &Event) {
        match event.method.as_str() {
            "Page.loadEventFired" => self.loaded = true,
            "Fetch.requestPaused" => self.paused(&event.params),
            method => self.console.hear(method, &event.params),
        }
    }

    /// One call to the page, attending to what it says meanwhile.
    async fn call(&mut self, method: &'static str, params: Value) -> Result<Value, PageError> {
        let reply = answer(self.connection.send(&self.session, method, params), method);
        tokio::pin!(reply);
        loop {
            tokio::select! {
                biased;
                Some(event) = self.events.recv() => self.heard(&event),
                done = &mut reply => return done,
            }
        }
    }

    /// Loads the page and gives its height.
    pub async fn load(&mut self, fragment: &str) -> Result<u32, PageError> {
        self.loaded = false;
        let url = format!("{URL}{fragment}");
        let navigation = self.call("Page.navigate", json!({ "url": url })).await?;
        if navigation["errorText"]
            .as_str()
            .is_some_and(|e| !e.is_empty())
        {
            return Err(PageError::NotOpened);
        }
        while !self.loaded {
            let event = self.events.recv().await.ok_or(PageError::Gone)?;
            self.heard(&event);
        }
        let settle = json!({ "expression": SETTLE, "awaitPromise": true });
        self.call("Runtime.evaluate", settle).await?;
        let measure = json!({ "expression": MEASURE, "returnByValue": true });
        let measured = self.call("Runtime.evaluate", measure).await?;
        let height = measured["result"]["value"].as_f64();
        let height = height.ok_or(PageError::Unexpected("Runtime.evaluate"))?;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a height, which saturates"
        )]
        Ok(height.max(0.0).ceil() as u32)
    }

    /// The top `height` pixels of the page, as PNG in base64.
    pub async fn screenshot(&mut self, width: u32, height: u32) -> Result<String, PageError> {
        let method = "Page.captureScreenshot";
        let clip = json!({ "x": 0, "y": 0, "width": width, "height": height, "scale": 1 });
        let asked = json!({ "format": "png", "captureBeyondViewport": true, "clip": clip });
        let taken = self.call(method, asked).await?;
        text(&taken, "data", method)
    }

    pub fn console(self) -> Vec<PageMessage> {
        self.connection.forget(&self.session);
        self.console.into_messages()
    }

    pub async fn close(self) {
        self.connection.forget(&self.session);
        let asked = json!({ "targetId": self.target });
        let _ = self
            .connection
            .send(BROWSER, "Target.closeTarget", asked)
            .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_message_is_cut_without_halving_a_character() {
        let long = "a".repeat(501);
        assert_eq!(clip(long), format!("{}…", "a".repeat(500)));
        let fits = "a".repeat(500);
        assert_eq!(clip(fits.clone()), fits);
        let straddling = format!("{}😀", "a".repeat(499));
        assert_eq!(clip(straddling), format!("{}…", "a".repeat(499)));
    }

    #[test]
    fn a_console_reads_as_upstream_has_it() {
        let mut console = Console::default();
        let called = |kind: &str, args: Value| json!({ "type": kind, "args": args });
        console.hear(
            "Runtime.consoleAPICalled",
            &called(
                "assert",
                json!([
                    { "type": "string", "value": "at" },
                    { "type": "object", "description": "Object" },
                    { "type": "boolean", "value": true },
                    { "type": "object", "subtype": "null", "value": null },
                    { "type": "undefined" },
                ]),
            ),
        );
        console.hear("Runtime.consoleAPICalled", &called("startGroup", json!([])));
        console.hear(
            "Runtime.exceptionThrown",
            &json!({ "exceptionDetails": { "text": "Uncaught", "exception": { "type": "object" } } }),
        );
        console.hear(
            "Log.entryAdded",
            &json!({ "entry": { "level": "info", "text": "quiet" } }),
        );
        console.hear(
            "Log.entryAdded",
            &json!({ "entry": { "level": "error", "text": "no", "url": format!("{URL}#x") } }),
        );
        for _ in 0..20 {
            console.hear(
                "Runtime.consoleAPICalled",
                &called("log", json!([{ "type": "string", "value": "more" }])),
            );
        }
        let messages = console.into_messages();
        let read: Vec<(&str, &str)> = messages
            .iter()
            .map(|message| (message.level, message.text.as_str()))
            .collect();
        assert_eq!(read[0], ("error", "at Object true null undefined"));
        assert_eq!(read[1], ("error", "Uncaught"));
        assert_eq!(read[2], ("error", "no page.html#x"));
        assert_eq!(read.len(), 21);
        assert_eq!(
            read[20],
            ("warning", "3 more console messages were omitted.")
        );
    }
}
