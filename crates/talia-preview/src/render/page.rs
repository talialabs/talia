//! One page of the drawing browser, over its DevTools pipe
//! (`headlessChrome.ts`). Security-relevant: the request interception here
//! keeps the picture on the agent's page.

use std::borrow::Cow;

use serde_json::{Value, json};
use talia_kernel::PageMessage;
use tokio::sync::mpsc::UnboundedReceiver;

use crate::cdp::{BROWSER, CdpError, Connection, Encoded, Event};

/// An origin that is nowhere: `.localhost` is a secure context, and only this
/// browser is ever asked for it.
const ORIGIN: &str = "http://t3-page.localhost";
const URL: &str = "http://t3-page.localhost/page.html";
const NAME: &str = "page.html";
const VIEWPORT_HEIGHT: u32 = 800;
const CONSOLE_MESSAGES: usize = 20;
/// In UTF-16 units.
const MESSAGE_LENGTH: usize = 500;
/// How much of what a page logs is looked at. A page can log hundreds of
/// megabytes; this is more than [`MESSAGE_LENGTH`] needs, even where the
/// page's address is in it and gets shorter.
const LOOKED_AT: usize = 8 * 1024;
/// How often a tab is given the page. A script can ask for it without end, and
/// each answer waits in this process until the browser has read it.
const ANSWERS: usize = 32;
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

/// The first [`LOOKED_AT`] bytes, without halving a character.
fn start_of(text: &str) -> &str {
    let mut end = LOOKED_AT.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// How a value a page logged reads.
fn logged(value: &Value) -> Cow<'_, str> {
    let text = value["value"].as_str();
    if let Some(text) = text.or_else(|| value["description"].as_str()) {
        return Cow::Borrowed(start_of(text));
    }
    match value.get("value") {
        Some(other) => Cow::Owned(other.to_string()),
        None => Cow::Borrowed(start_of(value["type"].as_str().unwrap_or_default())),
    }
}

/// What a page said, not yet put together.
enum Words<'a> {
    /// The arguments of one call of the console.
    Logged(&'a [Value]),
    Thrown(&'a str),
    /// An entry of the browser's log, and the address it is about.
    Entry(&'a str, &'a str),
}

impl Words<'_> {
    /// Put together as far as [`LOOKED_AT`] reaches, or a little further.
    fn put_together(&self) -> String {
        match *self {
            Self::Logged(values) => {
                let mut text = String::new();
                for (at, value) in values.iter().enumerate() {
                    if text.len() >= LOOKED_AT {
                        break;
                    }
                    if at > 0 {
                        text.push(' ');
                    }
                    text.push_str(&logged(value));
                }
                text
            }
            Self::Thrown(text) => start_of(text).to_owned(),
            Self::Entry(text, "") => start_of(text).to_owned(),
            Self::Entry(text, url) => format!("{} {}", start_of(text), start_of(url)),
        }
    }
}

/// What an event of the console, the runtime or the browser's log says.
fn said<'a>(method: &str, params: &'a Value) -> Option<(&'static str, Words<'a>)> {
    match method {
        "Runtime.consoleAPICalled" => {
            let level = match params["type"].as_str()? {
                "log" | "debug" | "dir" | "dirxml" | "table" | "trace" => "log",
                "info" => "info",
                "warning" => "warning",
                "error" | "assert" => "error",
                _ => return None,
            };
            Some((level, Words::Logged(params["args"].as_array()?)))
        }
        "Runtime.exceptionThrown" => {
            let details = &params["exceptionDetails"];
            let thrown = details["exception"]["description"].as_str();
            let text = thrown.or(details["text"].as_str())?;
            Some(("error", Words::Thrown(text)))
        }
        "Log.entryAdded" => {
            let entry = &params["entry"];
            let level = match entry["level"].as_str()? {
                "error" => "error",
                "warning" => "warning",
                _ => return None,
            };
            let text = entry["text"].as_str()?;
            let url = entry["url"].as_str().unwrap_or_default();
            Some((level, Words::Entry(text, url)))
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
        let Some((level, words)) = said(method, params) else {
            return;
        };
        if self.messages.len() >= CONSOLE_MESSAGES {
            self.omitted += 1;
            return;
        }
        let text = clip(words.put_together().replace(URL, NAME));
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
    body: Encoded,
    /// How often the page was given to this tab.
    answered: usize,
    loaded: bool,
    console: Console,
}

impl Page {
    pub async fn open(
        connection: &Connection,
        context: &str,
        body: Encoded,
        width: u32,
        scale: u32,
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
            answered: 0,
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
        // Before the page's own scripts, in every frame of the page's own
        // process.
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
                "deviceScaleFactor": scale, "mobile": false,
            }),
        )
        .await?;
        Ok(page)
    }

    /// The page itself is served, [`ANSWERS`] times at most; other sites may
    /// fill frames, which the proxy and Chrome's own checks confine; the main
    /// frame goes nowhere else.
    fn paused(&mut self, params: &Value) {
        let Some(request) = params["requestId"].as_str() else {
            return;
        };
        let url = params["request"]["url"].as_str().unwrap_or_default();
        let url = url.split('#').next().unwrap_or_default();
        if url == URL && self.answered < ANSWERS {
            self.answered += 1;
            let header = json!({ "name": "Content-Type", "value": "text/html; charset=utf-8" });
            let asked = json!({
                "requestId": request, "responseCode": 200, "responseHeaders": [header],
            });
            let (session, method) = (&self.session, "Fetch.fulfillRequest");
            // Sent at once; nothing to learn from the answer.
            drop(
                self.connection
                    .send_sharing(session, method, asked, "body", &self.body),
            );
            return;
        }
        let (method, asked) = {
            let frame = params["frameId"].as_str();
            let other_site_in_a_frame = url != URL
                && params["resourceType"] == "Document"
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

    /// `height` pixels of the page from `y` down, as PNG in base64.
    pub async fn screenshot(
        &mut self,
        width: u32,
        y: u32,
        height: u32,
    ) -> Result<String, PageError> {
        let method = "Page.captureScreenshot";
        let clip = json!({ "x": 0, "y": y, "width": width, "height": height, "scale": 1 });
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

    #[test]
    fn little_of_a_huge_argument_is_looked_at() {
        let huge = "é".repeat(1 << 20);
        let many = vec![json!({ "type": "string", "value": "" }); 100_000];
        for args in [
            json!([{ "type": "string", "value": huge }]),
            Value::from(many),
        ] {
            let params = json!({ "type": "log", "args": args });
            let (_, words) = said("Runtime.consoleAPICalled", &params).unwrap();
            assert!(words.put_together().len() <= 2 * LOOKED_AT);
        }
        // What shows is as if all of it had been looked at.
        let addresses = URL.repeat(1000);
        let mut console = Console::default();
        console.hear(
            "Runtime.consoleAPICalled",
            &json!({ "type": "log", "args": [{ "type": "string", "value": addresses }] }),
        );
        assert_eq!(console.into_messages()[0].text, clip(NAME.repeat(1000)));
    }
}
