//! Somebody watching a tab: the pictures it gets and the input it may send
//! (`attachViewer` and `dispatchViewerInput` of `preview/ServerBrowser.ts`).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::motion::Motion;
use super::sign_in::DialogAnswer;
use super::tab::Tab;
use super::text;
use crate::address;
use crate::cdp::{BROWSER, CdpError};
use crate::model::Viewport;
use crate::sessions::Sessions;

/// No more than about 30 pictures a second.
const FRAME_INTERVAL: Duration = Duration::from_millis(33);
/// A page that stopped moving gets a sharp still after this.
const SETTLE: Duration = Duration::from_millis(200);
/// Upstream's limits for the menu of a `<select>`: longer lists keep the
/// browser's own popup, longer labels are cut.
pub(crate) const SELECT_OPTION_LIMIT: usize = 10_000;
pub(crate) const SELECT_LABEL_LIMIT: usize = 150;

/// What goes to a viewer's socket.
#[derive(Debug)]
pub enum Output {
    /// A JPEG. `ack` is Chromium's number for it: it sends no more than a few
    /// pictures that have not been acknowledged.
    Frame {
        data: Vec<u8>,
        ack: Option<i64>,
    },
    Message(Value),
    /// The tab closed.
    Gone,
    /// The tab got a new page, which the viewer is to join.
    Reconnect,
}

#[derive(Default)]
struct State {
    max: (u32, u32),
    paused: bool,
    screencasting: bool,
    /// Keys and buttons held down, to let go of when control is given up.
    keys: BTreeMap<String, (String, String)>,
    buttons: BTreeMap<String, (f64, f64)>,
    /// When the next picture may be asked for, on the clock's monotonic time.
    next_ack: Duration,
    /// Counts live pictures, so a still never follows a newer one.
    live: u64,
    /// Live pictures Chromium has not had an answer for.
    in_flight: u32,
    /// One arrived while another waited, so Chromium may have left the last
    /// change of a burst out.
    may_have_dropped: bool,
    motion: Motion,
    /// The picture sent last.
    last: Vec<u8>,
    /// The context of the world in which an element is being picked, while one is.
    picking: Option<i64>,
    /// The guarded `<select>` under a held left press.
    select_press: Option<String>,
    /// The `<select>` whose options were offered last; only that offer answers.
    select_menu: Option<SelectMenu>,
}

struct SelectMenu {
    id: String,
    object: String,
}

/// The offer as the viewer gets it, of the fields upstream's script gives.
pub(crate) fn select_menu_message(id: &str, menu: &Value) -> Option<Value> {
    let options: Vec<Value> = menu["options"]
        .as_array()?
        .iter()
        .take(SELECT_OPTION_LIMIT)
        .map(|option| {
            let label = option["label"].as_str().unwrap_or_default();
            json!({
                "label": text::cut(label, SELECT_LABEL_LIMIT),
                "disabled": option["disabled"] == true,
            })
        })
        .collect();
    Some(json!({
        "type": "selectMenu",
        "id": id,
        "options": options,
        "selectedIndex": menu["selectedIndex"].as_i64()?,
        "x": menu["x"].as_number()?,
        "y": menu["y"].as_number()?,
        "width": menu["width"].as_number()?,
        "height": menu["height"].as_number()?,
    }))
}

pub struct Viewer {
    pub id: String,
    pub can_operate: bool,
    quality: u32,
    /// The DevTools session of this viewer's screencast and input.
    session: String,
    output: mpsc::UnboundedSender<Output>,
    state: Mutex<State>,
    /// One screencast change at a time.
    casting: tokio::sync::Mutex<()>,
    closed: CancellationToken,
}

/// What a new viewer asks for.
#[derive(Clone, Copy, Debug)]
pub struct Ask {
    pub max_width: u32,
    pub max_height: u32,
    pub quality: u32,
    pub can_operate: bool,
    pub paused: bool,
}

pub(crate) fn number(value: &Value, fallback: f64) -> f64 {
    value.as_f64().filter(|n| n.is_finite()).unwrap_or(fallback)
}

pub(crate) fn modifiers(message: &Value) -> u64 {
    message["modifiers"]
        .as_u64()
        .filter(|m| *m < 16)
        .unwrap_or(0)
}

type Merge = fn(&Value, Value) -> Value;

/// The key under which input may be merged while it waits, as upstream merges
/// it: moves with nothing held, and scrolling one way from one place.
fn merged(message: &Value) -> Option<(String, Merge)> {
    let sign = |name: &str| {
        let value = number(&message[name], 0.0);
        i8::from(value > 0.0) - i8::from(value < 0.0)
    };
    match message["type"].as_str()? {
        "mouse"
            if message["action"] == "move"
                && message["button"] == "none"
                && message["buttons"].as_f64() == Some(0.0) =>
        {
            Some((format!("hover:{}", modifiers(message)), |_, next| next))
        }
        "wheel" => {
            let key = format!(
                "wheel:{}:{}:{}:{}:{}",
                number(&message["x"], 0.0),
                number(&message["y"], 0.0),
                modifiers(message),
                sign("deltaX"),
                sign("deltaY"),
            );
            Some((key, |waiting, mut next| {
                for name in ["deltaX", "deltaY"] {
                    let sum = number(&waiting[name], 0.0) + number(&next[name], 0.0);
                    next[name] = json!(sum);
                }
                next
            }))
        }
        _ => None,
    }
}

