//! One page of the drawing browser, over its DevTools pipe
//! (`headlessChrome.ts`). Security-relevant: the request interception here
//! keeps the picture on the agent's page.

use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedReceiver;

use crate::cdp::{BROWSER, CdpError, Connection, Encoded, Event};

/// An origin that is nowhere: `.localhost` is a secure context, and only this
/// browser is ever asked for it.
const ORIGIN: &str = "http://t3-page.localhost";
const URL: &str = "http://t3-page.localhost/page.html";
const VIEWPORT_HEIGHT: u32 = 800;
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
            live: None,
            dropped: None,
            app: false,
            left: false,
        };
        // So that a tab that crashes says so (`Inspector.targetCrashed`).
        page.call("Inspector.enable", json!({})).await?;
        page.call("Page.enable", json!({})).await?;
        page.call("Runtime.enable", json!({})).await?;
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
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
