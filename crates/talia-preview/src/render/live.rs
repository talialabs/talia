//! `GET /api/talia/page-live`: talia's own, upstream has no such route. A client that cannot draw
//! HTML itself (the native app) looks at a shown page as it runs: the pictures of a throwaway
//! browser go to it, and its pointer and keys come back. Security-relevant.
//!
//! The browser is the one that draws the page's picture ([`super`]), with all that it keeps out:
//! no file of this machine, no address of it or of its networks, no profile. The page is named
//! by its thread and id and never given by the caller. It stands in the sandbox the web app's
//! frame gives it, stays where it is (every navigation of its own frame is refused), and can show
//! no dialog, take no file, save nothing and open no window.
//!
//! `?thread=..&page=..&width=..&height=..&scale=1|2&appearance=light|dark[&background=rrggbb]`
//!
//! With `&app=1` the page is the document of an MCP app. It is served as the web app's server
//! serves it (the theme and cookie scripts; the policy the server declared is already in the
//! document), and `window.parent` is a host of this route's: an `app` message carries what the app
//! posted there to the viewer, and one from the viewer is dispatched to the app as its parent's.
//! What the app may ask for is decided by the viewer, and by the server where it is asked.
//!
//! The protocol is the preview stream's: a binary message is a JPEG, which the viewer answers
//! with `{"type":"ack"}`; `mouse`, `wheel`, `key`, `text` and `selectMenu` messages come in. Out go
//! `viewport`, `selectMenu`, `selectMenuClosed`, `clipboard` and `unavailable`, and three of this
//! route's own: `link` (a person pressed a link to the web), `chain` (a scroll nothing in the
//! page took) and `cursor`. A `size` message from the viewer (`width`, `height`) gives the page
//! another size.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{FromRequestParts as _, Request};
use axum::http::StatusCode;
use axum::response::{IntoResponse as _, Response};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use talia_auth::TicketUse;
use talia_prims::timeout;
use tokio::sync::Semaphore;

use super::page::{self, Page, PageError};
use super::picture_route::{Unread, WIDTHS, Wanted, read, wanted};
use super::{Drawing, Renderer};
use crate::browser::viewer::{
    CHOOSE_SELECT_OPTION, GUARD_SELECT, OFFER_SELECT_MENU, SELECT_LABEL_LIMIT, SELECT_OPTION_LIMIT,
    editing_command, modifiers, number, select_menu_message,
};
use crate::cdp::{Encoded, Event};
use crate::feature::{Services, Shared};

pub(crate) const PATH: &str = "/api/talia/page-live";

const SCRIPT: &str = include_str!("../../data/live_page.js");
const BINDING: &str = "taliaLive";
const APP_SCRIPT: &str = include_str!("../../data/live_app.js");
const APP_BINDING: &str = "taliaApp";
/// The longest message of an app's that is passed on; the viewer's own limit is lower.
const MOST_SAID: usize = 1 << 20;
/// An app that says more than this in [`SAYING`] is closed.
const MOST_SAYINGS: u32 = 600;
const MOST_SAID_BYTES: usize = 8 << 20;
const SAYING: Duration = Duration::from_secs(10);
/// What the viewer may send: a page's input is small, a tool's result for an app is not.
const MOST_HEARD: (usize, usize) = (1 << 20, 8 << 20);
/// The tallest page that is run. A taller one stays a picture.
const HEIGHTS: (u32, u32) = (80, 4000);
/// How many pages are run at once, for everybody.
const SESSIONS: usize = 3;
/// A page nobody has touched for this long is closed.
const IDLE: Duration = Duration::from_secs(5 * 60);
/// And any page after this long.
const LONGEST: Duration = Duration::from_secs(30 * 60);
/// No more than about 30 pictures a second.
const FRAME_INTERVAL: Duration = Duration::from_millis(33);
const QUALITY: u32 = 80;
/// How long the page has to take one thing a person did.
const ANSWER: Duration = Duration::from_secs(5);
const SENDING: Duration = Duration::from_secs(10);
/// What a page may make the viewer hold.
const MOST_LINK: usize = 4096;
const MOST_COPIED: u32 = 100_000;
const GONE: u16 = 4404;
const OVER: u16 = 4500;