/// Linux and headless Chromium need commands for Cmd editing shortcuts and for
/// Ctrl copy and cut.
pub(crate) fn editing_command(key: &str, modifiers: u64) -> Option<&'static str> {
    let modifier = modifiers & 0b0111;
    if modifier != 2 && modifier != 4 {
        return None;
    }
    match key.to_lowercase().as_str() {
        "c" => Some("copy"),
        "x" => Some("cut"),
        "a" if modifier == 4 => Some("selectAll"),
        "z" if modifier == 4 => Some(if modifiers & 8 == 0 { "undo" } else { "redo" }),
        _ => None,
    }
}

/// A viewer on its tab. Dropping it takes the viewer off, whatever became of
/// the socket.
pub struct Attachment {
    pub tab: Arc<Tab>,
    pub viewer: Arc<Viewer>,
}

impl Drop for Attachment {
    fn drop(&mut self) {
        let (tab, viewer) = (Arc::clone(&self.tab), Arc::clone(&self.viewer));
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            // In a task: what is running on the page may hold this up.
            runtime.spawn(async move { viewer.detach(&tab).await });
        }
    }
}

impl Viewer {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether it gets the picture now.
    pub(crate) fn watching(&self) -> bool {
        !self.lock().paused
    }

    pub(crate) fn push(&self, output: Output) {
        // A viewer whose socket is gone is being removed.
        let _ = self.output.send(output);
    }

    async fn call(&self, tab: &Tab, method: &str, params: Value) -> Result<Value, CdpError> {
        tab.browser
            .connection
            .send(&self.session, method, params)
            .await
    }

