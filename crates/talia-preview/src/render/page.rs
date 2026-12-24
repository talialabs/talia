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
/// Images and frames marked lazy far down a tall page are never scrolled to in a picture, so they
/// are fetched at once. One that does not come holds the picture back no longer than this.
const WAKE_LAZY: &str = "(() => { const lazy = [...document.querySelectorAll('img[loading=lazy],iframe[loading=lazy]')]; for (const one of lazy) one.loading = 'eager'; const images = lazy.filter((one) => one.tagName === 'IMG'); return Promise.race([Promise.all(images.map((one) => one.decode().catch(() => {}))), new Promise((done) => setTimeout(done, 5000))]).then(() => true); })()";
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
    #[error("the page crashed")]
    Crashed,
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

/// How many messages of a page's wait for a viewer, and how large together.
const MOST_WAITING: usize = 64;
const MOST_WAITING_BYTES: usize = 8 << 20;

pub(super) struct Page {
    connection: Connection,
    target: String,
    session: String,
    events: UnboundedReceiver<Event>,
    body: Encoded,
    /// How often the page was given to this tab.
    answered: usize,
    loaded: bool,
    /// The tab's renderer died: no load and no answer of the page is coming.
    crashed: bool,
    console: Console,
    /// Somebody looks at this page as it runs: what it says to them is kept here.
    live: Option<Vec<Event>>,
    dropped: Option<String>,
    /// An app: its document is given once, and whoever asks for another has left it.
    app: bool,
    left: bool,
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
            crashed: false,
            console: Console::default(),
            live: None,
            dropped: None,
            app: false,
            left: false,
        };
        // So that a tab that crashes says so (`Inspector.targetCrashed`).
        page.call("Inspector.enable", json!({})).await?;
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
        let main = params["frameId"].as_str() == Some(self.target.as_str());
        let again = self.app && main && self.answered > 0 && params["resourceType"] == "Document";
        self.left |= again;
        if url == URL && self.answered < ANSWERS && !again {
            self.answered += 1;
            let mut headers =
                vec![json!({ "name": "Content-Type", "value": "text/html; charset=utf-8" })];
            if self.live.is_some() {
                // What the web app's frame allows, and no more (`HtmlRenderDocument`).
                headers.push(json!({
                    "name": "Content-Security-Policy", "value": "sandbox allow-scripts allow-forms",
                }));
            }
            let asked = json!({
                "requestId": request, "responseCode": 200, "responseHeaders": headers,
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
                // A page somebody looks at stays where it is; `AccessDenied` would put the
                // browser's own error page in its place.
                let reason = if self.live.is_some() {
                    "Aborted"
                } else {
                    "AccessDenied"
                };
                (
                    "Fetch.failRequest",
                    json!({ "requestId": request, "errorReason": reason }),
                )
            }
        };
        // Sent at once; nothing to learn from the answer.
        drop(self.connection.send(&self.session, method, asked));
    }

    fn heard(&mut self, event: &Event) {
        match event.method.as_str() {
            "Page.loadEventFired" => self.loaded = true,
            "Inspector.targetCrashed" => self.crashed = true,
            "Fetch.requestPaused" => self.paused(&event.params),
            // The web app's frame may show no dialog, so each is turned down at once.
            "Page.javascriptDialogOpening" if self.live.is_some() => {
                let no = json!({ "accept": false });
                drop(
                    self.connection
                        .send(&self.session, "Page.handleJavaScriptDialog", no),
                );
            }
            "Page.screencastFrame" | "Runtime.bindingCalled" => self.keep_for_viewer(event),
            method if self.live.is_none() => self.console.hear(method, &event.params),
            _ => {}
        }
    }

    /// What waits for a viewer is little, however fast the page speaks and however slowly the
    /// viewer listens: the newest picture, and so many words.
    fn keep_for_viewer(&mut self, event: &Event) {
        let Some(live) = &mut self.live else {
            return;
        };
        if event.method == "Page.screencastFrame" {
            if let Some(at) = live.iter().position(|one| one.method == event.method) {
                // The browser waits for each picture to be answered, also one nobody sees.
                let old = live.remove(at);
                let answered = json!({ "sessionId": old.params["sessionId"] });
                drop(
                    self.connection
                        .send(&self.session, "Page.screencastFrameAck", answered),
                );
            }
        } else {
            let size = |one: &Event| one.params["payload"].as_str().map_or(0, str::len);
            let words = || live.iter().filter(|one| one.method == event.method);
            if words().count() >= MOST_WAITING
                || words().map(size).sum::<usize>() + size(event) > MOST_WAITING_BYTES
            {
                self.dropped = event.params["name"].as_str().map(str::to_owned);
                return;
            }
        }
        live.push(Event {
            session: String::new(),
            method: event.method.clone(),
            params: event.params.clone(),
        });
    }

    /// An app asked for a document of its own after its first.
    pub fn left(&self) -> bool {
        self.left
    }

    /// The function of a message that was let fall because too many waited.
    pub fn dropped(&mut self) -> Option<String> {
        self.dropped.take()
    }

    /// Before the page is loaded: somebody is going to look at it as it runs. `script` runs
    /// before the page's own, in a world of its own that alone has the function `tell`.
    pub async fn watched(&mut self, script: &str, tell: &str) -> Result<(), PageError> {
        const WORLD: &str = "talia-live";
        self.live = Some(Vec::new());
        // The console is read for agents; here a page that writes much to it would only fill
        // memory. A function of the page's is heard without.
        self.call("Log.disable", json!({})).await?;
        self.call(
            "Runtime.addBinding",
            json!({ "name": tell, "executionContextName": WORLD }),
        )
        .await?;
        self.call(
            "Page.addScriptToEvaluateOnNewDocument",
            json!({ "source": script, "worldName": WORLD, "runImmediately": true }),
        )
        .await?;
        // A file asked for is never given.
        self.call(
            "Page.setInterceptFileChooserDialog",
            json!({ "enabled": true }),
        )
        .await?;
        Ok(())
    }

    /// After [`Page::watched`]: `script` runs before the page's own in the page's world, which
    /// has the function `tell`. Everything that runs there can call it.
    pub async fn bound(&mut self, script: &str, tell: &str) -> Result<(), PageError> {
        self.app = true;
        self.call("Runtime.addBinding", json!({ "name": tell }))
            .await?;
        self.call(
            "Page.addScriptToEvaluateOnNewDocument",
            json!({ "source": script, "runImmediately": true }),
        )
        .await?;
        Ok(())
    }

    /// Waits for the page to say something and attends to it. False when the browser is gone.
    /// Safe to drop while it waits.
    pub async fn attend(&mut self) -> bool {
        let Some(event) = self.events.recv().await else {
            return false;
        };
        self.heard(&event);
        true
    }

    /// The pictures and the words for the viewer that came since this was last asked.
    pub fn said_to_viewer(&mut self) -> Vec<Event> {
        self.live.as_mut().map_or_else(Vec::new, std::mem::take)
    }

    /// One call to the page, attending to what it says meanwhile.
    pub async fn call(&mut self, method: &'static str, params: Value) -> Result<Value, PageError> {
        // A crash already heard (in `attend`, say): no answer of the tab is coming.
        if self.crashed {
            return Err(PageError::Crashed);
        }
        let reply = answer(self.connection.send(&self.session, method, params), method);
        tokio::pin!(reply);
        loop {
            tokio::select! {
                biased;
                Some(event) = self.events.recv() => {
                    self.heard(&event);
                    if self.crashed {
                        return Err(PageError::Crashed);
                    }
                }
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
            if self.crashed {
                return Err(PageError::Crashed);
            }
            let event = self.events.recv().await.ok_or(PageError::Gone)?;
            self.heard(&event);
        }
        self.settle().await?;
        self.measure().await
    }

    /// Fetches what a picture of the whole page would otherwise miss, and gives the height then.
    pub async fn wake_lazy(&mut self) -> Result<u32, PageError> {
        let wake = json!({ "expression": WAKE_LAZY, "awaitPromise": true });
        self.call("Runtime.evaluate", wake).await?;
        self.settle().await?;
        self.measure().await
    }

    async fn settle(&mut self) -> Result<(), PageError> {
        let settle = json!({ "expression": SETTLE, "awaitPromise": true });
        self.call("Runtime.evaluate", settle).await?;
        Ok(())
    }

    async fn measure(&mut self) -> Result<u32, PageError> {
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

    /// A third of a second of the page's own time.
    pub async fn later(&mut self) -> Result<(), PageError> {
        let wait = "new Promise((done) => setTimeout(() => done(true), 300))";
        let wait = json!({ "expression": wait, "awaitPromise": true });
        self.call("Runtime.evaluate", wait).await?;
        Ok(())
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

    /// A browser that answers every call, and whose tab crashes once it is sent to the page.
    async fn crashing_browser(theirs: tokio::io::DuplexStream) -> std::io::Result<()> {
        use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
        let (reader, mut writer) = tokio::io::split(theirs);
        let mut reader = BufReader::new(reader);
        let mut message = Vec::new();
        loop {
            message.clear();
            if reader.read_until(0, &mut message).await? == 0 {
                return Ok(());
            }
            message.pop();
            let Ok(call) = serde_json::from_slice::<Value>(&message) else {
                continue;
            };
            let result = match call["method"].as_str().unwrap_or_default() {
                "Target.createTarget" => json!({ "targetId": "T" }),
                "Target.attachToTarget" => json!({ "sessionId": "S" }),
                "Page.navigate" => json!({ "frameId": "T", "loaderId": "L" }),
                _ => json!({}),
            };
            let mut out = json!({ "id": call["id"], "result": result }).to_string();
            out.push('\0');
            if call["method"] == "Page.navigate" {
                let crashed =
                    json!({ "method": "Inspector.targetCrashed", "sessionId": "S", "params": {} });
                out.push_str(&crashed.to_string());
                out.push('\0');
            }
            writer.write_all(out.as_bytes()).await?;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_picture_of_a_page_whose_tab_crashes_as_it_loads_fails_at_once_as_a_crash() {
        let (ours, theirs) = tokio::io::duplex(1 << 16);
        let (reader, writer) = tokio::io::split(ours);
        let connection = Connection::start(reader, writer);
        tokio::spawn(crashing_browser(theirs));
        let body = Encoded::of(b"<img src='http://127.0.0.1:1/x'>");
        let mut page = Page::open(&connection, "C", body, 400, 1, "dark")
            .await
            .unwrap();
        // Far less than the 20 s a picture is given.
        let loaded = tokio::time::timeout(std::time::Duration::from_secs(1), page.load("")).await;
        let failed = loaded.expect("the load still waits for a tab that crashed");
        assert!(matches!(failed, Err(PageError::Crashed)));
    }

    #[tokio::test(start_paused = true)]
    async fn a_live_page_whose_tab_crashed_fails_its_next_call_at_once_as_a_crash() {
        let (ours, theirs) = tokio::io::duplex(1 << 16);
        let (reader, writer) = tokio::io::split(ours);
        let connection = Connection::start(reader, writer);
        tokio::spawn(crashing_browser(theirs));
        let body = Encoded::of(b"<p>hi</p>");
        let mut page = Page::open(&connection, "C", body, 400, 1, "dark")
            .await
            .unwrap();
        let _ = page.load("").await;
        // The browser would still answer, but a crashed tab is not asked again.
        let called = page
            .call("Runtime.evaluate", json!({ "expression": "1" }))
            .await;
        assert!(matches!(called, Err(PageError::Crashed)));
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