/// The route's state.
#[derive(Clone)]
pub(crate) struct LivePages {
    services: Shared,
    renderer: Arc<Renderer>,
    sessions: Arc<Semaphore>,
}

fn asked(query: &str) -> Option<(Wanted, u32, bool)> {
    let values: HashMap<_, _> = url::form_urlencoded::parse(query.as_bytes()).collect();
    let height = values.get("height")?.parse::<u32>().ok()?;
    let app = values.get("app").is_some_and(|app| app == "1");
    Some((wanted(query)?, height.clamp(HEIGHTS.0, HEIGHTS.1), app))
}

impl LivePages {
    pub fn new(services: Shared, renderer: Arc<Renderer>) -> Self {
        Self {
            services,
            renderer,
            sessions: Arc::new(Semaphore::new(SESSIONS)),
        }
    }

    pub async fn serve(self, request: Request) -> Response {
        let services = self.services.get();
        let (mut parts, _) = request.into_parts();
        let session = services
            .auth
            .authenticate_upgrade(&parts, TicketUse::Media)
            .await;
        let session = match session {
            Ok(session) => session,
            Err(refusal) => return refusal,
        };
        if !session.has_scope("orchestration:read") {
            return StatusCode::FORBIDDEN.into_response();
        }
        let Some(asked) = asked(parts.uri.query().unwrap_or_default()) else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        let connection = services.auth.watched(&session).await;
        let upgrade = match WebSocketUpgrade::from_request_parts(&mut parts, &()).await {
            Ok(upgrade) => upgrade.max_message_size(match asked.2 {
                false => MOST_HEARD.0,
                true => MOST_HEARD.1,
            }),
            Err(refusal) => return refusal.into_response(),
        };
        upgrade.on_upgrade(move |socket| async move {
            let services = self.services.get();
            let stopping = services.stopping.clone();
            let mut socket = socket;
            let ran = self.run(services, &mut socket, asked);
            let end = tokio::select! {
                end = ran => end,
                () = stopping.cancelled() => End::Closed,
                () = connection.ended.cancelled() => End::Closed,
            };
            let (code, reason) = match end {
                End::Closed => (1000, String::new()),
                End::Gone => (GONE, String::new()),
                End::Over(why) => {
                    let said = json!({ "type": "unavailable", "message": why });
                    say(services, &mut socket, &said).await;
                    (OVER, why)
                }
            };
            // A close reason holds no more than 123 bytes.
            let mut reason = reason;
            while reason.len() > 123 {
                reason.pop();
            }
            let frame = CloseFrame {
                code,
                reason: reason.into(),
            };
            let closing = socket.send(Message::Close(Some(frame)));
            let _ = timeout(&*services.clock, ANSWER, closing).await;
        })
    }