    /// Attaches to a tab. The viewer gets the size, who holds control and,
    /// unless it starts paused, the picture.
    pub async fn attach(
        tab: &Arc<Tab>,
        ask: Ask,
    ) -> Result<(Attachment, mpsc::UnboundedReceiver<Output>), CdpError> {
        let connection = &tab.browser.connection;
        let session = connection
            .send(
                BROWSER,
                "Target.attachToTarget",
                json!({ "targetId": tab.target, "flatten": true }),
            )
            .await?["sessionId"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let mut events = connection.events(&session);
        let (output, receiver) = mpsc::unbounded_channel();
        let viewer = Arc::new(Self {
            id: tab.uuids.v4(),
            can_operate: ask.can_operate,
            quality: ask.quality.clamp(1, 100),
            session,
            output,
            state: Mutex::new(State {
                max: (ask.max_width.max(1), ask.max_height.max(1)),
                paused: ask.paused,
                ..State::default()
            }),
            casting: tokio::sync::Mutex::new(()),
            closed: CancellationToken::new(),
        });
        // From here on, giving up takes the viewer off again.
        let attachment = Attachment {
            tab: Arc::clone(tab),
            viewer: Arc::clone(&viewer),
        };
        // Not waited for: a page showing a dialog answers nothing until it is
        // answered, which this viewer may be here to do. The same of the
        // picture below.
        drop(connection.send(&viewer.session, "Page.enable", json!({})));
        tab.add_viewer(Arc::clone(&viewer));
        // A person's tab is theirs as soon as they look; an agent's is not.
        if ask.can_operate && tab.control.agent_id().is_none() && tab.control.viewer().is_none() {
            let _ = tab.control.take(&viewer.id).await;
        }
        tab.broadcast_control();
        viewer.push(Output::Message(tab.viewport_message()));
        tab.push_chooser();

        let frames = Arc::clone(&viewer);
        let page = Arc::clone(tab);
        tokio::spawn(async move {
            // When the page counts as resting: this long after its last picture.
            let mut settle: Option<Duration> = None;
            loop {
                let wait = settle.map(|at| at.saturating_sub(page.clock.monotonic()));
                tokio::select! {
                    event = events.recv() => {
                        let Some(event) = event else { return };
                        if event.method == "Page.screencastFrame" {
                            frames.frame(&page, &event.params, &mut settle);
                        }
                    }
                    () = frames.closed.cancelled() => return,
                    () = page.clock.sleep(wait.unwrap_or_default()), if wait.is_some() => {
                        settle = None;
                        frames.rest(&page).await;
                    }
                }
            }
        });
        if !ask.paused {
            let (viewer, tab) = (Arc::clone(&viewer), Arc::clone(tab));
            tokio::spawn(async move { viewer.cast(&tab).await });
        }
        Ok((attachment, receiver))
    }

    fn frame(self: &Arc<Self>, tab: &Arc<Tab>, params: &Value, settle: &mut Option<Duration>) {
        let ack = params["sessionId"].as_i64();
        let Ok(data) = STANDARD.decode(params["data"].as_str().unwrap_or_default()) else {
            return;
        };
        let now = tab.clock.monotonic();
        let (skip, resize) = {
            let mut state = self.lock();
            let waiting = state.in_flight > 0;
            state.in_flight += 1;
            if state.paused {
                (true, false)
            } else {
                state.live += 1;
                state.may_have_dropped |= waiting;
                let same = state.last == data;
                // One that repeats itself must not put off the end of motion.
                if !same || !state.motion.active() || settle.is_none() {
                    *settle = Some(now + SETTLE);
                }
                if !same {
                    state.last.clone_from(&data);
                }
                (same, !same && state.motion.arrived(now))
            }
        };
        if resize {
            let (viewer, tab) = (Arc::clone(self), Arc::clone(tab));
            tokio::spawn(async move {
                let _turn = viewer.casting.lock().await;
                viewer.screencast(&tab).await;
            });
        }
        if skip {
            self.ack_now(tab, ack);
        } else {
            self.push(Output::Frame { data, ack });
        }
    }

    /// The page stopped moving: full size again, and a sharp picture of what
    /// Chromium may have left out.
    async fn rest(&self, tab: &Tab) {
        let was_moving = {
            let mut state = self.lock();
            let moving = state.motion.active();
            if !moving && !state.may_have_dropped {
                return;
            }
            state.may_have_dropped = false;
            state.motion.stop();
            moving
        };
        if was_moving {
            self.cast(tab).await;
        } else {
            self.still(tab).await;
        }
    }

    fn ack_now(&self, tab: &Tab, ack: Option<i64>) {
        if let Some(ack) = ack {
            {
                let mut state = self.lock();
                state.in_flight = state.in_flight.saturating_sub(1);
            }
            // The answer says nothing.
            drop(tab.browser.connection.send(
                &self.session,
                "Page.screencastFrameAck",
                json!({ "sessionId": ack }),
            ));
        }
    }

    /// Lets Chromium send the next picture, at its turn.
    pub(crate) fn ack(self: &Arc<Self>, tab: &Arc<Tab>, ack: Option<i64>) {
        let Some(ack) = ack else { return };
        let wait = {
            let mut state = self.lock();
            let now = tab.clock.monotonic();
            let at = state.next_ack.max(now);
            state.next_ack = at + FRAME_INTERVAL;
            at.saturating_sub(now)
        };
        if wait.is_zero() {
            self.ack_now(tab, Some(ack));
            return;
        }
        let (viewer, tab) = (Arc::clone(self), Arc::clone(tab));
        tokio::spawn(async move {
            tab.clock.sleep(wait).await;
            viewer.ack_now(&tab, Some(ack));
        });
    }

    /// Starts the screencast afresh and sends a picture of the page as it is.
    async fn cast(&self, tab: &Tab) {
        let _turn = self.casting.lock().await;
        if self.screencast(tab).await {
            // An idle page does not paint again for a new screencast.
            self.still(tab).await;
        }
    }

    /// Starts the screencast afresh at the viewer's size, or half of it during
    /// motion. The caller holds `casting`.
    async fn screencast(&self, tab: &Tab) -> bool {
        let (quality, width, height, was_casting) = {
            let state = self.lock();
            if state.paused {
                return false;
            }
            let (quality, width, height) = state.motion.cast_size(self.quality, state.max);
            (quality, width, height, state.screencasting)
        };
        if was_casting {
            let _ = self.call(tab, "Page.stopScreencast", json!({})).await;
        }
        let started = self
            .call(
                tab,
                "Page.startScreencast",
                json!({
                    "format": "jpeg",
                    "quality": quality,
                    "maxWidth": width,
                    "maxHeight": height,
                }),
            )
            .await;
        self.lock().screencasting = started.is_ok();
        true
    }

    /// One picture of the page as it is now.
    async fn still(&self, tab: &Tab) {
        let live = {
            let state = self.lock();
            if state.paused {
                return;
            }
            state.live
        };
        if tab.dialog().is_some() {
            return;
        }
        let Ok(metrics) = self.call(tab, "Page.getLayoutMetrics", json!({})).await else {
            return;
        };
        let view = &metrics["cssVisualViewport"];
        let (width, height) = (
            number(&view["clientWidth"], 0.0),
            number(&view["clientHeight"], 0.0),
        );
        if width <= 0.0 || height <= 0.0 {
            return;
        }
        let (max_width, max_height) = self.lock().max;
        let dsf = tab.device_scale();
        let scale = (f64::from(max_width) / (width * dsf))
            .min(f64::from(max_height) / (height * dsf))
            .min(1.0);
        let shot = self.call(
            tab,
            "Page.captureScreenshot",
            json!({
                "format": "jpeg",
                "quality": self.quality,
                "clip": {
                    "x": number(&view["pageX"], 0.0),
                    "y": number(&view["pageY"], 0.0),
                    "width": width,
                    "height": height,
                    "scale": scale,
                },
            }),
        );
        let shot = talia_prims::timeout(&*tab.clock, Duration::from_secs(2), shot).await;
        let Some(Ok(shot)) = shot else { return };
        let Ok(data) = STANDARD.decode(shot["data"].as_str().unwrap_or_default()) else {
            return;
        };
        {
            let mut state = self.lock();
            // A live picture that came meanwhile is newer than this one.
            if state.paused || state.live != live || state.last == data {
                return;
            }
            state.last.clone_from(&data);
        }
        self.push(Output::Frame { data, ack: None });
    }

    pub(crate) async fn set_paused(&self, tab: &Tab, paused: bool) {
        {
            let mut state = self.lock();
            if state.paused == paused {
                return;
            }
            state.paused = paused;
            // A picture resumed to must be sent even if it is the one before.
            state.last.clear();
            state.motion.stop();
            state.may_have_dropped = false;
        }
        if paused {
            let _ = self.call(tab, "Page.stopScreencast", json!({})).await;
            self.lock().screencasting = false;
            if tab.control.viewer().as_deref() == Some(&self.id) {
                let _ = tab.control.human(&self.id, self.let_go(tab)).await;
            }
        } else {
            self.cast(tab).await;
        }
    }

    pub(crate) async fn set_frame_cap(&self, tab: &Tab, width: u32, height: u32) {
        {
            let mut state = self.lock();
            if state.max == (width, height) {
                return;
            }
            state.max = (width, height);
            state.last.clear();
            if state.paused {
                return;
            }
        }
        self.cast(tab).await;
    }

    /// Releases every held key and button, and takes back the menu offered.
    async fn let_go(&self, tab: &Tab) {
        self.stop_pick(tab);
        let (keys, buttons) = {
            let mut state = self.lock();
            (
                std::mem::take(&mut state.keys),
                std::mem::take(&mut state.buttons),
            )
        };
        for (_, (key, code)) in keys {
            let up = json!({ "type": "keyUp", "key": key, "code": code });
            let _ = self.call(tab, "Input.dispatchKeyEvent", up).await;
        }
        for (button, (x, y)) in buttons {
            let up = json!({
                "type": "mouseReleased", "button": button, "x": x, "y": y,
                "buttons": 0, "clickCount": 1,
            });
            let _ = self.call(tab, "Input.dispatchMouseEvent", up).await;
        }
        let press = self.lock().select_press.take();
        if let Some(press) = press {
            self.release_object(tab, &press);
        }
        self.withdraw_select_menu(tab);
    }

    fn release_object(&self, tab: &Tab, object: &str) {
        // Sent at once; the answer says nothing.
        drop(tab.browser.connection.send(
            &self.session,
            "Runtime.releaseObject",
            json!({ "objectId": object }),
        ));
    }

    /// Takes back an offered menu: what it was for moved or is gone.
    pub(crate) fn withdraw_select_menu(&self, tab: &Tab) {
        let menu = self.lock().select_menu.take();
        if let Some(menu) = menu {
            self.push(Output::Message(
                json!({ "type": "selectMenuClosed", "id": menu.id }),
            ));
            self.release_object(tab, &menu.object);
        }
    }

    /// Chromium draws a select's popup outside the page, where the screencast
    /// never sees it, so the press on one must not open it. Gives what stops
    /// the guard again and what the offer is made of.
    async fn guard_select(&self, tab: &Tab, x: f64, y: f64) -> Option<String> {
        let expression = format!("({GUARD_SELECT})({x}, {y}, {SELECT_OPTION_LIMIT})");
        let result = self
            .call(tab, "Runtime.evaluate", json!({ "expression": expression }))
            .await
            .ok()?;
        if !result["exceptionDetails"].is_null() {
            return None;
        }
        result["result"]["objectId"].as_str().map(str::to_owned)
    }

    /// Offered after the release, so that options a page adds or replaces on
    /// `mousedown` or `click` count.
    async fn offer_select_menu(&self, tab: &Tab, object: String) {
        let described = self
            .call(
                tab,
                "Runtime.callFunctionOn",
                json!({
                    "objectId": object,
                    "functionDeclaration": OFFER_SELECT_MENU,
                    "arguments": [
                        { "value": SELECT_LABEL_LIMIT },
                        { "value": SELECT_OPTION_LIMIT },
                    ],
                    "returnByValue": true,
                }),
            )
            .await;
        let id = tab.uuids.v4();
        let message = described
            .ok()
            .and_then(|result| select_menu_message(&id, &result["result"]["value"]));
        let Some(message) = message else {
            self.release_object(tab, &object);
            return;
        };
        let previous = self.lock().select_menu.replace(SelectMenu { id, object });
        if let Some(previous) = previous {
            self.release_object(tab, &previous.object);
        }
        self.push(Output::Message(message));
    }

    /// The viewer picked an option of the menu it was offered.
    async fn choose_select_option(&self, tab: &Tab, message: &Value) {
        let index = &message["index"];
        let menu = {
            let mut state = self.lock();
            let offered = state.select_menu.as_ref().is_some_and(|menu| {
                message["id"].as_str() == Some(menu.id.as_str()) && index.is_number()
            });
            if !offered {
                return;
            }
            state.select_menu.take()
        };
        let Some(menu) = menu else { return };
        let choose = json!({
            "objectId": menu.object,
            "functionDeclaration": CHOOSE_SELECT_OPTION,
            "arguments": [{ "value": index }],
            "userGesture": true,
        });
        // A page that moved on has nothing to choose in.
        let _ = self.call(tab, "Runtime.callFunctionOn", choose).await;
        self.release_object(tab, &menu.object);
    }

    /// Takes the viewer off the tab: what it held is let go.
    pub(crate) async fn detach(&self, tab: &Tab) {
        self.stop_pick(tab);
        if tab.control.viewer().as_deref() == Some(&self.id) {
            let held = tab.control.release(&self.id).await;
            if held {
                self.let_go(tab).await;
            }
        }
        self.closed.cancel();
        tab.remove_viewer(&self.id);
        tab.broadcast_control();
        let connection = &tab.browser.connection;
        connection.forget(&self.session);
        let detaching = connection.send(
            BROWSER,
            "Target.detachFromTarget",
            json!({ "sessionId": self.session }),
        );
        let _ = detaching.await;
    }

    /// One message of the viewer's socket. What it may not do is ignored.
    pub async fn input(&self, tab: &Arc<Tab>, sessions: &Sessions, message: &Value) {
        if !self.can_operate || !message.is_object() {
            return;
        }
        if let Err(error) = self.act(tab, sessions, message).await {
            tracing::debug!(%error, "a viewer's input was not done");
            tab.broadcast_control();
        }
    }

    async fn act(
        &self,
        tab: &Arc<Tab>,
        sessions: &Sessions,
        message: &Value,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        match message["type"].as_str().unwrap_or_default() {
            "takeControl" => {
                // Nothing picked for an earlier hold of the tab goes on.
                self.stop_pick(tab);
                let taking = tab.control.take(&self.id);
                tokio::pin!(taking);
                // The change of hands is shown at once, before what runs ends.
                let first = futures_util::poll!(taking.as_mut());
                tab.broadcast_control();
                match first {
                    std::task::Poll::Ready(taken) => taken?,
                    std::task::Poll::Pending => taking.await?,
                }
                tab.push_chooser();
            }
            "releaseControl" => {
                if tab.control.release(&self.id).await {
                    self.let_go(tab).await;
                }
                tab.broadcast_control();
            }
            "dialog" => {
                if tab.control.viewer().as_deref() == Some(&self.id)
                    && let Some(accept) = message["accept"].as_bool()
                {
                    // Not queued: what is running may be waiting for this answer.
                    let text = |name: &str| message[name].as_str();
                    tab.answer_dialog(DialogAnswer {
                        accept,
                        prompt_text: text("promptText"),
                        auth_challenge_id: text("authChallengeId"),
                        username: text("username"),
                        password: text("password"),
                    })
                    .await?;
                }
            }
            _ => match merged(message) {
                Some((key, merge)) => {
                    let run = |message: Value| async move {
                        self.dispatch(tab, sessions, &message).await
                    };
                    let input = message.clone();
                    let control = &tab.control;
                    let ran = control.human_latest(&self.id, &key, input, merge, run);
                    ran.await?.transpose()?;
                }
                None => {
                    tab.control
                        .human(&self.id, self.dispatch(tab, sessions, message))
                        .await??;
                }
            },
        }
        Ok(())
    }

    async fn dispatch(
        &self,
        tab: &Arc<Tab>,
        sessions: &Sessions,
        message: &Value,
    ) -> Result<(), CdpError> {
        match message["type"].as_str().unwrap_or_default() {
            "mouse" => {
                // While an element is picked the page gets nothing of the pointer.
                let picking = self.lock().picking;
                match picking {
                    Some(context) => self.pick_mouse(tab, context, message).await,
                    None => self.mouse(tab, message).await?,
                }
            }
            "pick" => self.pick(tab, message["on"] == true).await,
            "wheel" => {
                let now = tab.clock.monotonic();
                self.lock().motion.scrolled(now);
                // The offered options sit where the select was; a scroll moves
                // it away from them.
                self.withdraw_select_menu(tab);
                self.call(
                    tab,
                    "Input.dispatchMouseEvent",
                    json!({
                        "type": "mouseWheel",
                        "x": number(&message["x"], 0.0),
                        "y": number(&message["y"], 0.0),
                        "deltaX": number(&message["deltaX"], 0.0),
                        "deltaY": number(&message["deltaY"], 0.0),
                        "modifiers": modifiers(message),
                    }),
                )
                .await?;
            }
            "key" => self.key(tab, message).await?,
            "selectMenu" => self.choose_select_option(tab, message).await,
            "text" => {
                if let Some(text) = message["text"].as_str().filter(|t| !t.is_empty()) {
                    let text = text::cut(text, 10_000);
                    self.call(tab, "Input.insertText", json!({ "text": text }))
                        .await?;
                }
            }
            "resize" => {
                let side = |value: &Value, most: f64| {
                    let side = number(value, 0.0).round().min(most);
                    // Clamped above; a negative size is refused below.
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    let side = side.max(0.0) as u32;
                    side
                };
                let width = side(&message["width"], 3840.0);
                let height = side(&message["height"], 2160.0);
                if width >= 100 && height >= 100 {
                    tab.set_fill_size(width, height).await?;
                }
            }
            "viewport" => {
                let setting = serde_json::from_value::<Viewport>(message["setting"].clone());
                if let Some(setting) = setting.ok().filter(Viewport::is_valid) {
                    // The session is what the browser follows.
                    let _ = sessions.resize(&tab.thread_id, &tab.tab_id, setting.clone());
                    tab.set_viewport(setting).await?;
                }
            }
            "navigate" => {
                if let Some(url) = message["url"].as_str()
                    && let Ok(url) = address::normalize(url)
                {
                    // A script that holds the page would keep it where it is.
                    tab.leave_busy_page(Duration::MAX).await;
                    // A stalled page load must not block a corrected address.
                    let tab = Arc::clone(tab);
                    tokio::spawn(async move {
                        let _ = tab.navigate(&url).await;
                    });
                }
            }
            "history" => {
                let delta = if number(&message["delta"], 0.0) < 0.0 {
                    -1
                } else {
                    1
                };
                tab.history(delta).await?;
            }
            "reload" => tab.reload(message["ignoreCache"] == true).await?,
            "stopLoading" => tab.stop_loading().await?,
            "probe" => {
                let x = number(&message["x"], 0.0);
                let y = number(&message["y"], 0.0);
                let expression = format!("({EDITABLE_AT_POINT})({x}, {y})");
                let result = self
                    .call(
                        tab,
                        "Runtime.evaluate",
                        json!({ "expression": expression, "returnByValue": true }),
                    )
                    .await?;
                let editable = result["result"]["value"] == true;
                self.push(Output::Message(
                    json!({ "type": "probe", "x": x, "y": y, "editable": editable }),
                ));
            }
            _ => {}
        }
        Ok(())
    }

    /// Ends picking. It waits for nothing: the page may be busy or showing a dialog, and whoever
    /// lets the tab go must not wait for it.
    fn stop_pick(&self, tab: &Tab) {
        let Some(context) = self.lock().picking.take() else {
            return;
        };
        drop(tab.browser.connection.send(
            &self.session,
            "Runtime.evaluate",
            pick_call(context, "stop", (0.0, 0.0), true),
        ));
    }

    /// Starts or ends picking an element. A page where it cannot start says so.
    async fn pick(&self, tab: &Tab, on: bool) {
        self.stop_pick(tab);
        if !on {
            return;
        }
        let started = tokio::select! {
            started = self.start_pick(tab) => started,
            () = tab.clock.sleep(PICK_LIMIT) => None,
        };
        self.lock().picking = started;
        // Only the viewer that asked hears of it, so one that never asks (the web app) never does.
        self.push(Output::Message(match started {
            Some(_) => json!({ "type": "picking" }),
            None => json!({ "type": "picked", "element": null }),
        }));
    }

    async fn start_pick(&self, tab: &Tab) -> Option<i64> {
        let tree = self.call(tab, "Page.getFrameTree", json!({})).await.ok()?;
        let world = json!({
            "frameId": tree["frameTree"]["frame"]["id"],
            "worldName": PICK_WORLD,
        });
        let world = self
            .call(tab, "Page.createIsolatedWorld", world)
            .await
            .ok()?;
        let context = world["executionContextId"].as_i64()?;
        let params = pick_call(context, "start", (0.0, 0.0), true);
        let answer = self.call(tab, "Runtime.evaluate", params).await.ok()?;
        (answer["result"]["value"] == true).then_some(context)
    }

    /// What the script answers about a point; none where its world is gone (the page went on)
    /// or does not answer in time.
    async fn run_pick(&self, tab: &Tab, context: i64, op: &str, at: (f64, f64)) -> Option<Value> {
        let params = pick_call(context, op, at, true);
        let answer = tokio::select! {
            answer = self.call(tab, "Runtime.evaluate", params) => answer.ok()?,
            () = tab.clock.sleep(PICK_LIMIT) => return None,
        };
        let result = &answer["result"];
        (answer["exceptionDetails"].is_null() && result["type"] != "undefined")
            .then(|| result["value"].clone())
    }

    /// The pointer while picking: a move outlines what is under it, the release of the main
    /// button picks it.
    async fn pick_mouse(&self, tab: &Tab, context: i64, message: &Value) {
        let at = (number(&message["x"], 0.0), number(&message["y"], 0.0));
        let op = match message["action"].as_str() {
            Some("up") if message["button"] == "left" => "pick",
            Some("down" | "up") => return,
            _ => "move",
        };
        let mut element = self.run_pick(tab, context, op, at).await;
        // A world that is gone ends picking; nothing of the page under the point does not.
        if element
            .as_ref()
            .is_some_and(|one| op == "move" || one.is_null())
        {
            return;
        }
        if let Some(Value::Object(record)) = element.as_mut() {
            // Where the page has no React or does not answer, the record stays as it is.
            let react = tokio::select! {
                react = self.react_context(tab, context) => react,
                () = tab.clock.sleep(REACT_ANSWER) => None,
            };
            record.extend(react.map(|react| react_fields(&react)).unwrap_or_default());
        }
        self.stop_pick(tab);
        self.push(Output::Message(
            json!({ "type": "picked", "element": element }),
        ));
    }

    /// The picked node's number in the page, which every world of it knows.
    async fn picked_node(&self, tab: &Tab, context: i64) -> Option<i64> {
        let params = pick_call(context, "element", (0.0, 0.0), false);
        let answer = self.call(tab, "Runtime.evaluate", params).await.ok()?;
        let object = json!({ "objectId": answer["result"]["objectId"].as_str()? });
        let node = self.call(tab, "DOM.describeNode", object).await.ok()?;
        node["node"]["backendNodeId"].as_i64()
    }

    /// The component and source of a node, read by react-grab in the page's own world: React's
    /// fibers are not seen from another. The answer is the page's words.
    async fn react_context(&self, tab: &Tab, context: i64) -> Option<Value> {
        let node = self.picked_node(tab, context).await?;
        let resolve = json!({ "backendNodeId": node });
        let object = self.call(tab, "DOM.resolveNode", resolve).await.ok()?;
        // A document older than the tab's setting up has not got it yet.
        let hook = json!({ "expression": REACT_GRAB });
        self.call(tab, "Runtime.evaluate", hook).await.ok()?;
        let params = json!({
            "objectId": object["object"]["objectId"].as_str()?,
            "functionDeclaration": REACT_CONTEXT,
            "awaitPromise": true,
            "returnByValue": true,
        });
        let answer = self
            .call(tab, "Runtime.callFunctionOn", params)
            .await
            .ok()?;
        answer["exceptionDetails"]
            .is_null()
            .then(|| answer["result"]["value"].clone())
    }

    async fn mouse(&self, tab: &Tab, message: &Value) -> Result<(), CdpError> {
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
            let stale = self.lock().select_press.take();
            if let Some(stale) = stale {
                self.release_object(tab, &stale);
            }
            if tab.dialog().is_none() {
                guarded = self.guard_select(tab, x, y).await;
                self.lock().select_press.clone_from(&guarded);
            }
        }
        let sent = self
            .call(
                tab,
                "Input.dispatchMouseEvent",
                json!({
                    "type": kind,
                    "x": x,
                    "y": y,
                    "button": button,
                    "buttons": number(&message["buttons"], 0.0),
                    "clickCount": number(&message["clickCount"], clicks),
                    "modifiers": modifiers(message),
                }),
            )
            .await;
        if let Some(object) = guarded {
            let stop = json!({
                "objectId": object,
                "functionDeclaration": "function () { this.stop(); }",
            });
            let _ = self.call(tab, "Runtime.callFunctionOn", stop).await;
        }
        sent?;
        if button != "none" {
            let mut state = self.lock();
            match action {
                "down" => {
                    state.buttons.insert(button.to_owned(), (x, y));
                }
                "up" => {
                    state.buttons.remove(button);
                }
                _ => {}
            }
        }
        if left && action == "up" {
            let press = self.lock().select_press.take();
            if let Some(press) = press {
                self.offer_select_menu(tab, press).await;
            }
        }
        Ok(())
    }

    async fn key(&self, tab: &Arc<Tab>, message: &Value) -> Result<(), CdpError> {
        let key = message["key"].as_str().unwrap_or_default();
        let code = message["code"].as_str().unwrap_or_default();
        let held = if code.is_empty() { key } else { code };
        let modifiers = modifiers(message);
        if message["action"] == "up" {
            let up = json!({ "type": "keyUp", "key": key, "code": code, "modifiers": modifiers });
            self.call(tab, "Input.dispatchKeyEvent", up).await?;
            self.lock().keys.remove(held);
            return Ok(());
        }
        let text = message["text"].as_str().filter(|t| !t.is_empty());
        let fallback = {
            let mut characters = key.chars();
            match (characters.next(), characters.next()) {
                (Some(only), None) => only.to_uppercase().next().map_or(0, u32::from),
                _ => 0,
            }
        };
        let mut down = json!({
            "type": if text.is_some() { "keyDown" } else { "rawKeyDown" },
            "key": key,
            "code": code,
            "modifiers": modifiers,
            "windowsVirtualKeyCode": message["keyCode"].as_u64().unwrap_or(u64::from(fallback)),
        });
        if let Some(text) = text {
            down["text"] = text.into();
            down["unmodifiedText"] = text.into();
        }
        let command = editing_command(key, modifiers);
        if let Some(command) = command {
            down["commands"] = json!([command]);
        }
        let since = if matches!(command, Some("copy" | "cut")) {
            Some(tab.copy_key_sent().await)
        } else {
            None
        };
        self.call(tab, "Input.dispatchKeyEvent", down).await?;
        self.lock()
            .keys
            .insert(held.to_owned(), (key.to_owned(), code.to_owned()));
        if let Some(since) = since {
            let until = tab.copy_key_taken();
            let output = self.output.clone();
            tab.read_copy(since, until, move |text| {
                let message = json!({ "type": "clipboard", "text": text });
                // A viewer whose socket is gone is being removed.
                let _ = output.send(Output::Message(message));
            });
        }
        Ok(())
    }
}