    /// The browser lives as long as this call: dropping it kills the browser.
    async fn run(
        &self,
        services: &Services,
        socket: &mut WebSocket,
        (wanted, height, app): (Wanted, u32, bool),
    ) -> End {
        let Ok(_place) = self.sessions.try_acquire() else {
            return End::Over("This server is busy with other pages somebody looks at.".to_owned());
        };
        let path = services.state_dir.join("attachments").join(&wanted.file);
        let mut html = match tokio::task::spawn_blocking(move || read(&path)).await {
            Ok(Ok(html)) => html,
            Ok(Err(Unread::Large)) => return End::Over("The page is too large.".to_owned()),
            _ => return End::Gone,
        };
        // Looking at a page never starts a download of 130 MB.
        let Some(executable) = services.browser.installer().installed() else {
            return End::Over("This server has no browser to run pages with yet.".to_owned());
        };
        let secret = app.then(|| services.uuids.v4().to_string());
        if app {
            if html.len() as u64 > talia_web::mcp_app::MAX_STORED {
                return End::Over("The app is too large.".to_owned());
            }
            html = talia_web::mcp_app::page(html.strip_prefix('\u{feff}').unwrap_or(&html));
        } else if let Some(hex) = &wanted.background {
            html.push_str("<style>:root{--background:#");
            html.push_str(hex);
            html.push_str("!important}</style>");
        }
        let drawing = match self.renderer.start(&executable).await {
            Ok(drawing) => drawing,
            Err(failure) => return End::Over(failure.to_string()),
        };
        let size = (wanted.width, height, wanted.scale, wanted.light);
        let opened = timeout(&*services.clock, super::CAPTURE_LIMIT, async {
            open(&drawing, &html, size, secret.as_deref()).await
        });
        let end = match opened.await {
            Some(Ok(page)) => {
                drop(html);
                let mut viewer = Viewer {
                    services,
                    socket,
                    page,
                    size,
                    secret,
                    said: (Duration::ZERO, 0, 0),
                    pending: None,
                    unanswered: false,
                    last: Vec::new(),
                    to_ack: None,
                    select_press: None,
                    select_menu: None,
                };
                viewer.watch().await
            }
            _ => End::Over("The page could not be opened.".to_owned()),
        };
        drawing.finish().await;
        end
    }
}

/// Width, height, pixels to a point, and whether it is light.
type Size = (u32, u32, u32, bool);

async fn open(
    drawing: &Drawing,
    html: &str,
    (width, height, scale, light): Size,
    app: Option<&str>,
) -> Result<Page, PageError> {
    let connection = &drawing.browser.connection;
    let context = page::context(connection).await?;
    let body = Encoded::of(html.as_bytes());
    let appearance = if light { "light" } else { "dark" };
    let mut shown = Page::open(connection, &context, body, width, scale, appearance).await?;
    shown.watched(SCRIPT, BINDING).await?;
    if let Some(secret) = app {
        let script = APP_SCRIPT.replacen("__SECRET__", secret, 1);
        shown.bound(&script, APP_BINDING).await?;
    }
    let metrics = json!({
        "width": width, "height": height, "deviceScaleFactor": scale, "mobile": false,
    });
    shown
        .call("Emulation.setDeviceMetricsOverride", metrics)
        .await?;
    shown.load("").await?;
    Ok(shown)
}

enum End {
    /// The viewer left, or the server is stopping.
    Closed,
    Gone,
    /// Not to be tried again by itself, with why.
    Over(String),
}

async fn say(services: &Services, socket: &mut WebSocket, value: &Value) -> bool {
    let message = Message::text(talia_json::stringify(value));
    let sending = socket.send(message);
    matches!(
        timeout(&*services.clock, SENDING, sending).await,
        Some(Ok(()))
    )
}

struct Viewer<'a> {
    services: &'a Services,
    socket: &'a mut WebSocket,
    page: Page,
    size: Size,
    /// For an app: what its host's messages begin with.
    secret: Option<String>,
    /// Since when, how many messages the app has posted, and of how many bytes.
    said: (Duration, u32, usize),
    /// The newest picture, while the viewer has not answered the one before.
    pending: Option<Vec<u8>>,
    unanswered: bool,
    last: Vec<u8>,
    /// The browser's number of a picture it has not been answered for, and when to.
    to_ack: Option<(i64, Duration)>,
    select_press: Option<String>,
    /// The id of the menu offered and the list it is of.
    select_menu: Option<(String, String)>,
}

impl Viewer<'_> {
    async fn watch(&mut self) -> End {
        let (width, height, _, _) = self.size;
        let shown = json!({ "type": "viewport", "width": width, "height": height });
        if !say(self.services, self.socket, &shown).await {
            return End::Closed;
        }
        // An idle page does not paint for a new screencast.
        let first = self
            .page
            .call(
                "Page.captureScreenshot",
                json!({ "format": "jpeg", "quality": QUALITY }),
            )
            .await;
        if let Some(data) = first
            .ok()
            .and_then(|shot| STANDARD.decode(shot["data"].as_str()?).ok())
        {
            self.pending = Some(data);
        }
        if self.cast().await.is_err() {
            return End::Over("The page could not be shown.".to_owned());
        }
        let clock = Arc::clone(&self.services.clock);
        let begun = clock.monotonic();
        let mut touched = begun;
        loop {
            if let Some(end) = self.heard().await {
                return end;
            }
            if !self.flush().await {
                return End::Closed;
            }
            let now = clock.monotonic();
            if now.saturating_sub(touched) >= IDLE || now.saturating_sub(begun) >= LONGEST {
                return End::Over("The page was closed after a while.".to_owned());
            }
            let end = (touched + IDLE).min(begun + LONGEST);
            let due = self.to_ack.map_or(end, |(_, at)| at.min(end));
            tokio::select! {
                message = self.socket.recv() => {
                    let text = match message {
                        Some(Ok(Message::Text(text))) => text,
                        Some(Ok(Message::Close(_)) | Err(_)) | None => return End::Closed,
                        Some(Ok(_)) => continue,
                    };
                    let Ok(message) = serde_json::from_str::<Value>(&text) else {
                        continue;
                    };
                    if message["type"] == "ack" {
                        self.unanswered = false;
                        continue;
                    }
                    touched = clock.monotonic();
                    let input = self.input(&message);
                    match timeout(&*clock, ANSWER, input).await {
                        Some(Ok(())) => {}
                        Some(Err(PageError::Gone)) => {
                            return End::Over("The browser stopped.".to_owned());
                        }
                        Some(Err(_)) => {}
                        None => return End::Over("The page stopped answering.".to_owned()),
                    }
                }
                alive = self.page.attend() => if !alive {
                    return End::Over("The browser stopped.".to_owned());
                },
                () = clock.sleep(due.saturating_sub(now)) => {
                    if let Some((ack, at)) = self.to_ack
                        && at <= clock.monotonic()
                    {
                        self.to_ack = None;
                        let answered = json!({ "sessionId": ack });
                        let acked = self.page.call("Page.screencastFrameAck", answered);
                        if timeout(&*clock, ANSWER, acked).await.is_none() {
                            return End::Over("The page stopped answering.".to_owned());
                        }
                    }
                }
            }
        }
    }

    async fn cast(&mut self) -> Result<(), PageError> {
        let (width, height, scale, _) = self.size;
        let cast = json!({
            "format": "jpeg",
            "quality": QUALITY,
            "maxWidth": width * scale,
            "maxHeight": height * scale,
        });
        self.page.call("Page.startScreencast", cast).await?;
        Ok(())
    }

    async fn resize(&mut self, message: &Value) -> Result<(), PageError> {
        let side = |key: &str, (least, most): (u32, u32)| {
            let said = message[key].as_u64().and_then(|n| u32::try_from(n).ok());
            said.map(|n| n.clamp(least, most))
        };
        let (width, height, scale, light) = self.size;
        let new = (
            side("width", WIDTHS).unwrap_or(width),
            side("height", HEIGHTS).unwrap_or(height),
        );
        if new == (width, height) {
            return Ok(());
        }
        self.size = (new.0, new.1, scale, light);
        let metrics = json!({
            "width": new.0, "height": new.1, "deviceScaleFactor": scale, "mobile": false,
        });
        self.page
            .call("Emulation.setDeviceMetricsOverride", metrics)
            .await?;
        self.page.call("Page.stopScreencast", json!({})).await?;
        self.cast().await
    }

    /// What an app posted to its parent, if it is its host's to pass on.
    fn posted(&mut self, payload: &str) -> Result<Option<Value>, End> {
        let now = self.services.clock.monotonic();
        if now.saturating_sub(self.said.0) >= SAYING {
            self.said = (now, 0, 0);
        }
        self.said.1 += 1;
        self.said.2 = self.said.2.saturating_add(payload.len());
        if self.said.1 > MOST_SAYINGS || self.said.2 > MOST_SAID_BYTES {
            return Err(End::Over("The app sends too much.".to_owned()));
        }
        let secret = self.secret.as_deref();
        let data = secret
            .and_then(|secret| payload.strip_prefix(secret))
            .filter(|data| data.len() <= MOST_SAID)
            .and_then(|data| serde_json::from_str::<Value>(data).ok());
        Ok(data.map(|data| json!({ "type": "app", "data": data })))
    }

    /// Takes what the page and the browser said. An end when that was too much, or the viewer
    /// cannot be told.
    async fn heard(&mut self) -> Option<End> {
        for Event { method, params } in self.page.said_to_viewer() {
            match method.as_str() {
                "Page.screencastFrame" => {
                    if let Some(ack) = params["sessionId"].as_i64() {
                        let at = self.services.clock.monotonic() + FRAME_INTERVAL;
                        self.to_ack = Some((ack, at));
                    }
                    let data = params["data"].as_str().unwrap_or_default();
                    if let Ok(data) = STANDARD.decode(data)
                        && data != self.last
                    {
                        self.pending = Some(data);
                    }
                }
                "Runtime.bindingCalled" if params["name"] == BINDING => {
                    let Some(said) = params["payload"].as_str().and_then(from_page) else {
                        continue;
                    };
                    if !say(self.services, self.socket, &said).await {
                        return Some(End::Closed);
                    }
                }
                "Runtime.bindingCalled" if params["name"] == APP_BINDING => {
                    let payload = params["payload"].as_str().unwrap_or_default();
                    match self.posted(payload) {
                        Ok(Some(said)) => {
                            if !say(self.services, self.socket, &said).await {
                                return Some(End::Closed);
                            }
                        }
                        Ok(None) => {}
                        Err(end) => return Some(end),
                    }
                }
                _ => {}
            }
        }
        None
    }

    async fn flush(&mut self) -> bool {
        if self.unanswered {
            return true;
        }
        let Some(data) = self.pending.take() else {
            return true;
        };
        self.last.clone_from(&data);
        self.unanswered = true;
        let sending = self.socket.send(Message::Binary(Bytes::from(data)));
        matches!(
            timeout(&*self.services.clock, SENDING, sending).await,
            Some(Ok(()))
        )
    }

    async fn input(&mut self, message: &Value) -> Result<(), PageError> {
        match message["type"].as_str().unwrap_or_default() {
            "mouse" => self.mouse(message).await,
            "wheel" => {
                self.withdraw_menu().await;
                let wheel = json!({
                    "type": "mouseWheel",
                    "x": number(&message["x"], 0.0),
                    "y": number(&message["y"], 0.0),
                    "deltaX": number(&message["deltaX"], 0.0),
                    "deltaY": number(&message["deltaY"], 0.0),
                    "modifiers": modifiers(message),
                });
                self.page.call("Input.dispatchMouseEvent", wheel).await?;
                Ok(())
            }
            "key" => self.key(message).await,
            "text" => {
                if let Some(text) = message["text"].as_str().filter(|t| !t.is_empty()) {
                    let text: String = text.chars().take(10_000).collect();
                    let text = json!({ "text": text });
                    self.page.call("Input.insertText", text).await?;
                }
                Ok(())
            }
            "selectMenu" => self.choose(message).await,
            "size" => self.resize(message).await,
            "app" if self.secret.is_some() => {
                // Text into text: nothing of the message is read as script.
                let data = talia_json::stringify(&message["data"]);
                let data = talia_json::stringify(&Value::String(data));
                let expression = format!(
                    "(()=>{{const said=new MessageEvent('message',{{data:JSON.parse({data})}});\
                     Object.defineProperty(said,'source',{{value:window.parent}});\
                     window.dispatchEvent(said)}})()"
                );
                let told = json!({ "expression": expression });
                self.page.call("Runtime.evaluate", told).await?;
                Ok(())
            }
            _ => Ok(()),
        }
    }

    async fn mouse(&mut self, message: &Value) -> Result<(), PageError> {
        let action = message["action"].as_str().unwrap_or_default();
        let kind = match action {
            "down" => "mousePressed",
            "up" => "mouseReleased",
            _ => "mouseMoved",
        };
        let button = match message["button"].as_str().unwrap_or_default() {
            button @ ("left" | "middle" | "right") => button,
            _ => "none",
        };
        let (x, y) = (number(&message["x"], 0.0), number(&message["y"], 0.0));
        let clicks = if kind == "mouseMoved" { 0.0 } else { 1.0 };
        let left = button == "left";
        let mut guarded = None;
        if left && action == "down" {
            self.withdraw_menu().await;
            // The list of a `<select>` is drawn outside the page, where no picture shows it.
            let guard = format!("({GUARD_SELECT})({x}, {y}, {SELECT_OPTION_LIMIT})");
            let guard = json!({ "expression": guard });
            let found = self.page.call("Runtime.evaluate", guard).await?;
            if found["exceptionDetails"].is_null() {
                guarded = found["result"]["objectId"].as_str().map(str::to_owned);
            }
            self.select_press.clone_from(&guarded);
        }
        let event = json!({
            "type": kind,
            "x": x,
            "y": y,
            "button": button,
            "buttons": number(&message["buttons"], 0.0),
            "clickCount": number(&message["clickCount"], clicks),
            "modifiers": modifiers(message),
        });
        let sent = self.page.call("Input.dispatchMouseEvent", event).await;
        if let Some(object) = guarded {
            let stop = json!({
                "objectId": object,
                "functionDeclaration": "function () { this.stop(); }",
            });
            let _ = self.page.call("Runtime.callFunctionOn", stop).await;
        }
        sent?;
        if left
            && action == "up"
            && let Some(object) = self.select_press.take()
        {
            self.offer_menu(object).await?;
        }
        Ok(())
    }

    async fn offer_menu(&mut self, object: String) -> Result<(), PageError> {
        let describe = json!({
            "objectId": object,
            "functionDeclaration": OFFER_SELECT_MENU,
            "arguments": [
                { "value": SELECT_LABEL_LIMIT },
                { "value": SELECT_OPTION_LIMIT },
            ],
            "returnByValue": true,
        });
        let described = self.page.call("Runtime.callFunctionOn", describe).await?;
        let id = self.services.uuids.v4();
        let Some(menu) = select_menu_message(&id, &described["result"]["value"]) else {
            return Ok(());
        };
        self.select_menu = Some((id, object));
        say(self.services, self.socket, &menu).await;
        Ok(())
    }

    async fn choose(&mut self, message: &Value) -> Result<(), PageError> {
        let offered = self.select_menu.as_ref().is_some_and(|(id, _)| {
            message["id"].as_str() == Some(id) && message["index"].is_number()
        });
        if !offered {
            return Ok(());
        }
        let Some((_, object)) = self.select_menu.take() else {
            return Ok(());
        };
        let choose = json!({
            "objectId": object,
            "functionDeclaration": CHOOSE_SELECT_OPTION,
            "arguments": [{ "value": message["index"] }],
            "userGesture": true,
        });
        self.page.call("Runtime.callFunctionOn", choose).await?;
        Ok(())
    }

    async fn withdraw_menu(&mut self) {
        if let Some((id, _)) = self.select_menu.take() {
            let closed = json!({ "type": "selectMenuClosed", "id": id });
            say(self.services, self.socket, &closed).await;
        }
    }

    async fn key(&mut self, message: &Value) -> Result<(), PageError> {
        let key = message["key"].as_str().unwrap_or_default();
        let code = message["code"].as_str().unwrap_or_default();
        let modifiers = modifiers(message);
        if message["action"] == "up" {
            let up = json!({ "type": "keyUp", "key": key, "code": code, "modifiers": modifiers });
            self.page.call("Input.dispatchKeyEvent", up).await?;
            return Ok(());
        }
        let text = message["text"].as_str().filter(|t| !t.is_empty());
        let mut down = json!({
            "type": if text.is_some() { "keyDown" } else { "rawKeyDown" },
            "key": key,
            "code": code,
            "modifiers": modifiers,
            "windowsVirtualKeyCode": message["keyCode"].as_u64().unwrap_or(0),
        });
        if let Some(text) = text {
            down["text"] = text.into();
            down["unmodifiedText"] = text.into();
        }
        let command = editing_command(key, modifiers);
        if let Some(command) = command {
            down["commands"] = json!([command]);
        }
        // What is selected goes to the viewer's clipboard: theirs is the one they paste from.
        if matches!(command, Some("copy" | "cut")) {
            let read = format!(
                "(() => {{ const at = document.activeElement; const field = at && typeof at.selectionStart === 'number' ? at.value.slice(at.selectionStart, at.selectionEnd) : ''; return String(field || getSelection()).slice(0, {MOST_COPIED}); }})()"
            );
            let read = json!({ "expression": read, "returnByValue": true });
            let copied = self.page.call("Runtime.evaluate", read).await?;
            if let Some(text) = copied["result"]["value"].as_str().filter(|t| !t.is_empty()) {
                let said = json!({ "type": "clipboard", "text": text });
                say(self.services, self.socket, &said).await;
            }
        }
        self.page.call("Input.dispatchKeyEvent", down).await?;
        Ok(())
    }
}