/// Upstream's `editableAtPoint.raw.js`: whether the on-screen keyboard is
/// wanted where the person tapped.
const EDITABLE_AT_POINT: &str = include_str!("../../data/editable_at_point.js");
/// Upstream's `guardSelectAtPoint.raw.js`, `offerSelectMenu.raw.js` and
/// `chooseSelectOption.raw.js`.
/// `Runtime.evaluate` of the picking script in its world.
fn pick_call(context: i64, op: &str, (x, y): (f64, f64), by_value: bool) -> Value {
    let expression = format!("({PICK_ELEMENT})({}, {x}, {y})", Value::from(op));
    json!({ "contextId": context, "expression": expression, "returnByValue": by_value })
}

/// The component and source of what the page's own world answered: these fields, each of its
/// type and cut, whatever else the page put there.
fn react_fields(answer: &Value) -> serde_json::Map<String, Value> {
    let words = |value: &Value, most: usize| value.as_str().map(|one| text::cut(one, most));
    let source = &answer["source"];
    let source = source.is_object().then(|| {
        json!({
            "functionName": words(&source["functionName"], 4_096),
            "fileName": words(&source["fileName"], 16_384),
            "lineNumber": source["lineNumber"].as_u64(),
            "columnNumber": source["columnNumber"].as_u64(),
        })
    });
    let mut fields = serde_json::Map::new();
    fields.insert(
        "componentName".to_owned(),
        json!(words(&answer["componentName"], 4_096)),
    );
    fields.insert("source".to_owned(), json!(source));
    fields
}