/// What the page's own script of this server told: a link, a scroll or a cursor, and nothing else.
fn from_page(payload: &str) -> Option<Value> {
    if payload.len() > 2 * MOST_LINK {
        return None;
    }
    let said: Value = serde_json::from_str(payload).ok()?;
    match said["t"].as_str()? {
        "link" => {
            let url = said["url"].as_str()?;
            let web = url.starts_with("http://") || url.starts_with("https://");
            (web && url.len() <= MOST_LINK)
                .then(|| json!({ "type": "link", "url": url, "held": said["held"] == true }))
        }
        "chain" => Some(json!({ "type": "chain", "dy": said["dy"].as_f64()? })),
        "cursor" => {
            let cursor = said["cursor"].as_str()?;
            (cursor.len() <= 32).then(|| json!({ "type": "cursor", "cursor": cursor }))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UUID: &str = "0f8fad5b-d9cb-469f-a165-70867728950e";

    #[test]
    fn the_height_is_named_and_brought_into_the_limits() {
        let query = |more: &str| {
            let all =
                format!("thread=t&page=t-{UUID}-html&width=500&scale=2&appearance=dark{more}");
            asked(&all).map(|(_, height, _)| height)
        };
        assert_eq!(query("&height=300"), Some(300));
        assert_eq!(query("&height=1"), Some(80));
        assert_eq!(query("&height=999999"), Some(4000));
        assert_eq!(query(""), None);
    }

    #[test]
    fn only_links_to_the_web_scrolls_and_cursors_come_from_the_page() {
        let told = |payload: &str| from_page(payload).map(|value| value.to_string());
        assert!(told(r#"{"t":"link","url":"https://example.org/a"}"#).is_some());
        for url in [
            "javascript:alert(1)",
            "file:///etc/passwd",
            "data:text/html,x",
        ] {
            assert_eq!(told(&format!(r#"{{"t":"link","url":"{url}"}}"#)), None);
        }
        let long = "a".repeat(9000);
        assert_eq!(
            told(&format!(r#"{{"t":"link","url":"https://{long}"}}"#)),
            None
        );
        assert!(told(r#"{"t":"chain","dy":-4}"#).is_some());
        assert_eq!(told(r#"{"t":"other"}"#), None);
        assert_eq!(told("no"), None);
    }
}