/// How long the page has to answer about picking.
const PICK_LIMIT: Duration = Duration::from_secs(2);
const PICK_WORLD: &str = "talia-pick";
pub(crate) const REACT_GRAB: &str = include_str!("../../data/react_grab.js");
const REACT_CONTEXT: &str = include_str!("../../data/react_context.js");
/// How long the page has to say what React component an element is of.
const REACT_ANSWER: Duration = Duration::from_secs(2);
pub(crate) const PICK_ELEMENT: &str = include_str!("../../data/pick_element.js");
pub(crate) const GUARD_SELECT: &str = include_str!("../../data/guard_select.js");
pub(crate) const OFFER_SELECT_MENU: &str = include_str!("../../data/offer_select_menu.js");
pub(crate) const CHOOSE_SELECT_OPTION: &str = include_str!("../../data/choose_select_option.js");

#[cfg(test)]
mod pick_tests {
    use super::*;

    #[test]
    fn a_pages_answer_about_react_is_cut_and_typed() {
        let answer = json!({
            "componentName": "G".repeat(100_000),
            "source": {"fileName": "f".repeat(100_000), "functionName": {"a": 1}, "lineNumber": "7"},
            "more": "x".repeat(100_000),
        });
        let fields = react_fields(&answer);
        assert_eq!(fields.len(), 2);
        assert!(
            fields["componentName"]
                .as_str()
                .is_some_and(|one| one.len() == 4_096)
        );
        assert!(
            fields["source"]["fileName"]
                .as_str()
                .is_some_and(|one| one.len() == 16_384)
        );
        assert!(fields["source"]["functionName"].is_null());
        assert!(fields["source"]["lineNumber"].is_null());
    }
}
